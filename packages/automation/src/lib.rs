//! Session-scoped Computer Use executor. Native objects stay on one worker.
use removent_proto::automation::{Command, Failure, Request};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

#[cfg(target_os = "android")]
pub mod android;
mod control;
pub use control::ManualInput;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
mod driver;
#[cfg(target_os = "macos")]
mod native;
#[cfg(target_os = "macos")]
pub use native::text_input_focus;
#[cfg(any(target_os = "linux", windows))]
mod portable;
pub type Outcome = Result<Value, Failure>;

pub trait Provider {
    fn execute(&mut self, command: &Command, cancel: &CancellationToken) -> Outcome;
    fn invalidate_observations(&mut self) {}
    fn has_idle_work(&self) -> bool {
        false
    }
    fn service_idle(&mut self) {}
}

struct Job {
    request: Request,
    revision: u64,
    cancel: CancellationToken,
    reply: oneshot::Sender<Outcome>,
}

enum Wake {
    Job(Job),
    Invalidate,
    Service,
    Shutdown,
}

#[derive(Clone)]
pub struct Executor {
    tx: mpsc::Sender<Job>,
    control: control::Control,
}

impl Executor {
    #[cfg(not(any(
        target_os = "macos",
        target_os = "linux",
        windows,
        target_os = "android"
    )))]
    pub async fn native(_session: CancellationToken) -> Result<Self, Failure> {
        Err(Failure::new(
            "unsupported",
            "Native Computer Use is not implemented on this platform",
        ))
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "linux",
        windows,
        target_os = "android"
    )))]
    pub async fn native_with_settings(
        session: CancellationToken,
        _settings: &removent_core::Settings,
        _existing_profiles: bool,
    ) -> Result<Self, Failure> {
        Self::native(session).await
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "linux",
        windows,
        target_os = "android"
    ))]
    pub async fn native(session: CancellationToken) -> Result<Self, Failure> {
        Self::native_with_settings(session, &removent_core::Settings::default(), false).await
    }
    #[cfg(target_os = "android")]
    pub async fn native_with_settings(
        session: CancellationToken,
        _settings: &removent_core::Settings,
        _existing_profiles: bool,
    ) -> Result<Self, Failure> {
        let permit = acquire_worker_slot(&session).await?;
        let control = control::Control::default();
        let factory = android::take_provider_factory()?;
        let worker_control = android::AndroidControl(control.clone());
        let manual_guard = android::register_active_control(&control);
        Self::spawn_control(session, control, move || {
            (factory(worker_control), (manual_guard, permit))
        })
    }
    /// At most one native worker per host process, including a stalled previous session.
    /// A cancelled native OS call cannot be killed safely; never accumulate threads.
    #[cfg(target_os = "macos")]
    pub async fn native_with_settings(
        session: CancellationToken,
        settings: &removent_core::Settings,
        existing_profiles: bool,
    ) -> Result<Self, Failure> {
        let permit = acquire_worker_slot(&session).await?;
        let runtime = tokio::runtime::Handle::current();
        let control = control::Control::default();
        control.require_monitor();
        let monitor_control = control.clone();
        let monitor_session = session.clone();
        let driver = driver::Driver::new(
            settings.automation_cua_driver.clone().into(),
            settings.automation_browser_enabled,
            settings.automation_browser_enabled && existing_profiles,
        );
        let driver_pid = driver.active_pid_handle();
        Self::spawn_control(session, control, move || {
            let monitor = native::monitor::start(
                monitor_control.clone(),
                monitor_session,
                &runtime,
                permit.clone(),
                driver_pid,
            );
            (
                native::Native::new(runtime, monitor_control, driver),
                (monitor, permit),
            )
        })
    }
    /// Portable desktop Computer Use worker hosting Cua Driver without macOS-specific CG/AX APIs.
    #[cfg(any(target_os = "linux", windows))]
    pub async fn native_with_settings(
        session: CancellationToken,
        settings: &removent_core::Settings,
        existing_profiles: bool,
    ) -> Result<Self, Failure> {
        let permit = acquire_worker_slot(&session).await?;
        let control = control::Control::default();
        let worker_control = control.clone();
        let driver = driver::Driver::new(
            settings.automation_cua_driver.clone().into(),
            settings.automation_browser_enabled,
            settings.automation_browser_enabled && existing_profiles,
        );
        Self::spawn_control(session, control, move || {
            (portable::Portable::new(worker_control, driver), permit)
        })
    }

    pub fn spawn<P: Provider + 'static, G: 'static>(
        session: CancellationToken,
        factory: impl FnOnce() -> (P, G) + Send + 'static,
    ) -> Result<Self, Failure> {
        Self::spawn_control(session, control::Control::default(), factory)
    }

    fn spawn_control<P: Provider + 'static, G: 'static>(
        session: CancellationToken,
        control: control::Control,
        factory: impl FnOnce() -> (P, G) + Send + 'static,
    ) -> Result<Self, Failure> {
        let (tx, mut rx) = mpsc::channel::<Job>(4);
        let runtime = tokio::runtime::Handle::current();
        let worker_control = control.clone();
        std::thread::Builder::new()
            .name("removent-automation".into())
            .spawn(move || {
                // Keep the monitor and singleton lease alive until the provider
                // has finished shutting down its driver, including on unwind.
                let (provider, guard) = factory();
                let _guard = guard;
                let mut provider = provider;
                let mut ledger = Ledger::default();
                let mut observed_revision = 0;
                loop {
                    let service_idle = provider.has_idle_work();
                    let next = runtime.block_on(async {
                        tokio::select! { biased;
                            _ = session.cancelled() => Wake::Shutdown,
                            _ = worker_control.observations_changed() => Wake::Invalidate,
                            job = rx.recv() => job.map_or(Wake::Shutdown, Wake::Job),
                            _ = tokio::time::sleep(std::time::Duration::from_millis(250)), if service_idle => Wake::Service,
                        }
                    });
                    let job = match next {
                        Wake::Shutdown => break,
                        Wake::Service => {
                            provider.service_idle();
                            continue;
                        }
                        Wake::Invalidate => {
                            let revision = worker_control.revision();
                            if observed_revision != revision {
                                provider.invalidate_observations();
                                observed_revision = revision;
                            }
                            continue;
                        }
                        Wake::Job(job) => job,
                    };
                    let revision = worker_control.revision();
                    if observed_revision != revision {
                        provider.invalidate_observations();
                        observed_revision = revision;
                    }
                    let result = ledger.run(&job.request, &job.cancel, || {
                        if let Command::ResumeControl { revision } = job.request.command {
                            return worker_control.resume(revision);
                        }
                        if job.request.command.mutates() {
                            if job.revision != worker_control.revision() {
                                return Err(control::changed());
                            }
                            let active = worker_control.begin(
                                &job.request.operation_id,
                                job.request.control_revision.unwrap_or(0),
                                job.cancel.clone(),
                            )?;
                            let outcome = provider.execute(&job.request.command, &job.cancel);
                            if active.interrupted() {
                                Err(control::changed())
                            } else {
                                outcome
                            }
                        } else {
                            let outcome = provider.execute(&job.request.command, &job.cancel);
                            if worker_control.revision() != revision {
                                Err(control::changed())
                            } else {
                                outcome
                            }
                        }
                    });
                    let _ = job.reply.send(result);
                }
            })
            .map_err(|_| Failure::new("unavailable", "Cannot start native worker"))?;
        Ok(Self { tx, control })
    }

    pub async fn manual_input(&self, held: bool) -> Result<ManualInput, Failure> {
        self.control.manual_input(held).await
    }
    /// Platform listener entry point. This is never exposed as an RVP command.
    pub fn local_input(&self, held: bool) {
        self.control.local_input(held);
    }
    pub async fn execute(&self, request: Request, cancel: CancellationToken) -> Outcome {
        request.validate()?;
        if matches!(request.command, Command::ControlStatus {}) {
            return Ok(self.control.status());
        }
        let revision = self.control.revision();
        let cancel = cancel.child_token();
        let _cancel_on_drop = cancel.clone().drop_guard();
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job {
                request,
                revision,
                cancel,
                reply,
            })
            .map_err(|_| Failure::new("busy", "Automation queue is full or closed"))?;
        rx.await
            .map_err(|_| Failure::new("session_closed", "Automation session ended"))?
    }
}

