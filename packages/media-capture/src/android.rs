//! Push-based Android MediaProjection + AudioPlaybackCapture adapter.

use crate::{CapturedVideoFrame, health::CaptureHealth};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("screen capture: {0}")]
    Sc(String),
    #[error("display {0} not found")]
    DisplayNotFound(u32),
    #[error("screen capture permission: {0}")]
    NotAuthorized(String),
}

pub struct AudioFrame {
    pub samples: Vec<i16>,
    pub pts_micros: i64,
}

struct ActiveCapture {
    video: removent_core::latest::Sender<CapturedVideoFrame>,
    audio: Option<mpsc::Sender<AudioFrame>>,
    width: usize,
    height: usize,
    generation: u64,
    health: Arc<Mutex<CaptureHealth>>,
    stopped_tx: mpsc::Sender<CaptureError>,
}

struct LastRgbaFrame {
    bytes: Vec<u8>,
    width: usize,
    height: usize,
    pts_us: i64,
}

static ACTIVE: Mutex<Option<ActiveCapture>> = Mutex::new(None);
static LAST_RGBA: Mutex<Option<LastRgbaFrame>> = Mutex::new(None);
static PERMISSION_GRANTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub struct SckCapture {
    generation: u64,
    stopped: Option<mpsc::Receiver<CaptureError>>,
    health: Arc<Mutex<CaptureHealth>>,
}

impl Drop for SckCapture {
    fn drop(&mut self) {
        let mut guard = ACTIVE.lock().unwrap();
        if guard
            .as_ref()
            .is_some_and(|c| c.generation == self.generation)
        {
            *guard = None;
        }
    }
}

impl SckCapture {
    pub fn take_stopped_rx(&mut self) -> Option<mpsc::Receiver<CaptureError>> {
        self.stopped.take()
    }

    pub fn health_failure(&self) -> Option<&'static str> {
        self.health.lock().unwrap().failure(Instant::now())
    }
}

pub fn set_android_capture_permission(granted: bool) {
    PERMISSION_GRANTED.store(granted, std::sync::atomic::Ordering::Release);
}

pub fn request_screen_capture_access() -> Result<(), CaptureError> {
    if PERMISSION_GRANTED.load(std::sync::atomic::Ordering::Acquire) {
        Ok(())
    } else {
        Err(CaptureError::NotAuthorized(
            "Screen capture permission was not granted".into(),
        ))
    }
}

pub fn start_display_capture(
    id: u32,
    w: u32,
    h: u32,
    video: removent_core::latest::Sender<CapturedVideoFrame>,
    audio: Option<mpsc::Sender<AudioFrame>>,
) -> Result<SckCapture, CaptureError> {
    start_remote_capture(id, w, h, video, audio, 60)
}

pub fn is_android_capture_active() -> bool {
    ACTIVE.lock().is_ok_and(|guard| guard.is_some())
}

pub fn clear_cached_android_frame() {
    if let Ok(mut guard) = LAST_RGBA.lock() {
        *guard = None;
    }
}

fn rgba_to_bgra_frame(
    rgba: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    pts_us: i64,
    generation: u64,
) -> Option<CapturedVideoFrame> {
    let expected = src_w.saturating_mul(src_h).saturating_mul(4);
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 || rgba.len() < expected {
        return None;
    }
    let mut bgra = if src_w == dst_w && src_h == dst_h {
        rgba[..expected].to_vec()
    } else {
        let img =
            image::RgbaImage::from_raw(src_w as u32, src_h as u32, rgba[..expected].to_vec())?;
        image::imageops::resize(
            &img,
            dst_w as u32,
            dst_h as u32,
            image::imageops::FilterType::Triangle,
        )
        .into_raw()
    };
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let mut frame = CapturedVideoFrame::new(bgra, dst_w, dst_h, pts_us);
    frame.generation = generation;
    Some(frame)
}

