//! Time-based ring buffer for device-level sampler history.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::model::{HistorySample, HistoryWindow};

/// Maximum age retained in the history buffer (15 minutes).
pub const MAX_HISTORY_AGE: Duration = Duration::from_secs(900);

/// Hard cap on stored samples to keep memory bounded even at the fastest interval
/// (15 minutes at 250 ms = 3,600 samples, with headroom).
pub const MAX_HISTORY_SAMPLES: usize = 4_096;

/// Bounded, time-based ring buffer of [HistorySample]s.
#[derive(Debug, Default)]
pub(crate) struct HistoryRing {
    entries: VecDeque<(Instant, HistorySample)>,
}

impl HistoryRing {
    pub(crate) fn new() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }

    /// Inserts a sample recorded at monotonic timestamp `at` and evicts
    /// entries older than [MAX_HISTORY_AGE] or beyond [MAX_HISTORY_SAMPLES].
    pub(crate) fn push(&mut self, at: Instant, sample: HistorySample) {
        self.entries.push_back((at, sample));
        self.evict(at);
    }

    fn evict(&mut self, now: Instant) {
        while self.entries.len() > MAX_HISTORY_SAMPLES {
            self.entries.pop_front();
        }
        while let Some((ts, _)) = self.entries.front() {
            if now.saturating_duration_since(*ts) > MAX_HISTORY_AGE {
                self.entries.pop_front();
            } else {
                break;
            }
        }
    }

    /// Returns all samples within `window` relative to `now`, oldest first.
    pub(crate) fn window(&self, now: Instant, window: HistoryWindow) -> Vec<HistorySample> {
        let max_age = window.duration();
        self.entries
            .iter()
            .filter(|(ts, _)| now.saturating_duration_since(*ts) <= max_age)
            .map(|(_, sample)| sample.clone())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::mock_snapshot;

    fn sample_with_ts(ts_ms: u64) -> HistorySample {
        let mut s = HistorySample::from(&mock_snapshot());
        s.ts_ms = ts_ms;
        s
    }

    #[test]
    fn windows_filter_by_time_across_varying_intervals() {
        let mut ring = HistoryRing::new();
        let t0 = Instant::now();
        let now = t0 + Duration::from_secs(1000);
        ring.push(now - Duration::from_secs(910), sample_with_ts(1));
        ring.push(now - Duration::from_secs(840), sample_with_ts(2));
        ring.push(now - Duration::from_secs(240), sample_with_ts(3));
        ring.push(now - Duration::from_secs(30), sample_with_ts(4));
        ring.push(now, sample_with_ts(5));

        let m1: Vec<u64> = ring
            .window(now, HistoryWindow::M1)
            .iter()
            .map(|s| s.ts_ms)
            .collect();
        let m5: Vec<u64> = ring
            .window(now, HistoryWindow::M5)
            .iter()
            .map(|s| s.ts_ms)
            .collect();
        let m15: Vec<u64> = ring
            .window(now, HistoryWindow::M15)
            .iter()
            .map(|s| s.ts_ms)
            .collect();

        assert_eq!(m1, vec![4, 5]);
        assert_eq!(m5, vec![3, 4, 5]);
        assert_eq!(m15, vec![2, 3, 4, 5]);
        assert_eq!(ring.len(), 4);
    }

    #[test]
    fn ring_is_memory_bounded() {
        let mut ring = HistoryRing::new();
        let t0 = Instant::now();
        for i in 0..(MAX_HISTORY_SAMPLES + 500) {
            ring.push(
                t0 + Duration::from_millis(i as u64),
                sample_with_ts(i as u64),
            );
        }
        assert_eq!(ring.len(), MAX_HISTORY_SAMPLES);
        let latest = ring.window(
            t0 + Duration::from_millis((MAX_HISTORY_SAMPLES + 499) as u64),
            HistoryWindow::M15,
        );
        assert_eq!(latest.len(), MAX_HISTORY_SAMPLES);
        assert_eq!(latest.first().unwrap().ts_ms, 500);
        assert_eq!(
            latest.last().unwrap().ts_ms,
            (MAX_HISTORY_SAMPLES + 499) as u64
        );
    }
}