#[derive(Default)]
struct Ledger {
    // Never evict mutation IDs during a session: retrying an older ID must not repeat input.
    completed: HashMap<String, ([u8; 32], Outcome)>,
}

impl Ledger {
    fn run(
        &mut self,
        request: &Request,
        cancel: &CancellationToken,
        execute: impl FnOnce() -> Outcome,
    ) -> Outcome {
        request.validate()?;
        let mut command = serde_json::to_value(&request.command).expect("validated command");
        // The driver argument object may arrive in a different key order on a
        // retry, including builds where serde_json preserves insertion order.
        command.sort_all_objects();
        let digest: [u8; 32] =
            Sha256::digest(serde_json::to_vec(&command).expect("JSON value serializes")).into();
        if let Some((previous, outcome)) = self.completed.get(&request.operation_id) {
            return if previous == &digest {
                outcome.clone()
            } else {
                Err(Failure::new(
                    "operation_conflict",
                    "Operation ID was already used with different arguments",
                ))
            };
        }
        if request.command.mutates() && self.completed.len() >= 4096 {
            return Err(Failure::new(
                "session_limit",
                "Reconnect before issuing more operations",
            ));
        }
        let result = check_cancel(cancel).and_then(|_| execute());
        if request.command.mutates() {
            self.completed
                .insert(request.operation_id.clone(), (digest, result.clone()));
        }
        result
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    windows,
    target_os = "android"
))]
async fn acquire_worker_slot(
    session: &CancellationToken,
) -> Result<std::sync::Arc<tokio::sync::OwnedSemaphorePermit>, Failure> {
    static SLOT: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    let slot = SLOT
        .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1)))
        .clone();
    // A previous session may have closed RVP before its driver and
    // listener exit. Admit a fast reconnect after they finish cleanup.
    let acquire = tokio::time::timeout(std::time::Duration::from_secs(3), slot.acquire_owned());
    let permit = tokio::select! { biased;
        _ = session.cancelled() => return Err(Failure::new("session_closed", "Automation session ended")),
        result = acquire => result.ok().and_then(Result::ok)
            .ok_or_else(|| Failure::new("busy", "Native worker is still stopping"))?,
    };
    Ok(std::sync::Arc::new(permit))
}

#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    windows,
    target_os = "android"
))]
pub fn displays_json() -> Vec<Value> {
    removent_input::DisplayGeometry::all()
        .into_iter()
        .map(|g| {
            serde_json::json!({
                "id": u64::from(g.id),
                "w_px": g.width_px as u32,
                "h_px": g.height_px as u32,
                "scale": g.scale as f32,
                "dpi": (96.0 * g.scale) as u32,
                "is_main": g.is_main,
                "origin_x": g.origin_x,
                "origin_y": g.origin_y,
                "width_pt": g.width_pt,
                "height_pt": g.height_pt,
            })
        })
        .collect()
}

pub(crate) fn check_cancel(cancel: &CancellationToken) -> Result<(), Failure> {
    if cancel.is_cancelled() {
        Err(Failure::new(
            "cancelled",
            "Operation cancelled; earlier input may have been applied",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
