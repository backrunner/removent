//! Device-clocked system audio output; callbacks do not allocate or lock.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Data, SampleFormat};
use removent_client::audio::{AudioQueue, AudioRenderer, DecodedAudio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct AudioPlayer {
    queue: Arc<AudioQueue>,
    wake: mpsc::SyncSender<()>,
}

impl AudioPlayer {
    pub fn new() -> Result<Self, String> {
        // Keep video-only negotiation for machines without an output device.
        // Do not build or play a stream just to advertise the capability.
        if cpal::default_host().default_output_device().is_none() {
            return Err("no default audio output device".into());
        }
        let queue = Arc::new(AudioQueue::default());
        let (wake, events) = mpsc::sync_channel(1);
        let output = queue.clone();
        std::thread::Builder::new()
            .name("audio-output".into())
            .spawn(move || run_output(output, events, open_stream))
            .map_err(|e| format!("start audio output thread: {e}"))?;
        Ok(Self { queue, wake })
    }
    pub fn clear(&self) {
        self.queue.clear();
        let _ = self.wake.try_send(());
    }
    pub fn push(&self, pcm: DecodedAudio) {
        if self.queue.push(pcm) {
            let _ = self.wake.try_send(());
        }
    }
    pub fn stats(&self) -> removent_client::audio::AudioStats {
        self.queue.stats()
    }
}

// The queue owns the deadline. Only changes from idle and explicit clears
// need to wake this thread. Dropping the last player disconnects both waits.
fn run_output<S>(
    queue: Arc<AudioQueue>,
    events: mpsc::Receiver<()>,
    open: impl Fn(Arc<AudioQueue>) -> Result<S, String>,
) {
    let mut stream = None;
    loop {
        let Some(mut wait) = queue.output_remaining() else {
            // Release the device itself, including on backends where pausing
            // a stream still retains the system audio session.
            drop(stream.take());
            if events.recv().is_err() {
                return;
            }
            continue;
        };
        if stream.is_none() {
            match open(queue.clone()) {
                Ok(output) => {
                    stream = Some(output);
                    continue; // Opening the device may have taken part of the hold.
                }
                Err(error) => {
                    tracing::warn!(%error, "audio output unavailable");
                    wait = Duration::from_secs(1);
                }
            }
        }
        if matches!(
            events.recv_timeout(wait),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ) {
            return;
        }
    }
}

fn open_stream(queue: Arc<AudioQueue>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no default audio output device".to_string())?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("default output config: {e}"))?;
    let format = supported.sample_format();
    let preferred_buffer = match supported.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } if min <= max => {
            Some((supported.sample_rate() / 200).clamp(*min, *max))
        }
        _ => None,
    };
    let mut config: cpal::StreamConfig = supported.into();
    if let Some(frames) = preferred_buffer {
        config.buffer_size = cpal::BufferSize::Fixed(frames);
    }
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    let build = |config| {
        let mut renderer = AudioRenderer::new(queue.clone());
        let stats = queue.clone();
        device.build_output_stream_raw(
            config,
            format,
            move |data: &mut Data, info| {
                let timestamp = info.timestamp();
                let delay = timestamp
                    .playback
                    .checked_duration_since(timestamp.callback);
                stats.record_device_delay(delay);
                write_samples(data, &mut renderer, channels, rate);
            },
            |error| tracing::warn!(%error, "audio output stream error"),
            None,
        )
    };
    let stream = match build(config) {
        Ok(stream) => stream,
        Err(error) if preferred_buffer.is_some() => {
            tracing::warn!(%error, "small audio buffer rejected; retrying device default");
            config.buffer_size = cpal::BufferSize::Default;
            build(config).map_err(|e| format!("build default audio output stream: {e}"))?
        }
        Err(error) => return Err(format!("build audio output stream: {error}")),
    };
    stream
        .play()
        .map_err(|e| format!("start audio output stream: {e}"))?;
    tracing::info!(device = ?device.description().ok(), channels, rate, ?format, buffer = ?config.buffer_size, "audio output started");
    Ok(stream)
}

