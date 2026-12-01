use removent_proto::{KeyKind, KeyModifiers, ScrollPhase};

pub const UNICODE_ONLY_VK: u16 = 0xffff;

pub fn modifier_of_vk(vk_code: u16) -> Option<KeyModifiers> {
    match vk_code {
        0x37 | 0x36 => Some(KeyModifiers::COMMAND),
        0x38 | 0x3C => Some(KeyModifiers::SHIFT),
        0x3A | 0x3D => Some(KeyModifiers::OPTION),
        0x3B | 0x3E => Some(KeyModifiers::CONTROL),
        0x39 => Some(KeyModifiers::CAPS_LOCK),
        0x3F => Some(KeyModifiers::FUNCTION),
        _ => None,
    }
}

#[derive(Default)]
pub struct KeyboardInjector {
    pub modifiers: KeyModifiers,
}

impl KeyboardInjector {
    pub fn inject(
        &mut self,
        _vk: u16,
        mods: KeyModifiers,
        _kind: KeyKind,
        _text: Option<char>,
    ) -> Result<(), String> {
        self.modifiers = mods;
        Ok(())
    }
}

pub fn inject_key(
    _vk: u16,
    _mods: KeyModifiers,
    _kind: KeyKind,
    _text: Option<char>,
) -> Result<(), String> {
    Ok(())
}

pub fn build_key(_vk: u16, _mods: KeyModifiers, _kind: KeyKind) -> Result<(), String> {
    Ok(())
}

pub fn inject_scroll_pixels(_dx: f64, _dy: f64, _phase: ScrollPhase) -> Result<(), String> {
    Ok(())
}

#[derive(Default)]
pub struct ScrollInjector;

impl ScrollInjector {
    pub fn inject(&mut self, _dx: f64, _dy: f64, _phase: ScrollPhase) -> Result<(), String> {
        Ok(())
    }
}

pub fn key_text(vk: u16, mods: KeyModifiers, unicode: Option<char>) -> Option<char> {
    if mods.intersects(KeyModifiers::COMMAND | KeyModifiers::CONTROL)
        || matches!(vk, 0x24 | 0x30 | 0x33 | 0x35 | 0x4C | 0x72..=0x7E)
    {
        return None;
    }
    unicode.filter(|c| !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(c))
}
