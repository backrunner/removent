use anyhow::{Context, Result, ensure};
use removent_client::{
    DecodedFrame,
    connection::{ConnectionProgress, ConnectionProtocol, ConnectionRequest},
    saved::SavedConnections,
};
use removent_core::{DataPaths, DeviceIdentity};
use removent_proto::{Caps, ControlMsg};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

mod command;
mod input;
pub use command::Command;
use input::{GamepadLink, InputChannel};

struct SuspendedSession {
    request: ConnectionRequest,
    audio: bool,
    clipboard: bool,
    native: Option<removent_client::recovery::NativeResume>,
}

pub struct Engine {
    runtime: Option<tokio::runtime::Runtime>,
    pub shared: Arc<Shared>,
    task: Option<tokio::task::JoinHandle<()>>,
    active_session: Option<(ConnectionRequest, bool, bool)>,
    suspended: Option<SuspendedSession>,
}

pub struct Shared {
    paths: DataPaths,
    identity: DeviceIdentity,
    pub state: Mutex<State>,
}

#[derive(Default)]
pub struct State {
    pub generation: u64,
    pub events: VecDeque<Value>,
    pub frame: Option<DecodedFrame>,
    pub cursor: Option<removent_client::CursorUpdate>,
    pub audio: Arc<removent_client::audio::AudioQueue>,
    pub reported_audio_active: bool,
    pub audio_rate: u32,
    pub audio_channels: u8,
    recovery: removent_client::recovery::Recovery,
    input: Option<InputChannel>,
    control: Option<mpsc::Sender<ControlMsg>>,
    text_focus_watch: Option<tokio::sync::watch::Sender<bool>>,
    gamepad: Option<GamepadLink>,
    probe: Option<mpsc::Sender<()>>,
    media_pause: Option<mpsc::Sender<bool>>,
    network_profile_tx: Option<mpsc::Sender<(removent_proto::NetworkProfile, u32)>>,
    network_profile: (removent_proto::NetworkProfile, u32),
    pin: Option<oneshot::Sender<credentials::Answer>>,
    certificate: Option<oneshot::Sender<bool>>,
    auth_mode: removent_core::AuthenticationMode,
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pairing_address: Option<
        oneshot::Sender<
            std::result::Result<removent_client::connection::ConnectionAddress, String>,
        >,
    >,
    clipboard: Option<Arc<clipboard::MobileClipboard>>,
    remote_clipboard: Option<String>,
    pending_local_clipboard: Option<String>,
}

