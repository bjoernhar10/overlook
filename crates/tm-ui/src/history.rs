//! 15-minute ring buffer for time-series metrics.
//!
//! Stores up to 1800 samples per series (15 minutes at 0.5 s or 1 s) and slices
//! the requested 1 / 5 / 15 minute window. Structured as a thin store so it can
//! be swapped to `tm_core::Sampler::history` when available.

use std::collections::{HashMap, VecDeque};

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
    buf: VecDeque<Option<f64>>,
    cap: usize,
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(cap.min(256)),
            cap,
        }
    }

    pub fn push(&mut self, value: Option<f64>) {
        let value = value.filter(|v| v.is_finite());
        if self.buf.len() == self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back(value);
    }

    pub fn last_n(&self, n: usize) -> Vec<Option<f64>> {
        let len = self.buf.len();
        let skip = len.saturating_sub(n);
        self.buf.iter().skip(skip).copied().collect()
    }
}

#[derive(Default)]
pub struct HistoryStore {
    series: HashMap<(String, String), History>,
}

impl HistoryStore {
    pub fn push(&mut self, device: &str, metric: &str, value: Option<f64>) {
        let key = (device.to_owned(), metric.to_owned());
        self.series
            .entry(key)
            .or_insert_with(|| History::new(MAX_SAMPLES))
            .push(value);
    }

    /// Returns up to `slots` most recent samples for the given device/metric.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_caps_at_capacity_and_slices_windows() {
        let mut h = History::new(900);
        for i in 0..1000 {
            h.push(if i % 10 == 0 { None } else { Some(i as f64) });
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
    fn nan_and_inf_are_stored_as_none() {
        let mut h = History::new(4);
        h.push(Some(f64::NAN));
        h.push(Some(f64::INFINITY));
        h.push(Some(12.5));
        assert_eq!(h.last_n(4), vec![None, None, Some(12.5)]);
    }
}
