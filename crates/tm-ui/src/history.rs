//! 60-second ring buffer for time-series metrics.

use std::collections::{HashMap, VecDeque};

pub const HISTORY_LEN: usize = 60;

#[derive(Clone, Debug)]
pub struct History {
    buf: VecDeque<Option<f64>>,
    cap: usize,
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(cap),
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

    pub fn values(&self) -> Vec<Option<f64>> {
        self.buf.iter().copied().collect()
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
            .or_insert_with(|| History::new(HISTORY_LEN))
            .push(value);
    }

    pub fn values(&self, device: &str, metric: &str) -> Vec<Option<f64>> {
        self.series
            .get(&(device.to_owned(), metric.to_owned()))
            .map(History::values)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_caps_at_60_and_preserves_none() {
        let mut h = History::new(HISTORY_LEN);
        for i in 0..80 {
            h.push(if i % 10 == 0 { None } else { Some(i as f64) });
        }
        let v = h.values();
        assert_eq!(v.len(), HISTORY_LEN);
        assert_eq!(v[0], None); // i = 20
        assert_eq!(v[1], Some(21.0));
        assert_eq!(v[HISTORY_LEN - 1], Some(79.0));
    }

    #[test]
    fn nan_and_inf_are_stored_as_none() {
        let mut h = History::new(4);
        h.push(Some(f64::NAN));
        h.push(Some(f64::INFINITY));
        h.push(Some(12.5));
        assert_eq!(h.values(), vec![None, None, Some(12.5)]);
    }
}