impl State {
    fn clear_session(&mut self) {
        self.frame = None;
        self.cursor = None;
        self.audio.clear();
        self.reported_audio_active = false;
        self.input = None;
        self.control = None;
        self.text_focus_watch = None;
        self.gamepad = None;
        self.probe = None;
        self.media_pause = None;
        self.network_profile_tx = None;
        self.pin = None;
        self.certificate = None;
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            self.pairing_address = None;
        }
        self.clipboard = None;
        self.remote_clipboard = None;
        self.pending_local_clipboard = None;
    }
    fn event(&mut self, event: Value) {
        // UI suspension must not accumulate unbounded events. Media has separate slots.
        if self.events.len() >= 128 {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
}

#[derive(Clone)]
struct Attempt {
    shared: Arc<Shared>,
    generation: u64,
    recovery: removent_client::recovery::Recovery,
    allow_auth_on_resume: bool,
}
impl Attempt {
    fn update(&self, f: impl FnOnce(&mut State)) {
        let mut state = self.shared.state.lock().unwrap();
        if state.generation == self.generation {
            f(&mut state);
        }
    }
    fn event(&self, mut event: Value) {
        event["generation"] = self.generation.into();
        self.update(|s| s.event(event));
    }
    fn certificate_confirmation(
        &self,
        destination: String,
        relay: bool,
    ) -> removent_net::CertificateConfirmation {
        let attempt = self.clone();
        Box::new(move |_, tx| {
            attempt.update(|state| {
            state.certificate = Some(tx);
            state.event(json!({"type":"certificate", "generation":attempt.generation, "destination":destination, "relay":relay}));
        })
        })
    }
    fn progress(&self, stage: &str) {
        if !self.recovery.has_connected() {
            self.event(json!({"type":"progress", "stage":stage}));
        }
    }
    fn progress_sink(&self) -> ConnectionProgress {
        let attempt = self.clone();
        Arc::new(move |stage| attempt.progress(&format!("{stage:?}")))
    }
    fn frame(&self, frame: DecodedFrame) {
        self.update(|s| s.frame = Some(frame));
    }
    fn cursor(&self, cursor: removent_client::CursorUpdate) {
        self.update(|s| s.cursor = Some(cursor));
    }
    fn remote_clipboard(&self, text: String) {
        self.update(|s| {
            let notify = s.remote_clipboard.is_none();
            s.remote_clipboard = Some(text);
            if notify {
                s.event(json!({"type":"clipboard", "generation":self.generation}));
            }
        });
    }
    fn finish(&self, result: Result<()>) {
        self.update(|s| {
            s.clear_session();
            let error = result.err();
            s.event(json!({"generation":self.generation, "type":"closed",
                "reason":error.as_ref().and_then(session_failure_reason),
                "error":error.map(|e| format!("{e:#}"))}));
        });
    }
}

/// Supply a stable recovery hint alongside the complete diagnostic. Never infer
/// a network problem from words in a certificate error or a peer's message.
fn session_failure_reason(error: &anyhow::Error) -> Option<&'static str> {
    use removent_client::{ConnectError, VncError};
    use removent_net::NetError;
    use std::io::ErrorKind;

    if let Some(vnc) = error.downcast_ref::<VncError>() {
        return match vnc {
            VncError::Authentication => Some("vnc_authentication"),
            VncError::Io(_) | VncError::Timeout { .. } => Some("vnc_network"),
            VncError::Protocol(_) => None,
        };
    }
    if let Some(native) = error.downcast_ref::<ConnectError>() {
        return match native {
            ConnectError::Pairing(code) if code == "saved_native_credentials_failed" => {
                Some("saved_native_credentials_failed")
            }
            ConnectError::Timeout("authentication input" | "system account input") => {
                Some("input_timeout")
            }
            ConnectError::Net(
                NetError::Timeout | NetError::Quinn(removent_net::quinn::ConnectionError::TimedOut),
            ) => Some("network"),
            _ => None,
        };
    }
    match error.downcast_ref::<std::io::Error>()?.kind() {
        ErrorKind::ConnectionRefused
        | ErrorKind::ConnectionReset
        | ErrorKind::TimedOut
        | ErrorKind::NetworkUnreachable
        | ErrorKind::HostUnreachable => Some("network"),
        _ => None,
    }
}

impl Engine {
    pub fn new(path: &str, name: &str) -> Result<Self> {
        ensure!(
            !path.is_empty() && std::path::Path::new(path).is_absolute(),
            "An absolute data directory is required"
        );
        let paths = DataPaths { root: path.into() };
        let identity = removent_core::identity::load_or_create(&paths, name)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        Ok(Self {
            runtime: Some(runtime),
            shared: Arc::new(Shared {
                paths,
                identity,
                state: Mutex::new(State::default()),
            }),
            task: None,
            active_session: None,
            suspended: None,
        })
    }

    fn stop(&mut self) -> u64 {
        // Invalidate publication before abort: an in-flight task poll may still run.
        let mut state = self.shared.state.lock().unwrap();
        state.generation += 1;
        state.clear_session();
        state.events.clear();
        if let Some(task) = self.task.take() {
            task.abort();
        }
        state.generation
    }

    fn connect(
        &mut self,
        request: ConnectionRequest,
        audio: bool,
        clipboard: bool,
    ) -> Result<Value> {
        self.connect_with_resume(request, audio, clipboard, None, false)
    }

