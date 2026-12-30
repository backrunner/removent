//! Only reference gaps wait. The steady-state decoder has no jitter buffer.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const MAX_WAIT: Duration = Duration::from_millis(45);

#[derive(Default)]
pub(super) struct Reorder {
    retired: AtomicU64,
    repair: Mutex<Option<(u64, Instant)>>,
}

impl Reorder {
    pub(super) fn retire(&self, id: u64) {
        self.retired.fetch_max(id, Ordering::Release);
    }

    pub(super) fn retired(&self) -> u64 {
        self.retired.load(Ordering::Acquire)
    }

    pub(super) fn repairing(&self, id: u64, until: Instant) {
        *self.repair.lock().unwrap() = Some((id, until));
    }

    pub(super) fn deadline(&self, id: u64, start: Instant, wait: Duration) -> Instant {
        let normal = start + wait;
        match *self.repair.lock().unwrap() {
            Some((pending, until)) if id == pending => normal.max(until.min(start + MAX_WAIT)),
            _ => normal,
        }
    }
}

#[derive(Default)]
pub(super) struct ReorderWindow {
    late: Duration,
}

impl ReorderWindow {
    pub(super) fn observe(&mut self, late: Duration) {
        // Fast attack, slow decay across subsequent in-order frames.
        self.late = late.min(MAX_WAIT).max(self.late.mul_f32(0.94));
    }

    pub(super) fn wait(&self, rtt: Duration) -> Duration {
        (rtt / 4 + Duration::from_millis(4))
            .max(self.late + Duration::from_millis(3))
            .clamp(Duration::from_millis(8), Duration::from_millis(30))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reorder_delay_decays_and_repairs_only_extend_the_requested_gap() {
        let mut w = ReorderWindow::default();
        let lan = Duration::from_millis(4);
        let short = w.wait(lan);
        assert_eq!(short, Duration::from_millis(8));
        assert_eq!(w.wait(Duration::from_secs(1)), Duration::from_millis(30));
        w.observe(Duration::from_millis(17));
        assert_eq!(w.wait(lan), Duration::from_millis(20));
        for _ in 0..32 {
            w.observe(Duration::ZERO);
        }
        assert_eq!(w.wait(lan), short);
        let r = Reorder::default();
        let now = Instant::now();
        r.repairing(2, now + Duration::from_secs(1));
        assert_eq!(r.deadline(1, now, short), now + short);
        assert_eq!(r.deadline(2, now, short), now + MAX_WAIT);
    }
}
