//! Low-latency stereo PCM-float playback via Android NDK AAudio.

use removent_client::audio::{AudioQueue, AudioRenderer};
use std::ffi::c_void;
use std::ptr;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

const MAX_CALLBACK_FRAMES: usize = 4096;

struct CallbackCtx {
    renderer: AudioRenderer,
    rate: u32,
    left: [f32; MAX_CALLBACK_FRAMES],
    right: [f32; MAX_CALLBACK_FRAMES],
    disconnected: AtomicBool,
}

unsafe extern "C" fn data_callback(
    _stream: *mut ndk_sys::AAudioStream,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    num_frames: i32,
) -> ndk_sys::aaudio_data_callback_result_t {
    if user_data.is_null() || audio_data.is_null() || num_frames <= 0 {
        return ndk_sys::AAUDIO_CALLBACK_RESULT_CONTINUE as i32;
    }
    let ctx = unsafe { &mut *(user_data as *mut CallbackCtx) };
    let frames = (num_frames as usize).min(MAX_CALLBACK_FRAMES);
    ctx.renderer
        .render(frames, ctx.rate, Instant::now(), |i, pair| {
            ctx.left[i] = pair[0];
            ctx.right[i] = pair[1];
        });
    let out = unsafe { std::slice::from_raw_parts_mut(audio_data as *mut f32, frames * 2) };
    for i in 0..frames {
        out[i * 2] = ctx.left[i];
        out[i * 2 + 1] = ctx.right[i];
    }
    ndk_sys::AAUDIO_CALLBACK_RESULT_CONTINUE as i32
}

unsafe extern "C" fn error_callback(
    _stream: *mut ndk_sys::AAudioStream,
    user_data: *mut c_void,
    _error: ndk_sys::aaudio_result_t,
) {
    if !user_data.is_null() {
        let ctx = unsafe { &*(user_data as *const CallbackCtx) };
        ctx.disconnected.store(true, Ordering::Release);
    }
}

pub struct AndroidAudioPlayer {
    stream: *mut ndk_sys::AAudioStream,
    ctx: *mut CallbackCtx,
}

// SAFETY: stream handle is only started at creation and stopped/closed on Drop.
unsafe impl Send for AndroidAudioPlayer {}

impl AndroidAudioPlayer {
    pub fn start(queue: Arc<AudioQueue>, rate: u32) -> Result<Self, String> {
        let sample_rate = rate.clamp(8_000, 192_000);
        let mut builder: *mut ndk_sys::AAudioStreamBuilder = ptr::null_mut();
        let rc = unsafe { ndk_sys::AAudio_createStreamBuilder(&mut builder) };
        if rc != 0 || builder.is_null() {
            return Err(format!("AAudio_createStreamBuilder failed: {rc}"));
        }
        let ctx = Box::into_raw(Box::new(CallbackCtx {
            renderer: AudioRenderer::new(queue),
            rate: sample_rate,
            left: [0.0; MAX_CALLBACK_FRAMES],
            right: [0.0; MAX_CALLBACK_FRAMES],
            disconnected: AtomicBool::new(false),
        }));

        unsafe {
            ndk_sys::AAudioStreamBuilder_setDirection(
                builder,
                ndk_sys::AAUDIO_DIRECTION_OUTPUT as i32,
            );
            ndk_sys::AAudioStreamBuilder_setSampleRate(builder, sample_rate as i32);
            ndk_sys::AAudioStreamBuilder_setChannelCount(builder, 2);
            ndk_sys::AAudioStreamBuilder_setFormat(builder, ndk_sys::AAUDIO_FORMAT_PCM_FLOAT);
            ndk_sys::AAudioStreamBuilder_setSharingMode(
                builder,
                ndk_sys::AAUDIO_SHARING_MODE_SHARED as i32,
            );
            ndk_sys::AAudioStreamBuilder_setPerformanceMode(
                builder,
                ndk_sys::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY as i32,
            );
            ndk_sys::AAudioStreamBuilder_setUsage(builder, ndk_sys::AAUDIO_USAGE_MEDIA as i32);
            ndk_sys::AAudioStreamBuilder_setDataCallback(builder, Some(data_callback), ctx.cast());
            ndk_sys::AAudioStreamBuilder_setErrorCallback(
                builder,
                Some(error_callback),
                ctx.cast(),
            );
        }

        let mut stream: *mut ndk_sys::AAudioStream = ptr::null_mut();
        let open_rc = unsafe { ndk_sys::AAudioStreamBuilder_openStream(builder, &mut stream) };
        unsafe {
            let _ = ndk_sys::AAudioStreamBuilder_delete(builder);
        }
        if open_rc != 0 || stream.is_null() {
            unsafe {
                drop(Box::from_raw(ctx));
            }
            return Err(format!("AAudioStreamBuilder_openStream failed: {open_rc}"));
        }

        let start_rc = unsafe { ndk_sys::AAudioStream_requestStart(stream) };
        if start_rc != 0 {
            unsafe {
                let _ = ndk_sys::AAudioStream_close(stream);
                drop(Box::from_raw(ctx));
            }
            return Err(format!("AAudioStream_requestStart failed: {start_rc}"));
        }

        Ok(Self { stream, ctx })
    }

    pub fn is_disconnected(&self) -> bool {
        unsafe { &*self.ctx }.disconnected.load(Ordering::Acquire)
    }
}

impl Drop for AndroidAudioPlayer {
    fn drop(&mut self) {
        if !self.stream.is_null() {
            unsafe {
                let _ = ndk_sys::AAudioStream_requestStop(self.stream);
                let _ = ndk_sys::AAudioStream_close(self.stream);
            }
            self.stream = ptr::null_mut();
        }
        if !self.ctx.is_null() {
            unsafe {
                drop(Box::from_raw(self.ctx));
            }
            self.ctx = ptr::null_mut();
        }
    }
}
