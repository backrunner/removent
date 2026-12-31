use super::{Backend, Pad};
use objc2_game_controller::GCController;

#[derive(Default)]
pub(super) struct Device {
    previous_background: Option<bool>,
}

impl Backend for Device {
    fn write(&mut self, state: Option<Pad>) -> Result<(), String> {
        if state.is_some() {
            return Err("macOS supports gamepad monitoring only".into());
        }
        Ok(())
    }

    fn sample(&mut self, enabled: bool) -> Option<Pad> {
        // All GameController objects stay on the gamepad thread. The daemon
        // is a background process. Restore its policy when the viewer leaves.
        objc2::rc::autoreleasepool(|_| unsafe {
            if !enabled {
                if let Some(value) = self.previous_background.take() {
                    GCController::setShouldMonitorBackgroundEvents(value);
                }
                return None;
            }
            if self.previous_background.is_none() {
                self.previous_background = Some(GCController::shouldMonitorBackgroundEvents());
                GCController::setShouldMonitorBackgroundEvents(true);
            }
            let pad = GCController::controllers().iter().find_map(|c| {
                if c.isSnapshot() {
                    return None;
                }
                c.extendedGamepad()
            })?;
            let d = pad.dpad();
            let mut buttons = 0;
            for (i, pressed) in [
                d.up().isPressed(),
                d.down().isPressed(),
                d.left().isPressed(),
                d.right().isPressed(),
                pad.buttonMenu().isPressed(),
                pad.buttonOptions().is_some_and(|b| b.isPressed()),
                pad.leftThumbstickButton().is_some_and(|b| b.isPressed()),
                pad.rightThumbstickButton().is_some_and(|b| b.isPressed()),
                pad.leftShoulder().isPressed(),
                pad.rightShoulder().isPressed(),
                false,
                false,
                pad.buttonA().isPressed(),
                pad.buttonB().isPressed(),
                pad.buttonX().isPressed(),
                pad.buttonY().isPressed(),
            ]
            .into_iter()
            .enumerate()
            {
                if pressed {
                    buttons |= 1 << i;
                }
            }
            let axis = |v: f32| (v * 32767.).round() as i16;
            Some(Pad {
                buttons,
                lx: axis(pad.leftThumbstick().xAxis().value()),
                ly: axis(pad.leftThumbstick().yAxis().value()),
                rx: axis(pad.rightThumbstick().xAxis().value()),
                ry: axis(pad.rightThumbstick().yAxis().value()),
                left_trigger: (pad.leftTrigger().value() * 255.).round() as u8,
                right_trigger: (pad.rightTrigger().value() * 255.).round() as u8,
            })
        })
    }
}
