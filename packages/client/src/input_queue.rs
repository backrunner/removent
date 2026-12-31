//! Ordered input with enough headroom for transient stalls. Only adjacent
//! pointer or stick motion with identical button state may be replaced; transitions,
//! scrolls, geometry, and the final pointer position retain their FIFO order.

use removent_proto::{ControlMsg, GesturePhase, MouseKind, TouchPhase};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc::error::TrySendError};

const CAPACITY: usize = 4096;

#[derive(Clone, Copy, Debug, Default)]
pub struct InputSnapshot {
    pub pending: usize,
    pub coalesced: u64,
    pub sent: u64,
    /// Local dispatch delay (VNC socket write / native writer enqueue), not RTT.
    pub dispatch_delay: Option<Duration>,
    pub oldest_pending: Option<Duration>,
}

pub(super) struct PendingInput {
    pub message: ControlMsg,
    pub queued_at: Instant,
}

struct State {
    queue: VecDeque<PendingInput>,
    senders: usize,
    receiver_alive: bool,
    coalesced: u64,
    sent: u64,
    dispatch_delay: Option<Duration>,
    in_flight: Option<Instant>,
}

struct Shared {
    capacity: usize,
    state: Mutex<State>,
    ready: Notify,
    space: Notify,
}

pub struct InputSender(Arc<Shared>);
pub(super) struct InputReceiver(Arc<Shared>);

pub(super) fn channel() -> (InputSender, InputReceiver) {
    bounded(CAPACITY)
}

pub(super) fn bounded(capacity: usize) -> (InputSender, InputReceiver) {
    let shared = Arc::new(Shared {
        capacity,
        state: Mutex::new(State {
            queue: VecDeque::new(),
            senders: 1,
            receiver_alive: true,
            coalesced: 0,
            sent: 0,
            dispatch_delay: None,
            in_flight: None,
        }),
        ready: Notify::new(),
        space: Notify::new(),
    });
    (InputSender(shared.clone()), InputReceiver(shared))
}

impl InputSender {
    pub fn try_send(&self, message: ControlMsg) -> Result<(), TrySendError<ControlMsg>> {
        let mut state = self.0.state.lock().unwrap();
        if !state.receiver_alive {
            return Err(TrySendError::Closed(message));
        }
        let mut pending = Some(message);
        if let Some(last) = state.queue.back_mut() {
            match try_coalesce(&mut last.message, pending.take().unwrap()) {
                Ok(()) => {
                    last.queued_at = Instant::now();
                    state.coalesced += 1;
                }
                Err(msg) => pending = Some(msg),
            }
        }
        if let Some(message) = pending {
            if state.queue.len() == self.0.capacity {
                return Err(TrySendError::Full(message));
            }
            state.queue.push_back(PendingInput {
                message,
                queued_at: Instant::now(),
            });
        }
        drop(state);
        self.0.ready.notify_one();
        Ok(())
    }

    pub async fn send(
        &self,
        mut message: ControlMsg,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<ControlMsg>> {
        loop {
            let space = self.0.space.notified();
            tokio::pin!(space);
            space.as_mut().enable();
            match self.try_send(message) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Closed(message)) => {
                    return Err(tokio::sync::mpsc::error::SendError(message));
                }
                Err(TrySendError::Full(value)) => message = value,
            }
            space.await;
        }
    }

    pub fn snapshot(&self) -> InputSnapshot {
        let state = self.0.state.lock().unwrap();
        InputSnapshot {
            pending: state.queue.len() + usize::from(state.in_flight.is_some()),
            coalesced: state.coalesced,
            sent: state.sent,
            dispatch_delay: state.dispatch_delay,
            oldest_pending: state
                .in_flight
                .or_else(|| state.queue.front().map(|event| event.queued_at))
                .map(|queued| queued.elapsed()),
        }
    }
}

impl Clone for InputSender {
    fn clone(&self) -> Self {
        self.0.state.lock().unwrap().senders += 1;
        Self(self.0.clone())
    }
}

impl Drop for InputSender {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.senders -= 1;
        let closed = state.senders == 0;
        drop(state);
        if closed {
            self.0.ready.notify_one();
        }
    }
}

impl InputReceiver {
    pub async fn recv(&mut self) -> Option<PendingInput> {
        loop {
            let ready = self.0.ready.notified();
            {
                let mut state = self.0.state.lock().unwrap();
                if let Some(event) = state.queue.pop_front() {
                    state.in_flight = Some(event.queued_at);
                    drop(state);
                    self.0.space.notify_waiters();
                    return Some(event);
                }
                if state.senders == 0 {
                    return None;
                }
            }
            ready.await;
        }
    }

    pub fn record_sent(&self, queued_at: Instant, is_input: bool) {
        let mut state = self.0.state.lock().unwrap();
        state.in_flight = None;
        if is_input {
            state.sent += 1;
            state.dispatch_delay = Some(queued_at.elapsed());
        }
    }
}

impl Drop for InputReceiver {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.receiver_alive = false;
        state.queue.clear();
        state.in_flight = None;
        drop(state);
        self.0.space.notify_waiters();
    }
}

