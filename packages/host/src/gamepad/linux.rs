use super::{Backend, Pad};
use evdev::{
    AbsInfo, AbsoluteAxisCode as A, AbsoluteAxisEvent, AttributeSet, KeyCode as K, KeyEvent,
    UinputAbsSetup, uinput::VirtualDevice,
};
use inotify::{EventMask, Inotify, WatchMask};
use std::{
    io,
    time::{Duration, Instant},
};

const NAME: &str = "Removent Gamepad";
// Four evdev units per SDL joystick unit. Both the exact value and one
// unit below it round to the same 16-bit value, even at full travel.
const TRIGGER_STEP: i32 = 257 * 4;
const TRIGGER_MAX: i32 = 255 * TRIGGER_STEP;

fn trigger_value(value: u8) -> i32 {
    i32::from(value) * TRIGGER_STEP
}

// Linux filters identical EV_ABS values. Put both substeps in one
// SYN_REPORT, ending at the true value. Never pulse a trigger through zero.
fn refresh_triggers(events: &mut Vec<evdev::InputEvent>, triggers: [u8; 2]) {
    events.clear();
    for (axis, value) in [A::ABS_Z, A::ABS_RZ].into_iter().zip(triggers) {
        if value > 0 {
            let raw = trigger_value(value);
            events.push(*AbsoluteAxisEvent::new(axis, raw - 1));
            events.push(*AbsoluteAxisEvent::new(axis, raw));
        }
    }
}

// Match the Linux xpad ABI. BTN_X and BTN_Y are aliases for BTN_NORTH
// and BTN_WEST respectively, despite the physical order on Xbox controllers.
const KEYS: [(u16, K); 10] = [
    (16, K::BTN_START),
    (32, K::BTN_SELECT),
    (64, K::BTN_THUMBL),
    (128, K::BTN_THUMBR),
    (256, K::BTN_TL),
    (512, K::BTN_TR),
    (4096, K::BTN_SOUTH),
    (8192, K::BTN_EAST),
    (16384, K::BTN_NORTH),
    (32768, K::BTN_WEST),
];
pub(super) fn available() -> bool {
    // Use exactly the open mode required by evdev. Only build() hot-plugs.
    VirtualDevice::builder().is_ok()
}

fn create() -> io::Result<VirtualDevice> {
    let keys: AttributeSet<K> = KEYS.iter().map(|&(_, key)| key).collect();
    let mut builder = VirtualDevice::builder()?.name(NAME).with_keys(&keys)?;
    for (axes, min, max) in [
        (
            &[A::ABS_X, A::ABS_Y, A::ABS_RX, A::ABS_RY][..],
            -32768,
            32767,
        ),
        (&[A::ABS_Z, A::ABS_RZ][..], 0, TRIGGER_MAX),
        (&[A::ABS_HAT0X, A::ABS_HAT0Y][..], -1, 1),
    ] {
        for &axis in axes {
            builder = builder.with_absolute_axis(&UinputAbsSetup::new(
                axis,
                AbsInfo::new(0, min, max, 0, 0, 0),
            ))?;
        }
    }
    builder.build()
}

struct Output {
    device: VirtualDevice,
    opens: Option<Inotify>,
    triggers: [u8; 2],
    next: Option<Instant>,
    replay: bool,
}

impl Output {
    fn new() -> io::Result<Self> {
        let mut device = create()?;
        // Observe only our own event node. Some services can write uinput
        // without permission to watch evdev, so this is best effort.
        let opens = (|| {
            let node = device
                .enumerate_dev_nodes_blocking()
                .ok()?
                .find_map(Result::ok)?;
            let watch = Inotify::init().ok()?;
            watch.watches().add(node, WatchMask::OPEN).ok()?;
            Some(watch)
        })();
        Ok(Self {
            device,
            opens,
            triggers: [0; 2],
            next: None,
            replay: false,
        })
    }

