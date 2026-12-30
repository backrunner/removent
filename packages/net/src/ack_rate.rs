//! Observe acknowledged wire bytes without changing Quinn's BBR decisions.
//! Sending and declaring loss can happen in different sampling windows.
use quinn::congestion::{Bbr, BbrConfig, Controller, ControllerFactory, ControllerMetrics};
use quinn_proto::RttEstimator;
use std::{any::Any, sync::Arc, time::Instant};

const SLICE_MS: u64 = 25;
const WINDOW: usize = 4;

#[derive(Clone)]
struct Meter {
    start: Instant,
    // Keep the current (partial) slice and four complete slices.
    slices: [(u64, u64); WINDOW + 1],
}

impl Meter {
    fn tick(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.start).as_millis() as u64 / SLICE_MS
    }

    fn ack(&mut self, now: Instant, bytes: u64) {
        let tick = self.tick(now);
        let slot = &mut self.slices[tick as usize % (WINDOW + 1)];
        if slot.0 != tick {
            *slot = (tick, 0);
        }
        slot.1 = slot.1.saturating_add(bytes);
    }

    fn kbps(&self, now: Instant) -> Option<u32> {
        let end = self.tick(now);
        let first = end.checked_sub(WINDOW as u64)?;
        let mut bytes = 0u64;
        let mut populated = 0;
        for &(tick, n) in &self.slices {
            if (first..end).contains(&tick) && n > 0 {
                bytes = bytes.saturating_add(n);
                populated += 1;
            }
        }
        // Sparse ACKs, idle senders or a single compressed ACK burst
        // are insufficient to justify a rapid change in quality.
        if populated < 3 || bytes < 4096 {
            return None;
        }
        Some((bytes.saturating_mul(8) / (SLICE_MS * WINDOW as u64)).min(u32::MAX as u64) as u32)
    }
}

pub(crate) struct Factory;
impl ControllerFactory for Factory {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(MeasuredBbr {
            inner: Bbr::new(Arc::new(BbrConfig::default()), mtu),
            meter: Meter {
                start: now,
                slices: Default::default(),
            },
        })
    }
}

#[derive(Clone)]
struct MeasuredBbr {
    inner: Bbr,
    meter: Meter,
}

pub(crate) fn recent_kbps(conn: &quinn::Connection) -> Option<u32> {
    let state = conn
        .congestion_state()
        .into_any()
        .downcast::<MeasuredBbr>()
        .ok()?;
    state.meter.kbps(Instant::now())
}

impl Controller for MeasuredBbr {
    fn on_sent(&mut self, now: Instant, bytes: u64, last: u64) {
        self.inner.on_sent(now, bytes, last);
    }
    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        limited: bool,
        rtt: &RttEstimator,
    ) {
        self.inner.on_ack(now, sent, bytes, limited, rtt);
        self.meter.ack(now, bytes);
    }
    fn on_end_acks(&mut self, now: Instant, flight: u64, limited: bool, largest: Option<u64>) {
        self.inner.on_end_acks(now, flight, limited, largest);
    }
    fn on_congestion_event(&mut self, now: Instant, sent: Instant, persistent: bool, bytes: u64) {
        self.inner.on_congestion_event(now, sent, persistent, bytes);
    }
    fn on_mtu_update(&mut self, mtu: u16) {
        self.inner.on_mtu_update(mtu);
    }
    fn window(&self) -> u64 {
        self.inner.window()
    }
    fn metrics(&self) -> ControllerMetrics {
        self.inner.metrics()
    }
    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }
    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_complete_recent_and_populated_intervals_count() {
        let start = Instant::now();
        let at = |t| start + Duration::from_millis(t);
        let mut meter = Meter {
            start,
            slices: Default::default(),
        };
        meter.ack(start, 200_000);
        assert_eq!(meter.kbps(at(100)), None);
        for t in [25, 50, 75, 100] {
            meter.ack(at(t), 5000);
            meter.ack(at(t), 1250);
        }
        meter.ack(at(125), 1_000_000);
        assert_eq!(meter.kbps(at(140)), Some(2000));
        assert_eq!(meter.kbps(at(250)), None);
        for t in [250, 275, 300, 325] {
            meter.ack(at(t), 80);
        }
        assert_eq!(meter.kbps(at(350)), None);
    }
}