    fn connect_with_resume(
        &mut self,
        request: ConnectionRequest,
        audio: bool,
        clipboard: bool,
        native_resume: Option<removent_client::recovery::NativeResume>,
        allow_auth_on_resume: bool,
    ) -> Result<Value> {
        self.suspended = None;
        let generation = self.stop();
        self.active_session = Some((request.clone(), audio, clipboard));
        let recovery = removent_client::recovery::Recovery::default();
        if let Some(resume) = native_resume {
            *recovery.native.lock().unwrap() = Some(resume);
        }
        self.shared.state.lock().unwrap().recovery = recovery.clone();
        let attempt = Attempt {
            shared: self.shared.clone(),
            generation,
            recovery,
            allow_auth_on_resume,
        };
        self.task = Some(self.runtime.as_ref().unwrap().spawn(async move {
            let mut changes = attempt.recovery.subscribe();
            let monitor = async {
                loop {
                    let state = changes.borrow_and_update().clone();
                    if matches!(state, removent_client::recovery::State::Offline | removent_client::recovery::State::Reconnecting { .. }) {
                        attempt.update(|s| {
                            s.input = None; s.control = None; s.text_focus_watch = None; s.gamepad = None; s.probe = None; s.media_pause = None; s.network_profile_tx = None; s.audio.clear(); s.pin = None; s.certificate = None; s.clipboard = None; s.remote_clipboard = None;
                            s.event(json!({"generation":attempt.generation, "type":"recovery",
                                "offline":state == removent_client::recovery::State::Offline,
                                "visible":matches!(state, removent_client::recovery::State::Offline | removent_client::recovery::State::Reconnecting { after_offline: true })}));
                        });
                    }
                    if changes.changed().await.is_err() { break; }
                }
            };
            let recovery = attempt.recovery.clone();
            let result = tokio::select! {
                result = recovery.run(|| {
                    let request = recovery.destination.lock().unwrap().clone().unwrap_or_else(|| request.clone());
                    run(request, audio, clipboard, attempt.clone())
                }) => result,
                _ = monitor => unreachable!(),
            };
            attempt.finish(result);
        }));
        Ok(json!({"generation":generation}))
    }

    fn suspend(&mut self) -> Value {
        let suspended = self
            .active_session
            .clone()
            .map(|(request, audio, clipboard)| {
                let state = self.shared.state.lock().unwrap();
                let resolved = state
                    .recovery
                    .destination
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or(request);
                let native = state.recovery.native.lock().unwrap().clone();
                SuspendedSession {
                    request: resolved,
                    audio,
                    clipboard,
                    native,
                }
            });
        let resumable = suspended.is_some();
        self.suspended = suspended;
        let generation = self.stop();
        json!({"generation": generation, "resumable": resumable})
    }