fn write_samples(data: &mut Data, renderer: &mut AudioRenderer, channels: usize, rate: u32) {
    let now = Instant::now();
    macro_rules! output {
        ($ty:ty, $convert:expr) => {
            render_as(
                data.as_slice_mut::<$ty>(),
                renderer,
                channels,
                rate,
                now,
                $convert,
            )
        };
    }
    match data.sample_format() {
        SampleFormat::F32 => output!(f32, |s| s),
        SampleFormat::F64 => output!(f64, f64::from),
        SampleFormat::I8 => output!(i8, |s: f32| (s.clamp(-1., 1.) * i8::MAX as f32) as i8),
        SampleFormat::I16 => output!(i16, |s: f32| (s.clamp(-1., 1.) * i16::MAX as f32) as i16),
        SampleFormat::I32 => output!(i32, |s: f32| (s.clamp(-1., 1.) * i32::MAX as f32) as i32),
        SampleFormat::I64 => output!(i64, |s: f32| (s.clamp(-1., 1.) * i64::MAX as f32) as i64),
        SampleFormat::U8 => output!(
            u8,
            |s: f32| ((s.clamp(-1., 1.) + 1.) * 0.5 * u8::MAX as f32) as u8
        ),
        SampleFormat::U16 => output!(
            u16,
            |s: f32| ((s.clamp(-1., 1.) + 1.) * 0.5 * u16::MAX as f32) as u16
        ),
        SampleFormat::U32 => output!(
            u32,
            |s: f32| ((s.clamp(-1., 1.) + 1.) * 0.5 * u32::MAX as f32) as u32
        ),
        SampleFormat::U64 => output!(
            u64,
            |s: f32| ((s.clamp(-1., 1.) + 1.) * 0.5 * u64::MAX as f32) as u64
        ),
        _ => data.bytes_mut().fill(0),
    }
}

fn render_as<T: Copy>(
    dst: Option<&mut [T]>,
    renderer: &mut AudioRenderer,
    channels: usize,
    rate: u32,
    now: Instant,
    convert: impl Fn(f32) -> T,
) {
    let Some(dst) = dst else { return };
    let channels = channels.max(1);
    let frames = dst.len() / channels;
    renderer.render(frames, rate, now, |i, pair| {
        for ch in 0..channels {
            let value = if channels == 1 {
                (pair[0] + pair[1]) * 0.5
            } else {
                pair[ch % 2]
            };
            dst[i * channels + ch] = convert(value);
        }
    });
    dst[frames * channels..].fill(convert(0.));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Stream(mpsc::Sender<bool>);
    impl Drop for Stream {
        fn drop(&mut self) {
            self.0.send(false).unwrap();
        }
    }

    #[test]
    fn output_opens_only_for_sound_and_releases_on_idle_clear_or_disconnect() {
        let queue = Arc::new(AudioQueue::default());
        let (wake, events) = mpsc::sync_channel(1);
        let player = AudioPlayer {
            queue: queue.clone(),
            wake,
        };
        let (changes, states) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            run_output(queue, events, |_| {
                changes.send(true).unwrap();
                Ok(Stream(changes.clone()))
            });
        });
        let push = |value| {
            player.push(DecodedAudio {
                samples: vec![value; removent_client::audio::BLOCK_SAMPLES],
                pts_us: 0,
                source_at: Instant::now(),
                discontinuity: false,
            })
        };
        let next = || states.recv_timeout(Duration::from_secs(2)).unwrap();
        push(0);
        assert!(states.recv_timeout(Duration::from_millis(30)).is_err());
        push(64);
        assert!(next());
        push(0);
        push(64);
        assert!(!next());
        push(64);
        assert!(next());
        player.clear();
        assert!(!next());
        push(64);
        assert!(next());
        drop(player);
        assert!(!next());
        thread.join().unwrap();
    }
}