    fn refresh(
        &mut self,
        now: Instant,
        events: &mut Vec<evdev::InputEvent>,
    ) -> io::Result<Option<Instant>> {
        if self.triggers == [0; 2] {
            self.replay = false;
            self.next = None;
            return Ok(None);
        }
        if self.next.is_some_and(|at| now < at) {
            return Ok(self.next);
        }
        // SDL2 clears the initially sampled triggers when it loads the mapping.
        // Defer one tick so an open racing initialization also gets the state.
        let replay = self.replay;
        self.replay = false;
        if let Some(watch) = &mut self.opens {
            match watch.read_events(&mut [0; 256]) {
                Ok(mut batch) => {
                    if batch.any(|event| event.mask.contains(EventMask::IGNORED)) {
                        self.opens = None;
                    }
                    self.replay = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => self.opens = None,
            }
        }
        if replay || self.opens.is_none() {
            refresh_triggers(events, self.triggers);
            self.device.emit(events)?;
        }
        // No evdev access: refresh periodically only while a trigger is held.
        let interval_ms = if self.opens.is_none() {
            60
        } else if self.replay {
            4
        } else {
            10
        };
        self.next = Some(now + Duration::from_millis(interval_ms));
        Ok(self.next)
    }
}

fn is_physical_candidate(d: &evdev::Device) -> bool {
    d.name() != Some(NAME)
        && d.supported_keys()
            .is_some_and(|keys| keys.contains(K::BTN_SOUTH))
        && d.supported_absolute_axes()
            .is_some_and(|axes| axes.contains(A::ABS_X))
}

fn axes(p: Pad) -> [(A, i32); 8] {
    let button = |mask: u16| i32::from(p.buttons & mask != 0);
    [
        (A::ABS_X, p.lx.into()),
        (A::ABS_Y, p.ly.saturating_neg().into()),
        (A::ABS_RX, p.rx.into()),
        (A::ABS_RY, p.ry.saturating_neg().into()),
        (A::ABS_Z, trigger_value(p.left_trigger)),
        (A::ABS_RZ, trigger_value(p.right_trigger)),
        (A::ABS_HAT0X, button(8) - button(4)),
        (A::ABS_HAT0Y, button(2) - button(1)),
    ]
}

// Signed sticks have one extra negative step. Scale each side of the
// center separately so 16-bit axes survive a round trip without drift.
fn stick(value: i32, min: i32, max: i32) -> i16 {
    if max <= min {
        return 0;
    }
    let lo = i64::from(min);
    let hi = i64::from(max);
    let center = lo + (hi - lo + 1) / 2;
    let delta = i64::from(value.clamp(min, max)) - center;
    if delta == 0 {
        return 0;
    }
    let (limit, span) = if delta < 0 {
        (32768, center - lo)
    } else {
        (32767, hi - center)
    };
    ((delta.abs() * limit + span / 2) / span * delta.signum()) as i16
}

#[derive(Default)]
pub(super) struct Device {
    output: Option<Output>,
    events: Vec<evdev::InputEvent>,
    local: Option<evdev::Device>,
    search: Option<Instant>,
}
impl Backend for Device {
    fn write(&mut self, state: Option<Pad>) -> Result<(), String> {
        let Some(p) = state else {
            if self.output.is_some() {
                let _ = self.write(Some(Pad::default()));
            }
            self.output = None;
            return Ok(());
        };
        if self.output.is_none() {
            self.output = Some(Output::new().map_err(|e| e.to_string())?);
        }
        let events = &mut self.events;
        events.clear();
        for (mask, key) in KEYS {
            events.push(*KeyEvent::new(key, i32::from(p.buttons & mask != 0)));
        }
        for (axis, value) in axes(p) {
            events.push(*AbsoluteAxisEvent::new(axis, value));
        }
        let output = self.output.as_mut().unwrap();
        output.device.emit(events).map_err(|e| e.to_string())?;
        output.triggers = [p.left_trigger, p.right_trigger];
        Ok(())
    }
    fn refresh(&mut self, now: Instant) -> Option<Instant> {
        let output = self.output.as_mut()?;
        output.refresh(now, &mut self.events).unwrap_or_else(|e| {
            tracing::debug!(error = %e, "could not refresh held triggers");
            None
        })
    }
    fn sample(&mut self, enabled: bool) -> Option<Pad> {
        if !enabled {
            self.local = None;
            self.search = None;
            return None;
        }
        if self.local.is_none()
            && self
                .search
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            self.search = Some(Instant::now());
            self.local = evdev::enumerate()
                .map(|(_, d)| d)
                .find(is_physical_candidate);
        }
        let d = self.local.as_mut()?;
        // Read the kernel snapshot, including held keys at connect time and
        // axis calibration. The event cache starts with zeroed min/max values.
        let (Ok(keys), Ok(values)) = (d.get_key_state(), d.get_abs_state()) else {
            self.local = None;
            return None;
        };
        let mut buttons = 0;
        for (mask, key) in KEYS {
            if keys.contains(key) {
                buttons |= mask;
            }
        }
        let info = |a: A| values[a.0 as usize];
        let (dx, dy) = (info(A::ABS_HAT0X).value, info(A::ABS_HAT0Y).value);
        for (mask, hat, key) in [
            (1, dy < 0, K::BTN_DPAD_UP),
            (2, dy > 0, K::BTN_DPAD_DOWN),
            (4, dx < 0, K::BTN_DPAD_LEFT),
            (8, dx > 0, K::BTN_DPAD_RIGHT),
        ] {
            if hat || keys.contains(key) {
                buttons |= mask;
            }
        }
        let norm = |a: A, default: f64| {
            let v = info(a);
            if v.maximum <= v.minimum {
                return default;
            }
            ((v.value as f64 - v.minimum as f64) / (v.maximum as f64 - v.minimum as f64))
                .clamp(0., 1.)
        };
        let axis = |a| {
            let v = info(a);
            stick(v.value, v.minimum, v.maximum)
        };
        let trigger = |a, k| (norm(a, if keys.contains(k) { 1. } else { 0. }) * 255.).round() as u8;
        Some(Pad {
            buttons,
            lx: axis(A::ABS_X),
            ly: axis(A::ABS_Y).saturating_neg(),
            rx: axis(A::ABS_RX),
            ry: axis(A::ABS_RY).saturating_neg(),
            left_trigger: trigger(A::ABS_Z, K::BTN_TL2),
            right_trigger: trigger(A::ABS_RZ, K::BTN_TR2),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_refresh_preserves_every_level_and_skips_idle_axes() {
        let mut events = Vec::new();
        for value in 1..=u8::MAX {
            for (held, axis) in [([value, 0], A::ABS_Z), ([0, value], A::ABS_RZ)] {
                refresh_triggers(&mut events, held);
                assert_eq!(events.len(), 2);
                assert_ne!(events[0].value(), events[1].value());
                assert_eq!(events[1].value(), trigger_value(value));
                for event in &events {
                    assert_eq!(event.event_type(), evdev::EventType::ABSOLUTE);
                    assert_eq!(event.code(), axis.0);
                    assert!((1..=TRIGGER_MAX).contains(&event.value()));
                    // Both substeps must normalize to the exact same SDL axis.
                    let normalized = event.value() as f32 / TRIGGER_MAX as f32;
                    assert_eq!((normalized * 65535.).round() as i32, i32::from(value) * 257);
                }
            }
        }
        refresh_triggers(&mut events, [0, 0]);
        assert!(events.is_empty());
    }

    #[test]
    fn stick_ranges_preserve_center_limits_and_signed_precision() {
        for i in i16::MIN..=i16::MAX {
            assert_eq!(stick(i.into(), -32768, 32767), i);
        }
        assert_eq!(stick(128, 0, 255), 0);
        assert_eq!(stick(-10, 0, 255), i16::MIN);
        assert_eq!(stick(260, 0, 255), i16::MAX);
        assert_eq!(stick(123, 0, 0), 0);
    }

    #[test]
    fn xpad_buttons_sticks_triggers_and_hat() {
        assert_eq!(
            KEYS.map(|(_, k)| k.0),
            [
                0x13b, 0x13a, 0x13d, 0x13e, 0x136, 0x137, 0x130, 0x131, 0x133, 0x134,
            ]
        );
        let p = Pad {
            buttons: 9,
            lx: -32768,
            ly: -32768,
            rx: 137,
            ry: 903,
            left_trigger: 238,
            right_trigger: 117,
        };
        assert_eq!(
            axes(p).map(|(_, v)| v),
            [
                -32768,
                32767,
                137,
                -903,
                238 * TRIGGER_STEP,
                117 * TRIGGER_STEP,
                1,
                -1
            ]
        );
        assert_eq!(axes(Pad::default()).map(|(_, v)| v), [0; 8]);
    }

    fn open_reader(device: &mut Device) -> evdev::Device {
        let output = device.output.as_mut().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(reader) = output
                .device
                .enumerate_dev_nodes_blocking()
                .unwrap()
                .filter_map(Result::ok)
                .find_map(|path| evdev::Device::open(path).ok())
            {
                return reader;
            }
            assert!(
                Instant::now() < deadline,
                "no readable event device created"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore = "creates a kernel gamepad, requires read/write uinput and readable evdev"]
    fn uinput_roundtrip() {
        assert!(
            available(),
            "cannot open /dev/uinput for reading and writing"
        );
        let mut device = Device::default();
        device.write(Some(Pad::default())).unwrap();
        let reader = open_reader(&mut device);
        assert!(
            !is_physical_candidate(&reader),
            "never echo our own virtual device"
        );
        // Feed the independent kernel reader through the normal sampling code.
        let mut monitor = Device {
            local: Some(reader),
            ..Default::default()
        };
        let motion = Pad {
            buttons: 0x5009,
            lx: 7100,
            ly: -18355,
            rx: -32000,
            ry: 21305,
            left_trigger: 138,
            right_trigger: 246,
        };
        for mask in [
            1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 4096, 8192, 16384, 32768,
        ] {
            let p = Pad {
                buttons: mask,
                ..Default::default()
            };
            device.write(Some(p)).unwrap();
            assert_eq!(monitor.sample(true), Some(p));
        }
        device.write(Some(motion)).unwrap();
        let events = monitor.local.as_ref().unwrap().get_abs_state().unwrap();
        assert_eq!(events[A::ABS_Y.0 as usize].value, 18355);
        assert_eq!(events[A::ABS_HAT0Y.0 as usize].value, -1);
        assert_eq!(monitor.sample(true), Some(motion));

        // A game opening after the press needs a fresh report without any
        // new input. Drive worker deadlines directly instead of sleeping.
        let mut tick = device.refresh(Instant::now()).unwrap();
        tick = device.refresh(tick).unwrap();
        let mut late = open_reader(&mut device);
        late.set_nonblocking(true).unwrap();
        tick = device.refresh(tick).unwrap();
        tick = device.refresh(tick).unwrap();
        let values: Vec<_> = late
            .fetch_events()
            .unwrap()
            .filter(|e| e.event_type() != evdev::EventType::SYNCHRONIZATION)
            .map(|e| (e.event_type(), e.code(), e.value()))
            .collect();
        let mut expected = Vec::new();
        refresh_triggers(&mut expected, [motion.left_trigger, motion.right_trigger]);
        let expected: Vec<_> = expected
            .iter()
            .map(|e| (e.event_type(), e.code(), e.value()))
            .collect();
        assert!(values.starts_with(&expected));
        assert_eq!(monitor.sample(true), Some(motion));

        // Releasing while an open is pending must cancel the refresh.
        let _another = open_reader(&mut device);
        tick = device.refresh(tick).unwrap();
        device.write(Some(Pad::default())).unwrap();
        assert_eq!(device.refresh(tick), None);
        assert_eq!(monitor.sample(true), Some(Pad::default()));
        device.write(Some(motion)).unwrap();
        device.write(None).unwrap();
        assert_eq!(
            monitor.sample(true),
            None,
            "held controller must disappear on detach"
        );
    }
}
