//! Android `AUT1` Computer Use provider registry and human-takeover wiring.

use crate::{Outcome, Provider, control::Control};
use removent_proto::automation::Failure;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone)]
pub struct AndroidControl(pub(crate) Control);

impl AndroidControl {
    pub fn can_mutate(&self) -> bool {
        self.0.can_mutate()
    }

    pub fn monitor_status(&self) -> serde_json::Value {
        self.0.monitor_status()
    }
}

pub type AndroidProviderFactory =
    Arc<dyn Fn(AndroidControl) -> Box<dyn Provider + Send> + Send + Sync>;

pub(crate) struct BoxedProvider(Box<dyn Provider + Send>);

impl Provider for BoxedProvider {
    fn execute(
        &mut self,
        command: &removent_proto::automation::Command,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Outcome {
        self.0.execute(command, cancel)
    }

    fn invalidate_observations(&mut self) {
        self.0.invalidate_observations();
    }

    fn has_idle_work(&self) -> bool {
        self.0.has_idle_work()
    }

    fn service_idle(&mut self) {
        self.0.service_idle();
    }
}

static FACTORY: OnceLock<AndroidProviderFactory> = OnceLock::new();
static ACTIVE_CONTROL: Mutex<Option<Control>> = Mutex::new(None);

pub fn set_android_provider(factory: AndroidProviderFactory) {
    let _ = FACTORY.set(factory);
}

pub(crate) fn take_provider_factory()
-> Result<Arc<dyn Fn(AndroidControl) -> BoxedProvider + Send + Sync>, Failure> {
    let factory = FACTORY.get().cloned().ok_or_else(|| {
        Failure::new(
            "unavailable",
            "Android accessibility automation is unavailable",
        )
    })?;
    Ok(Arc::new(move |control| BoxedProvider(factory(control))))
}

pub(crate) struct ActiveControlGuard;

impl Drop for ActiveControlGuard {
    fn drop(&mut self) {
        *ACTIVE_CONTROL.lock().unwrap() = None;
    }
}

pub(crate) fn register_active_control(control: &Control) -> ActiveControlGuard {
    *ACTIVE_CONTROL.lock().unwrap() = Some(control.clone());
    ActiveControlGuard
}

/// Called by Android AccessibilityService / UI when physical user input occurs.
pub fn notify_manual_input(held: bool) {
    if let Ok(guard) = ACTIVE_CONTROL.lock()
        && let Some(control) = guard.as_ref()
    {
        control.local_input(held);
    }
}
