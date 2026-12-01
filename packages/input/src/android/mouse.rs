use removent_proto::{KeyModifiers, MouseKind};

#[derive(Default)]
pub struct MouseInjector;

impl MouseInjector {
    pub fn inject(
        &mut self,
        _kind: MouseKind,
        _x: f64,
        _y: f64,
        _mods: KeyModifiers,
    ) -> Result<(), String> {
        Ok(())
    }
}

pub fn inject_mouse(_kind: MouseKind, _x: f64, _y: f64) -> Result<(), String> {
    Ok(())
}