    pub fn command(&mut self, command: Command) -> Result<Value> {
        match command {
            Command::Validate {
                request,
                credential_id,
            } => {
                self.request_with_credentials(&request, credential_id.as_deref())?;
                Ok(Value::Null)
            }
            Command::Connect {
                request,
                credential_id,
            } => self.connect(
                self.request_with_credentials(&request, credential_id.as_deref())?,
                request.audio,
                request.clipboard,
            ),
            Command::ConnectSaved {
                id,
                audio,
                clipboard,
            } => {
                let mut saved = SavedConnections::load(&self.shared.paths)?;
                let entry = saved
                    .all()
                    .iter()
                    .find(|e| e.id == id)
                    .context("Saved connection was removed")?;
                let mut request = entry.to_request();
                if entry.needs_credentials() {
                    request.password = removent_client::keychain::load(
                        entry
                            .credential_account()
                            .context("Saved password unavailable; edit this connection")?,
                    )?
                    .context("Saved password unavailable; edit this connection")?;
                }
                // Validate persisted public routing fields at the same boundary as new forms.
                if let Some(route) = &request.relay {
                    request.relay = Some(route.validated(false).map_err(anyhow::Error::msg)?);
                }
                saved.touch(&id)?;
                self.connect(request, audio, clipboard)
            }
            Command::Disconnect => {
                self.active_session = None;
                self.suspended = None;
                Ok(json!({"generation": self.stop()}))
            }
            Command::Suspend => Ok(self.suspend()),
            Command::Resume => {
                let suspended = self
                    .suspended
                    .take()
                    .context("No suspended session to resume")?;
                self.connect_with_resume(
                    suspended.request,
                    suspended.audio,
                    suspended.clipboard,
                    suspended.native,
                    true,
                )
            }
            Command::ForegroundProbe { generation } => {
                let s = self.shared.state.lock().unwrap();
                if s.generation == generation
                    && let Some(probe) = s.probe.as_ref()
                {
                    let _ = probe.try_send(());
                }
                Ok(Value::Null)
            }
            Command::SetMediaPaused { generation, paused } => {
                let s = self.shared.state.lock().unwrap();
                if s.generation == generation {
                    // Order pause/resume with controller detach/attach. A resume
                    // overtaken by WatchGamepad would lose the subscription.
                    if let Some(link) = &s.gamepad
                        && link.features & removent_proto::feature_bits::MEDIA_PAUSE != 0
                    {
                        if link.tx.try_send(ControlMsg::MediaPause { paused }).is_err() {
                            drop(s);
                            self.stop();
                            anyhow::bail!("Controller queue unavailable");
                        }
                    } else if let Some(tx) = s.media_pause.as_ref() {
                        let _ = tx.try_send(paused);
                    }
                }
                Ok(Value::Null)
            }
            Command::SetNetworkProfile {
                profile,
                max_bitrate_kbps,
            } => {
                let mut s = self.shared.state.lock().unwrap();
                s.network_profile = (profile, max_bitrate_kbps);
                if let Some(tx) = s.network_profile_tx.as_ref() {
                    let _ = tx.try_send((profile, max_bitrate_kbps));
                }
                Ok(Value::Null)
            }
            Command::Sync { command } => Ok(removent_client::cloud_sync::dispatch(
                &self.shared.paths,
                command,
            )?),
            Command::List => Ok(
                json!({"connections": SavedConnections::load(&self.shared.paths)?.all(),
                "fingerprint":self.shared.identity.fingerprint_hex()}),
            ),
            Command::Save {
                request,
                name,
                id,
                credential_id,
                insert_only,
            } => self.save_connection(&request, name, id, credential_id, insert_only),
            Command::Delete { id } => {
                SavedConnections::load(&self.shared.paths)?.remove_with_password(&id)?;
                Ok(Value::Null)
            }
            Command::DeleteConfirmed { bookmark } => Ok(json!(
                SavedConnections::load(&self.shared.paths)?.remove_confirmed(&bookmark)?
            )),
            Command::WakeSend {
                id,
                mac_address,
                destination,
                port,
            } => wake::send_wake(
                &self.shared.paths,
                self.runtime.as_ref().unwrap(),
                id.as_deref(),
                mac_address.as_deref(),
                destination.as_deref(),
                port.as_deref(),
            ),
            Command::WakeConfigure {
                id,
                request,
                name,
                mac_address,
                destination,
                port,
            } => wake::configure_wake(
                &self.shared.paths,
                id.as_deref(),
                request.as_ref(),
                name.as_deref(),
                mac_address.as_deref(),
                destination.as_deref(),
                port.as_deref(),
            ),
            Command::PairingAddress {
                generation,
                host,
                port,
                error,
            } => {
                #[cfg(any(target_os = "ios", target_os = "android"))]
                {
                    let mut state = self.shared.state.lock().unwrap();
                    ensure!(state.generation == generation, "Connection was cancelled");
                    let address = if let Some(error) = error {
                        Err(error)
                    } else {
                        removent_client::connection::ConnectionAddress::parse(
                            &host,
                            &port.to_string(),
                        )
                        .map_err(|e| e.to_string())
                    };
                    state
                        .pairing_address
                        .take()
                        .context("No pairing lookup pending")?
                        .send(address)
                        .map_err(|_| anyhow::anyhow!("Lookup cancelled"))?;
                    Ok(Value::Null)
                }
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                {
                    let _ = (generation, host, port, error);
                    anyhow::bail!("System Bonjour is only used on iOS and Android")
                }
            }
            Command::ConfirmCertificate { generation, accept } => {
                let mut state = self.shared.state.lock().unwrap();
                ensure!(state.generation == generation, "Connection was cancelled");
                state
                    .certificate
                    .take()
                    .context("No certificate confirmation is pending")?
                    .send(accept)
                    .map_err(|_| anyhow::anyhow!("Certificate confirmation expired"))?;
                Ok(Value::Null)
            }
            Command::Pin {
                generation,
                pin,
                remember,
            } => {
                let mut s = self.shared.state.lock().unwrap();
                ensure!(
                    s.auth_mode.valid_input(&pin),
                    "Enter a valid system account, password or six-digit code"
                );
                ensure!(s.generation == generation, "Connection was cancelled");
                s.pin
                    .take()
                    .context("No pairing request is pending")?
                    .send(credentials::Answer {
                        value: pin,
                        remember,
                    })
                    .map_err(|_| anyhow::anyhow!("Pairing expired"))?;
                Ok(Value::Null)
            }
            Command::Input { generation, event } => {
                let messages = event.messages()?;
                let result = {
                    let s = self.shared.state.lock().unwrap();
                    ensure!(s.generation == generation, "Connection was cancelled");
                    if matches!(
                        s.recovery.state(),
                        removent_client::recovery::State::Offline
                            | removent_client::recovery::State::Reconnecting { .. }
                    ) {
                        return Ok(Value::Null);
                    }
                    let input = s.input.as_ref().context("Session is not ready")?;
                    messages.into_iter().try_for_each(|m| input.send(m))
                };
                if result.is_err() {
                    self.stop();
                } // Never continue with a lost key-up/button-up.
                result?;
                Ok(Value::Null)
            }
            Command::Clipboard { generation, text } => {
                ensure!(
                    text.len() <= removent_core::clip::MAX_CLIPBOARD_BYTES,
                    "Clipboard is too large"
                );
                let s = self.shared.state.lock().unwrap();
                ensure!(s.generation == generation, "Connection was cancelled");
                s.clipboard
                    .as_ref()
                    .context("Clipboard requires a Removent session")?
                    .set_local(&text);
                Ok(Value::Null)
            }
            Command::ReadClipboard { generation } => {
                let s = self.shared.state.lock().unwrap();
                ensure!(s.generation == generation, "Connection was cancelled");
                let text = s
                    .clipboard
                    .as_ref()
                    .context("Clipboard is unavailable")?
                    .read_latest();
                Ok(json!({"text": text}))
            }
            Command::TakeRemoteClipboard { generation } => {
                let mut s = self.shared.state.lock().unwrap();
                ensure!(s.generation == generation, "Connection was cancelled");
                Ok(json!({"text": s.remote_clipboard.take()}))
            }
            Command::WatchTextInput {
                generation,
                enabled,
            } => {
                let s = self.shared.state.lock().unwrap();
                ensure!(s.generation == generation, "Connection was cancelled");
                if let Some(tx) = &s.text_focus_watch {
                    tx.send_replace(enabled);
                }
                Ok(Value::Null)
            }
            Command::Keyframe { generation } => {
                let s = self.shared.state.lock().unwrap();
                ensure!(s.generation == generation, "Connection was cancelled");
                s.control
                    .as_ref()
                    .context("Refresh requires a Removent session")?
                    .try_send(ControlMsg::KeyframeRequest)?;
                Ok(Value::Null)
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests;

mod bookmarks;
mod clipboard;
mod compatibility;
pub(crate) mod credentials;
mod native;
mod wake;
use compatibility::{addresses, run};
use native::run_native;
