//! Exercise idle, playback and release through the production CPAL callback.
//! The active input is one very low-level sample per block, not a test tone.
//! Measures callback delivery and OS timing, not acoustic latency.
#[path = "../src/audio.rs"]
mod audio;
use removent_client::audio::{BLOCK_SAMPLES, DecodedAudio};
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let player = audio::AudioPlayer::new().map_err(anyhow::Error::msg)?;
    let start = Instant::now();
    let mut next = start;
    let mut feed = |periods, active| {
        for _ in 0..periods {
            let at = next;
            next += Duration::from_millis(10);
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            let mut samples = vec![0; BLOCK_SAMPLES];
            if active {
                samples[BLOCK_SAMPLES / 2] = 8;
            }
            player.push(DecodedAudio {
                samples,
                pts_us: at.duration_since(start).as_micros() as i64,
                source_at: at,
                discontinuity: false,
            });
        }
    };
    feed(50, false);
    anyhow::ensure!(player.stats().callback_frames == 0, "opened on silence");
    println!("Idle {:?}", player.stats());

    // An isolated 10 ms sound must survive startup even if the device takes
    // longer to open than the regular playout buffer.
    feed(1, true);
    feed(19, false);
    anyhow::ensure!(player.stats().rendered_frames > 0, "lost first sound");
    feed(500, true);
    let stats = player.stats();
    println!("Playing {stats:?}");
    anyhow::ensure!(
        stats.rendered_frames > stats.callback_rate * 4,
        "output callback did not consume four seconds"
    );
    anyhow::ensure!(
        stats.dropped_blocks == 0 && stats.underruns == 0,
        "device continuity failed"
    );

    feed(50, false);
    let idle = player.stats().rendered_frames;
    feed(30, false);
    anyhow::ensure!(
        player.stats().rendered_frames == idle,
        "still rendering silence"
    );
    println!("Silent {:?}", player.stats());

    feed(50, true);
    anyhow::ensure!(player.stats().rendered_frames > idle, "did not resume");
    println!("Resumed {:?}", player.stats());
    std::thread::sleep(Duration::from_millis(500));
    let stopped = player.stats().rendered_frames;
    std::thread::sleep(Duration::from_millis(300));
    anyhow::ensure!(
        player.stats().rendered_frames == stopped,
        "still rendering without packets"
    );
    println!("Stopped {:?}", player.stats());
    player.clear();
    Ok(())
}