pub fn start_remote_capture(
    _id: u32,
    w: u32,
    h: u32,
    video: removent_core::latest::Sender<CapturedVideoFrame>,
    audio: Option<mpsc::Sender<AudioFrame>>,
    _fps: u8,
) -> Result<SckCapture, CaptureError> {
    request_screen_capture_access()?;
    if w == 0 || h == 0 {
        return Err(CaptureError::Sc("invalid capture dimensions".into()));
    }
    // Static Android screens emit no new ImageReader frames; use event-driven health
    // and immediately seed the new session from the cached screen frame if present.
    let health = Arc::new(Mutex::new(CaptureHealth::new(Instant::now())));
    let (stopped_tx, stopped_rx) = mpsc::channel(1);
    let generation = crate::next_capture_generation();
    if let Ok(guard) = LAST_RGBA.lock()
        && let Some(cached) = guard.as_ref()
        && let Some(frame) = rgba_to_bgra_frame(
            &cached.bytes,
            cached.width,
            cached.height,
            w as usize,
            h as usize,
            cached.pts_us,
            generation,
        )
        && video.send(frame).is_ok()
    {
        health.lock().unwrap().frame();
    }
    *ACTIVE.lock().unwrap() = Some(ActiveCapture {
        video,
        audio,
        width: w as usize,
        height: h as usize,
        generation,
        health: health.clone(),
        stopped_tx,
    });
    Ok(SckCapture {
        generation,
        stopped: Some(stopped_rx),
        health,
    })
}

/// Pushes an `RGBA_8888` frame produced by `ImageReader` into the active session.
pub fn push_android_rgba_frame(rgba: &[u8], src_w: usize, src_h: usize, pts_us: i64) -> bool {
    let expected = src_w.saturating_mul(src_h).saturating_mul(4);
    if src_w == 0 || src_h == 0 || rgba.len() < expected {
        return false;
    }
    if let Ok(mut last) = LAST_RGBA.lock() {
        *last = Some(LastRgbaFrame {
            bytes: rgba[..expected].to_vec(),
            width: src_w,
            height: src_h,
            pts_us,
        });
    }
    let Ok(guard) = ACTIVE.lock() else {
        return false;
    };
    let Some(active) = guard.as_ref() else {
        return false;
    };
    let Some(frame) = rgba_to_bgra_frame(
        &rgba[..expected],
        src_w,
        src_h,
        active.width,
        active.height,
        pts_us,
        active.generation,
    ) else {
        return false;
    };
    let sent = active.video.send(frame).is_ok();
    if sent {
        active.health.lock().unwrap().frame();
    }
    sent
}

/// Pushes stereo 48kHz PCM16 audio samples captured via `AudioPlaybackCapture`.
pub fn push_android_audio_frame(samples: Vec<i16>, pts_micros: i64) -> bool {
    let Ok(guard) = ACTIVE.lock() else {
        return false;
    };
    let Some(active) = guard.as_ref() else {
        return false;
    };
    let Some(audio) = active.audio.as_ref() else {
        return false;
    };
    audio
        .try_send(AudioFrame {
            samples,
            pts_micros,
        })
        .is_ok()
}

/// Signals capture termination (e.g., MediaProjection revoked).
pub fn notify_android_capture_stopped(reason: &str, unauthorized: bool) {
    if let Ok(guard) = ACTIVE.lock()
        && let Some(active) = guard.as_ref()
    {
        if unauthorized {
            set_android_capture_permission(false);
        }
        let err = if unauthorized {
            CaptureError::NotAuthorized(reason.to_string())
        } else {
            CaptureError::Sc(reason.to_string())
        };
        let _ = active.stopped_tx.try_send(err);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_screen_replays_cached_frame_without_health_timeout() {
        clear_cached_android_frame();
        set_android_capture_permission(true);
        assert!(!is_android_capture_active());
        assert!(!push_android_rgba_frame(
            &[
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255
            ],
            2,
            2,
            100
        ));

        let (tx, mut rx) = removent_core::latest::channel();
        let cap = start_remote_capture(1, 2, 2, tx, None, 60).unwrap();
        assert!(is_android_capture_active());
        let first = rx.try_recv().expect("cached frame should seed immediately");
        assert_eq!(first.width, 2);
        assert_eq!(first.height, 2);
        assert!(
            cap.health
                .lock()
                .unwrap()
                .failure(Instant::now() + std::time::Duration::from_secs(30))
                .is_none()
        );
        drop(cap);
        assert!(!is_android_capture_active());
    }
}
