use std::sync::{Arc, OnceLock};

#[derive(Debug, thiserror::Error)]
pub enum ClipboardError {
    #[error("clipboard unavailable")]
    Unavailable,
    #[error("unsupported clipboard format")]
    UnsupportedFormat,
    #[error("clipboard has no text")]
    NoContent,
}

pub trait AndroidClipboard: Send + Sync {
    fn change_count(&self) -> Result<u64, String>;
    fn read_text(&self) -> Result<Option<String>, String>;
    fn write_text(&self, text: &str) -> Result<(), String>;
}

static PROVIDER: OnceLock<Arc<dyn AndroidClipboard>> = OnceLock::new();

pub fn set_android_clipboard(provider: Arc<dyn AndroidClipboard>) {
    let _ = PROVIDER.set(provider);
}

pub fn change_count() -> Result<u64, ClipboardError> {
    let provider = PROVIDER.get().ok_or(ClipboardError::Unavailable)?;
    provider
        .change_count()
        .map_err(|_| ClipboardError::Unavailable)
}

pub fn read(format: removent_proto::ClipFormat) -> Result<Vec<u8>, ClipboardError> {
    if format != removent_proto::ClipFormat::TextUtf8 {
        return Err(ClipboardError::UnsupportedFormat);
    }
    Ok(read_text()?.into_bytes())
}

pub fn read_text() -> Result<String, ClipboardError> {
    let provider = PROVIDER.get().ok_or(ClipboardError::Unavailable)?;
    match provider
        .read_text()
        .map_err(|_| ClipboardError::Unavailable)?
    {
        Some(text) if !text.is_empty() => Ok(text),
        _ => Err(ClipboardError::NoContent),
    }
}

pub fn write_text(text: &str) -> Result<(), ClipboardError> {
    let provider = PROVIDER.get().ok_or(ClipboardError::Unavailable)?;
    provider
        .write_text(text)
        .map_err(|_| ClipboardError::Unavailable)
}
