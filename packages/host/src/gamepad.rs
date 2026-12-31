//! Session-owned gamepad I/O. Hardware creation and polling never run on the
//! network pump. The local pad is read non-exclusively and is never injected.
use crate::InputSink;
use removent_proto::{ControlMsg, GamepadState as Pad, feature_bits as bits};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

pub trait Backend {
    fn write(&mut self, state: Option<Pad>) -> Result<(), String>;
    fn sample(&mut self, enabled: bool) -> Option<Pad>;
    /// Service late readers of the virtual device and return the next wakeup.
    fn refresh(&mut self, _now: Instant) -> Option<Instant> {
        None
    }
}

pub(crate) fn capabilities() -> u64 {
    #[cfg(target_os = "macos")]
    return bits::LOCAL_GAMEPAD;
    #[cfg(any(target_os = "linux", windows))]
    return bits::LOCAL_GAMEPAD
        | if platform::available() {
            bits::GAMEPAD
        } else {
            0
        };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    0
}
pub(crate) fn native() -> Option<Box<dyn Backend>> {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    return Some(Box::<platform::Device>::default());
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    None
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Write(Option<Pad>),
    Watch(bool),
    Stop,
}

// Driver attachment can take longer than 64 stick reports. Collapse only
// adjacent motion while it is busy. Never hold this lock during driver I/O.
#[derive(Default)]
struct Inbox {
    pending: Mutex<VecDeque<Request>>,
    ready: Condvar,
}

impl Inbox {
    fn push(&self, request: Request) -> bool {
        let mut queue = self.pending.lock().unwrap();
        if let (Some(Request::Write(Some(prev))), Request::Write(Some(next))) =
            (queue.back_mut(), &request)
            && prev.same_motion(*next)
        {
            *prev = *next;
            return true;
        }
        if request == Request::Stop {
            queue.clear();
        } else if queue.len() >= 64 {
            return false;
        }
        queue.push_back(request);
        if queue.len() == 1 {
            self.ready.notify_one();
        }
        true
    }

    // None means a sample or a virtual device refresh is due.
    fn recv(&self, deadline: Option<Instant>) -> Option<Request> {
        let mut queue = self.pending.lock().unwrap();
        while queue.is_empty() {
            queue = if let Some(at) = deadline {
                let timeout = at.checked_duration_since(Instant::now())?;
                self.ready.wait_timeout(queue, timeout).unwrap().0
            } else {
                self.ready.wait(queue).unwrap()
            };
        }
        queue.pop_front()
    }
}

pub(crate) struct Worker {
    inbox: Arc<Inbox>,
    pub replies: mpsc::Receiver<ControlMsg>,
}

impl Worker {
    pub fn start(sink: Arc<dyn InputSink>) -> std::io::Result<Self> {
        let inbox = Arc::new(Inbox::default());
        let rx = inbox.clone();
        let (out, replies) = mpsc::channel(32);
        std::thread::Builder::new()
            .name("removent-gamepad".into())
            .spawn(move || {
                let Some(mut device) = sink.gamepad_backend() else {
                    return;
                };
                let mut watching = false;
                let mut previous = None;
                let mut active = false;
                let mut failed = false;
                let mut next = Instant::now();
                loop {
                    if watching && Instant::now() >= next {
                        next = Instant::now() + Duration::from_millis(4);
                        let sample = device.sample(true);
                        if sample.is_none() {
                            // Avoid scanning empty controller slots at game frequency.
                            next = Instant::now() + Duration::from_millis(250);
                        }
                        if previous != Some(sample)
                            && out.try_send(ControlMsg::Gamepad(sample)).is_ok()
                        {
                            previous = Some(sample);
                        }
                    }
                    let mut deadline = watching.then_some(next);
                    if active && let Some(at) = device.refresh(Instant::now()) {
                        deadline = Some(deadline.map_or(at, |d| d.min(at)));
                    }
                    let Some(command) = rx.recv(deadline) else {
                        continue;
                    };
                    match command {
                        Request::Stop => break,
                        Request::Watch(enabled) => {
                            watching = enabled;
                            next = Instant::now();
                            previous = None;
                            if !enabled {
                                device.sample(false);
                            }
                        }
                        Request::Write(state) => {
                            if state.is_none() {
                                failed = false;
                            }
                            if failed || (!active && state.is_none()) {
                                continue;
                            }
                            if let Err(e) = device.write(state) {
                                tracing::warn!(error = %e, "gamepad unavailable");
                                let _ = device.write(None);
                                active = false;
                                failed = true;
                                if out.blocking_send(ControlMsg::GamepadUnavailable).is_err() {
                                    break;
                                }
                            } else {
                                active = state.is_some();
                            }
                        }
                    }
                }
                if active {
                    let _ = device.write(None);
                }
                if watching {
                    device.sample(false);
                }
            })?;
        Ok(Self { inbox, replies })
    }
    pub fn send(&self, r: Request) -> bool {
        !self.replies.is_closed() && self.inbox.push(r)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.inbox.push(Request::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_attach_keeps_latest_motion_and_preserves_transitions() {
        let inbox = Inbox::default();
        let report = |buttons, lx| {
            Request::Write(Some(Pad {
                buttons,
                lx,
                ..Pad::default()
            }))
        };
        assert!(inbox.push(report(0, 0)));
        for i in 1..=1000 {
            assert!(inbox.push(report(0, i)));
        }
        assert!(inbox.push(report(1, 1000)));
        assert!(inbox.push(report(0, 1000)));
        assert!(inbox.push(report(0, 0)));
        assert!(inbox.push(Request::Write(None)));
        for expected in [
            report(0, 0),
            report(0, 1000),
            report(1, 1000),
            report(0, 1000),
            report(0, 0),
            Request::Write(None),
        ] {
            assert_eq!(inbox.recv(Some(Instant::now())), Some(expected));
        }
        assert_eq!(inbox.recv(Some(Instant::now())), None);
    }

    #[test]
    fn stop_discards_backlog_even_when_full() {
        let inbox = Inbox::default();
        for i in 0..64 {
            assert!(inbox.push(Request::Watch(i % 2 == 0)));
        }
        assert!(!inbox.push(Request::Watch(true)));
        assert!(inbox.push(Request::Stop));
        assert_eq!(inbox.recv(Some(Instant::now())), Some(Request::Stop));
        assert_eq!(inbox.recv(Some(Instant::now())), None);
    }
}