fn motion(message: &ControlMsg) -> Option<(u64, u8, MouseKind)> {
    match message {
        ControlMsg::MouseEvent {
            display_id,
            buttons,
            kind:
                kind @ (MouseKind::Moved
                | MouseKind::LeftDragged
                | MouseKind::RightDragged
                | MouseKind::MiddleDragged),
            ..
        } => Some((*display_id, *buttons, *kind)),
        _ => None,
    }
}

fn try_coalesce(previous: &mut ControlMsg, next: ControlMsg) -> Result<(), ControlMsg> {
    if can_replace(previous, &next) {
        *previous = next;
        return Ok(());
    }
    if let (
        ControlMsg::TrackpadGesture {
            display_id: pd,
            kind: pk,
            phase: GesturePhase::Changed,
            delta: p_delta,
            velocity: p_vel,
        },
        ControlMsg::TrackpadGesture {
            display_id: nd,
            kind: nk,
            phase: GesturePhase::Changed,
            delta: n_delta,
            velocity: n_vel,
        },
    ) = (&mut *previous, &next)
        && pd == nd
        && pk == nk
    {
        *p_delta += *n_delta;
        *p_vel = *n_vel;
        return Ok(());
    }
    Err(next)
}

fn can_replace(previous: &ControlMsg, next: &ControlMsg) -> bool {
    if motion(previous).is_some_and(|state| Some(state) == motion(next)) {
        return true;
    }
    match (previous, next) {
        (ControlMsg::Gamepad(Some(a)), ControlMsg::Gamepad(Some(b))) => a.same_motion(*b),
        (
            ControlMsg::TouchEvent {
                phase: TouchPhase::Move,
                points: prev_pts,
            },
            ControlMsg::TouchEvent {
                phase: TouchPhase::Move,
                points: next_pts,
            },
        ) => {
            prev_pts.len() == next_pts.len()
                && prev_pts
                    .iter()
                    .zip(next_pts.iter())
                    .all(|(a, b)| a.id == b.id)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use removent_proto::{KeyKind, KeyModifiers, ScrollPhase};

    fn pointer(x: f32, buttons: u8, kind: MouseKind) -> ControlMsg {
        ControlMsg::MouseEvent {
            display_id: 0,
            x_px: x,
            y_px: 10.,
            buttons,
            kind,
        }
    }

    fn key(kind: KeyKind) -> ControlMsg {
        ControlMsg::KeyEvent {
            vk_code: 0,
            modifiers: KeyModifiers::empty(),
            kind,
            unicode: Some('a'),
        }
    }

    #[tokio::test]
    async fn slow_writer_keeps_bursts_and_final_motion_in_order() {
        let (tx, mut rx) = channel();
        for _ in 0..500 {
            tx.try_send(key(KeyKind::Down)).unwrap();
            for x in 0..100 {
                tx.try_send(pointer(x as f32, 0, MouseKind::Moved)).unwrap();
            }
            tx.try_send(key(KeyKind::Up)).unwrap();
        }
        assert_eq!(tx.snapshot().pending, 1500);
        assert_eq!(tx.snapshot().coalesced, 49_500);
        drop(tx);
        for _ in 0..500 {
            assert!(matches!(
                rx.recv().await.unwrap().message,
                ControlMsg::KeyEvent {
                    kind: KeyKind::Down,
                    ..
                }
            ));
            assert!(matches!(
                rx.recv().await.unwrap().message,
                ControlMsg::MouseEvent { x_px: 99., .. }
            ));
            assert!(matches!(
                rx.recv().await.unwrap().message,
                ControlMsg::KeyEvent {
                    kind: KeyKind::Up,
                    ..
                }
            ));
        }
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn gamepad_replaces_only_adjacent_analog_motion() {
        let (tx, mut rx) = bounded(10);
        let pad = |buttons, lx, left_trigger| {
            ControlMsg::Gamepad(Some(removent_proto::GamepadState {
                buttons,
                lx,
                left_trigger,
                ..Default::default()
            }))
        };
        let events = [
            pad(0, 0, 0),
            pad(0, 100, 0),
            pad(0, 200, 0),
            pad(1, 200, 0),
            pad(1, 0, 0),
            pad(1, 0, 5),
            pad(1, 0, 30),
            pad(1, 0, 245),
            pad(1, 0, 0),
            pad(0, 0, 0),
            ControlMsg::Gamepad(None),
        ];
        for event in &events {
            tx.try_send(event.clone()).unwrap();
        }
        assert_eq!(tx.snapshot().coalesced, 2);
        drop(tx);
        for i in [0, 2, 3, 4, 5, 7, 8, 9, 10] {
            assert_eq!(rx.recv().await.unwrap().message, events[i]);
        }
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn clicks_scrolls_and_button_state_changes_are_barriers() {
        let (tx, mut rx) = channel();
        let events = [
            pointer(1., 0, MouseKind::Moved),
            pointer(2., 1, MouseKind::LeftDown),
            pointer(3., 1, MouseKind::Moved),
            ControlMsg::ScrollEvent {
                display_id: 0,
                dx_mm: 0.,
                dy_mm: 1.,
                phase: ScrollPhase::Changed,
            },
            pointer(4., 1, MouseKind::Moved),
            pointer(5., 0, MouseKind::LeftUp),
            pointer(6., 0, MouseKind::Moved),
            pointer(7., 1, MouseKind::Moved),
        ];
        for event in &events {
            tx.try_send(event.clone()).unwrap();
        }
        assert_eq!(tx.snapshot().coalesced, 0);
        for event in events {
            assert_eq!(rx.recv().await.unwrap().message, event);
        }
    }

    #[tokio::test]
    async fn overflow_is_explicit_and_waiting_senders_wake_on_close() {
        let (tx, rx) = channel();
        for _ in 0..CAPACITY {
            tx.try_send(key(KeyKind::Up)).unwrap();
        }
        assert!(matches!(
            tx.try_send(key(KeyKind::Up)),
            Err(TrySendError::Full(_))
        ));
        let sender = tx.clone();
        let waiting = tokio::spawn(async move { sender.send(key(KeyKind::Up)).await });
        tokio::task::yield_now().await;
        drop(rx);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), waiting)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert!(matches!(
            tx.try_send(key(KeyKind::Up)),
            Err(TrySendError::Closed(_))
        ));
    }

    #[tokio::test]
    async fn touch_move_coalesces_while_down_up_and_system_action_are_barriers() {
        use removent_proto::{SystemAction, TouchPoint};
        let (tx, mut rx) = channel();
        let pt = |id, x| TouchPoint {
            id,
            x_norm: x,
            y_norm: 1000,
            pressure: 100,
        };
        tx.try_send(ControlMsg::TouchEvent {
            phase: TouchPhase::Down,
            points: vec![pt(1, 100)],
        })
        .unwrap();
        for x in 200..=205 {
            tx.try_send(ControlMsg::TouchEvent {
                phase: TouchPhase::Move,
                points: vec![pt(1, x)],
            })
            .unwrap();
        }
        tx.try_send(ControlMsg::SystemAction {
            action: SystemAction::Back,
        })
        .unwrap();
        tx.try_send(ControlMsg::TouchEvent {
            phase: TouchPhase::Up,
            points: vec![pt(1, 205)],
        })
        .unwrap();
        assert_eq!(tx.snapshot().coalesced, 5);
        assert!(matches!(
            rx.recv().await.unwrap().message,
            ControlMsg::TouchEvent {
                phase: TouchPhase::Down,
                ..
            }
        ));
        assert!(matches!(
            rx.recv().await.unwrap().message,
            ControlMsg::TouchEvent { phase: TouchPhase::Move, points } if points[0].x_norm == 205
        ));
        assert!(matches!(
            rx.recv().await.unwrap().message,
            ControlMsg::SystemAction {
                action: SystemAction::Back
            }
        ));
        assert!(matches!(
            rx.recv().await.unwrap().message,
            ControlMsg::TouchEvent {
                phase: TouchPhase::Up,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn trackpad_gesture_changed_coalesces_by_summing_deltas() {
        use removent_proto::GestureKind;
        let (tx, mut rx) = channel();
        let gesture = |kind, phase, delta| ControlMsg::TrackpadGesture {
            display_id: 0,
            kind,
            phase,
            delta,
            velocity: 0.0,
        };
        tx.try_send(gesture(GestureKind::Magnify, GesturePhase::Began, 0.0))
            .unwrap();
        tx.try_send(gesture(GestureKind::Magnify, GesturePhase::Changed, 0.05))
            .unwrap();
        tx.try_send(gesture(GestureKind::Magnify, GesturePhase::Changed, 0.07))
            .unwrap();
        tx.try_send(gesture(GestureKind::Rotate, GesturePhase::Changed, 3.0))
            .unwrap();
        tx.try_send(gesture(GestureKind::Rotate, GesturePhase::Changed, 4.5))
            .unwrap();
        tx.try_send(gesture(GestureKind::Magnify, GesturePhase::Ended, 0.0))
            .unwrap();
        assert_eq!(tx.snapshot().coalesced, 2);

        assert!(matches!(
            rx.recv().await.unwrap().message,
            ControlMsg::TrackpadGesture {
                kind: GestureKind::Magnify,
                phase: GesturePhase::Began,
                ..
            }
        ));
        match rx.recv().await.unwrap().message {
            ControlMsg::TrackpadGesture {
                kind: GestureKind::Magnify,
                phase: GesturePhase::Changed,
                delta,
                ..
            } => assert!((delta - 0.12).abs() < 1e-6),
            other => panic!("unexpected message: {other:?}"),
        }
        match rx.recv().await.unwrap().message {
            ControlMsg::TrackpadGesture {
                kind: GestureKind::Rotate,
                phase: GesturePhase::Changed,
                delta,
                ..
            } => assert!((delta - 7.5).abs() < 1e-6),
            other => panic!("unexpected message: {other:?}"),
        }
        assert!(matches!(
            rx.recv().await.unwrap().message,
            ControlMsg::TrackpadGesture {
                kind: GestureKind::Magnify,
                phase: GesturePhase::Ended,
                ..
            }
        ));
    }
}
