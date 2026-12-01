//! Android host trackpad gesture stub (Android receives touch/system actions instead).

use removent_proto::{GestureKind, GesturePhase, KeyModifiers};

#[derive(Default)]
pub struct GestureInjector;

impl GestureInjector {
    pub fn inject(
        &mut self,
        _kind: GestureKind,
        _phase: GesturePhase,
        _delta: f64,
        _velocity: f64,
        _modifiers: KeyModifiers,
    ) -> Result<(), String> {
        Ok(())
    }
}
