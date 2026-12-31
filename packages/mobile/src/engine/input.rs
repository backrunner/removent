use super::*;

pub(super) struct GamepadLink {
    pub(super) features: u64,
    pub(super) tx: removent_client::InputSender,
    pub(super) local: removent_client::session::GamepadInbox,
    pub(super) watching: bool,
}
pub(super) enum InputChannel {
    Ordered(removent_client::InputSender),
    Rdp(mpsc::Sender<ControlMsg>),
}
impl InputChannel {
    pub(super) fn send(&self, message: ControlMsg) -> Result<()> {
        match self {
            Self::Ordered(tx) => tx
                .try_send(message)
                .map_err(|e| anyhow::anyhow!(e.to_string())),
            Self::Rdp(tx) => tx
                .try_send(message)
                .map_err(|e| anyhow::anyhow!(e.to_string())),
        }
    }
}

impl Engine {
    pub fn send_pad(&mut self, generation: u64, message: ControlMsg) -> bool {
        let result = {
            let mut s = self.shared.state.lock().unwrap();
            if s.generation != generation {
                return false;
            }
            let Some(link) = s.gamepad.as_mut() else {
                return false;
            };
            match message {
                ControlMsg::Gamepad(state)
                    if link.features & removent_proto::feature_bits::GAMEPAD != 0
                        && state.is_none_or(|p| p.valid()) => {}
                ControlMsg::WatchGamepad { enabled }
                    if link.features & removent_proto::feature_bits::LOCAL_GAMEPAD != 0 =>
                {
                    link.watching = enabled;
                    link.local.clear();
                }
                _ => return false,
            }
            link.tx.try_send(message)
        };
        // A lost release is terminal, as on the keyboard input path.
        if result.is_err() {
            self.stop();
            return false;
        }
        true
    }
    pub fn local_pad(&self, generation: u64) -> Option<Option<removent_proto::GamepadState>> {
        let mut s = self.shared.state.lock().unwrap();
        if s.generation != generation {
            return None;
        }
        let link = s.gamepad.as_mut()?;
        if !link.watching {
            return None;
        }
        link.local.pop()
    }
}
