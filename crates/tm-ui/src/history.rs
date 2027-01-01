//! Device history view built from `tm_core::Sampler::history`.
//!
//! The backend keeps a time-based 15-minute ring buffer of device samples.
//! On every update the UI rebuilds a per-series store from the last 15 minutes
//! and slices the requested 1 / 5 / 15 minute window by sample timestamps.

use std::collections::{HashMap, VecDeque};

use tm_core::{HistorySample, HistoryWindow};

use crate::settings::{GraphWindow, UpdateInterval};

/// Maximum samples retained per metric series (covers 15 min at 0.5 s).
pub const MAX_SAMPLES: usize = 1800;

/// Number of points spanning a given time window at the active sampling interval.
pub fn window_capacity(window: GraphWindow, interval: UpdateInterval) -> usize {
    let slots = (window.seconds() * 1000 / interval.millis().max(100)) as usize;
    slots.clamp(12, MAX_SAMPLES)
}

#[derive(Clone, Debug)]
pub struct History {
    /// (timestamp ms, value), oldest first.
    buf: VecDeque<(u64, Option<f64>)>,
    cap: usize,
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(cap.min(256)),
            cap,
        }
    }

    pub fn push(&mut self, ts_ms: u64, value: Option<f64>) {
        let value = value.filter(|v| v.is_finite());
        if self.buf.len() == self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back((ts_ms, value));
    }

    /// Samples recorded within `window_ms` before the newest sample.
    pub fn since(&self, window_ms: u64) -> Vec<Option<f64>> {
        let Some(&(newest, _)) = self.buf.back() else {
            return Vec::new();
        };
        let cutoff = newest.saturating_sub(window_ms);
        self.buf
            .iter()
            .filter(|(ts, _)| *ts >= cutoff)
            .map(|(_, v)| *v)
            .collect()
    }

    #[cfg(test)]
    pub fn last_n(&self, n: usize) -> Vec<Option<f64>> {
        let len = self.buf.len();
        let skip = len.saturating_sub(n);
        self.buf.iter().skip(skip).map(|(_, v)| *v).collect()
    }
}

#[derive(Default)]
pub struct HistoryStore {
    series: HashMap<(String, String), History>,
}

impl HistoryStore {
    pub fn push_at(&mut self, device: &str, metric: &str, ts_ms: u64, value: Option<f64>) {
        let key = (device.to_owned(), metric.to_owned());
        self.series
            .entry(key)
            .or_insert_with(|| History::new(MAX_SAMPLES))
            .push(ts_ms, value);
    }

    /// Rebuilds the store from backend history samples (oldest first).
    pub fn load(
        &mut self,
        samples: &[HistorySample],
        mut record: impl FnMut(&mut Self, &HistorySample),
    ) {
        self.series.clear();
        for s in samples {
            record(self, s);
        }
    }

    /// Returns the samples of the given device/metric within `window`.
    pub fn values_window(
        &self,
        device: &str,
        metric: &str,
        window: GraphWindow,
    ) -> Vec<Option<f64>> {
        self.series
            .get(&(device.to_owned(), metric.to_owned()))
            .map(|h| h.since(window.seconds() * 1000))
            .unwrap_or_default()
    }

    /// Returns up to `slots` most recent samples for the given device/metric.
    #[cfg(test)]
    pub fn values_n(&self, device: &str, metric: &str, slots: usize) -> Vec<Option<f64>> {
        self.series
            .get(&(device.to_owned(), metric.to_owned()))
            .map(|h| h.last_n(slots))
            .unwrap_or_default()
    }

    /// Convenience helper for the default 60-sample (1 min at 1 s) slice.
    #[cfg(test)]
    pub fn values(&self, device: &str, metric: &str) -> Vec<Option<f64>> {
        self.values_n(device, metric, 60)
    }
}

/// Maps a UI graph window to the backend history window.
pub fn backend_window(window: GraphWindow) -> HistoryWindow {
    match window {
        GraphWindow::Min1 => HistoryWindow::M1,
        GraphWindow::Min5 => HistoryWindow::M5,
        GraphWindow::Min15 => HistoryWindow::M15,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_caps_at_capacity_and_slices_windows() {
        let mut h = History::new(900);
        for i in 0..1000u64 {
            h.push(i * 1000, if i % 10 == 0 { None } else { Some(i as f64) });
        }
        let all = h.last_n(900);
        assert_eq!(all.len(), 900);
        assert_eq!(all[0], None); // i = 100
        assert_eq!(all[899], Some(999.0));

        let min1 = h.last_n(60);
        assert_eq!(min1.len(), 60);
        assert_eq!(min1[0], None); // i = 940
        assert_eq!(min1[59], Some(999.0));

        let min5 = h.last_n(300);
        assert_eq!(min5.len(), 300);
        assert_eq!(min5[0], None); // i = 700
    }

    #[test]
    fn window_capacity_scales_with_interval() {
        assert_eq!(window_capacity(GraphWindow::Min1, UpdateInterval::Sec1), 60);
        assert_eq!(
            window_capacity(GraphWindow::Min5, UpdateInterval::Sec1),
            300
        );
        assert_eq!(
            window_capacity(GraphWindow::Min15, UpdateInterval::Sec1),
            900
        );
        assert_eq!(
            window_capacity(GraphWindow::Min15, UpdateInterval::Ms500),
            1800
        );
        assert_eq!(window_capacity(GraphWindow::Min1, UpdateInterval::Sec5), 12);
    }

    #[test]
    fn since_slices_by_timestamp_independent_of_interval() {
        let mut h = History::new(MAX_SAMPLES);
        // 0.5 s interval for 2 minutes: 240 samples.
        for i in 0..240u64 {
            h.push(i * 500, Some(i as f64));
        }
        let one_min = h.since(60_000);
        assert_eq!(one_min.len(), 121);
        assert_eq!(one_min[0], Some(119.0));
        assert_eq!(h.since(900_000).len(), 240);
    }

    #[test]
    fn backend_window_maps_all_graph_windows() {
        assert_eq!(backend_window(GraphWindow::Min1), HistoryWindow::M1);
        assert_eq!(backend_window(GraphWindow::Min5), HistoryWindow::M5);
        assert_eq!(backend_window(GraphWindow::Min15), HistoryWindow::M15);
    }

    #[test]
    fn nan_and_inf_are_stored_as_none() {
        let mut h = History::new(4);
        h.push(0, Some(f64::NAN));
        h.push(1000, Some(f64::INFINITY));
        h.push(2000, Some(12.5));
        assert_eq!(h.last_n(4), vec![None, None, Some(12.5)]);
    }
}
