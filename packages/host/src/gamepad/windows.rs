use super::{Backend, Pad};
use vigem_client::{Client, TargetId, XButtons, XGamepad, Xbox360Wired};
use windows_sys::Win32::UI::Input::XboxController::{
    XINPUT_GAMEPAD, XINPUT_STATE, XInputGetState, XUSER_MAX_COUNT,
};

pub(super) fn available() -> bool {
    Client::connect().is_ok()
}

fn report(p: Pad) -> XGamepad {
    XGamepad {
        buttons: XButtons { raw: p.buttons },
        left_trigger: p.left_trigger,
        right_trigger: p.right_trigger,
        thumb_lx: p.lx,
        thumb_ly: p.ly,
        thumb_rx: p.rx,
        thumb_ry: p.ry,
    }
}

fn snapshot(x: XINPUT_GAMEPAD) -> Pad {
    Pad {
        buttons: x.wButtons & 0xf3ff,
        left_trigger: x.bLeftTrigger,
        right_trigger: x.bRightTrigger,
        lx: x.sThumbLX,
        ly: x.sThumbLY,
        rx: x.sThumbRX,
        ry: x.sThumbRY,
    }
}

fn read_slot(index: u32) -> Option<Pad> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: the caller passes a valid XInput slot and state is live and writable.
    (unsafe { XInputGetState(index, &mut state) } == 0).then(|| snapshot(state.Gamepad))
}

fn sample_local(
    current: &mut Option<u32>,
    virtual_slot: Option<u32>,
    mut read: impl FnMut(u32) -> Option<Pad>,
) -> Option<Pad> {
    // Empty XInput slots can be slow to query. Keep the physical pad stable
    // while connected and never sample our own virtual Xbox controller.
    let previous = current.take();
    for index in previous
        .into_iter()
        .chain((0..XUSER_MAX_COUNT).filter(|i| Some(*i) != previous))
    {
        if Some(index) != virtual_slot
            && let Some(state) = read(index)
        {
            *current = Some(index);
            return Some(state);
        }
    }
    None
}

#[derive(Default)]
pub(super) struct Device {
    virtual_pad: Option<(Xbox360Wired<Client>, u32)>,
    local_slot: Option<u32>,
}
impl Backend for Device {
    fn write(&mut self, state: Option<Pad>) -> Result<(), String> {
        let Some(p) = state else {
            if let Some((mut pad, _)) = self.virtual_pad.take() {
                let _ = pad.update(&XGamepad::default());
            }
            return Ok(());
        };
        let err = |e: vigem_client::Error| e.to_string();
        if self.virtual_pad.is_none() {
            let mut pad =
                Xbox360Wired::new(Client::connect().map_err(err)?, TargetId::XBOX360_WIRED);
            pad.plugin().map_err(err)?;
            pad.wait_ready().map_err(err)?;
            let index = pad.get_user_index().map_err(err)?;
            if index >= XUSER_MAX_COUNT {
                return Err("no XInput slot available".into());
            }
            self.virtual_pad = Some((pad, index));
        }
        self.virtual_pad
            .as_mut()
            .unwrap()
            .0
            .update(&report(p))
            .map_err(err)
    }

    fn sample(&mut self, enabled: bool) -> Option<Pad> {
        if !enabled {
            self.local_slot = None;
            return None;
        }
        sample_local(
            &mut self.local_slot,
            self.virtual_pad.as_ref().map(|(_, slot)| *slot),
            read_slot,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: Pad = Pad {
        buttons: 0x9149,
        left_trigger: 17,
        right_trigger: 252,
        lx: i16::MIN,
        ly: 12345,
        rx: -9876,
        ry: i16::MAX,
    };

    #[test]
    fn xbox_report_preserves_axes_triggers_and_buttons() {
        let x = report(HELD);
        assert_eq!(x.buttons.raw, 0x9149);
        assert_eq!((x.left_trigger, x.right_trigger), (17, 252));
        assert_eq!(
            (x.thumb_lx, x.thumb_ly, x.thumb_rx, x.thumb_ry),
            (-32768, 12345, -9876, 32767)
        );
        assert_eq!(
            snapshot(XINPUT_GAMEPAD {
                wButtons: x.buttons.raw | 0x0c00,
                bLeftTrigger: x.left_trigger,
                bRightTrigger: x.right_trigger,
                sThumbLX: x.thumb_lx,
                sThumbLY: x.thumb_ly,
                sThumbRX: x.thumb_rx,
                sThumbRY: x.thumb_ry,
            }),
            HELD
        );
        assert_eq!(snapshot(XINPUT_GAMEPAD::default()), Pad::default());
    }

    #[test]
    fn local_pad_stays_selected_and_skips_the_virtual_slot_on_reconnect() {
        let mut selected = None;
        assert_eq!(
            sample_local(&mut selected, Some(0), |i| {
                assert_ne!(i, 0);
                (i == 3).then_some(HELD)
            }),
            Some(HELD)
        );
        assert_eq!(
            sample_local(&mut selected, Some(0), |i| {
                assert_eq!(i, 3);
                Some(HELD)
            }),
            Some(HELD)
        );
        assert_eq!(
            sample_local(&mut selected, Some(3), |i| {
                assert_ne!(i, 3);
                (i == 1).then_some(Pad::default())
            }),
            Some(Pad::default())
        );
        assert_eq!(selected, Some(1));
        assert_eq!(sample_local(&mut selected, Some(3), |_| None), None);
        assert_eq!(selected, None);
    }

    #[test]
    #[ignore = "requires ViGEmBus and a free XInput slot, creates a virtual Xbox controller"]
    fn vigem_xinput_roundtrip() {
        use std::time::{Duration, Instant};
        assert!(available(), "cannot open ViGEmBus");
        let mut device = Device::default();
        device.write(Some(Pad::default())).unwrap();
        let index = device.virtual_pad.as_ref().unwrap().1;
        for expected in [Some(HELD), Some(Pad::default()), Some(HELD), None] {
            device.write(expected).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while read_slot(index) != expected {
                assert!(
                    Instant::now() < deadline,
                    "XInput slot {index} did not reach {expected:?}"
                );
                std::thread::sleep(Duration::from_millis(4));
            }
        }
    }
}
