//! Verlaufsspeicher der UI: Ringpuffer mit fester Länge je Messreihe.

use std::collections::{HashMap, VecDeque};

/// Anzahl der Sekunden, die ein Verlauf zeigt.
pub const HISTORY_LEN: usize = 60;

/// Ringpuffer fester Kapazität. `None` steht für einen nicht verfügbaren Wert.
#[derive(Debug, Clone)]
pub struct Ring {
    buf: VecDeque<Option<f64>>,
    cap: usize,
}

#[allow(dead_code)]
impl Ring {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(cap.max(1)),
            cap: cap.max(1),
        }
    }

    /// Hängt einen Wert an; der älteste fällt heraus, wenn der Puffer voll ist.
    pub fn push(&mut self, value: Option<f64>) {
        if self.buf.len() == self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back(value);
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    /// Werte vom ältesten zum neuesten.
    pub fn iter(&self) -> impl Iterator<Item = Option<f64>> + '_ {
        self.buf.iter().copied()
    }

    pub fn last(&self) -> Option<f64> {
        self.buf.back().copied().flatten()
    }

    /// Größter vorhandener Wert.
    pub fn max(&self) -> Option<f64> {
        self.buf
            .iter()
            .flatten()
            .copied()
            .fold(None, |acc: Option<f64>, v| {
                Some(acc.map_or(v, |a| a.max(v)))
            })
    }
}

/// Verläufe, adressiert über Geräte-ID und Reihenname.
#[derive(Debug, Default)]
pub struct HistoryStore {
    series: HashMap<(String, String), Ring>,
}

impl HistoryStore {
    pub fn push(&mut self, id: &str, key: &str, value: Option<f64>) {
        self.series
            .entry((id.to_owned(), key.to_owned()))
            .or_insert_with(|| Ring::new(HISTORY_LEN))
            .push(value);
    }

    pub fn get(&self, id: &str, key: &str) -> Option<&Ring> {
        self.series.get(&(id.to_owned(), key.to_owned()))
    }

    /// Werte einer Reihe, leer wenn unbekannt.
    pub fn values(&self, id: &str, key: &str) -> Vec<Option<f64>> {
        self.get(id, key)
            .map(|r| r.iter().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_capacity_and_order() {
        let mut r = Ring::new(3);
        assert!(r.is_empty());
        for v in [1.0, 2.0, 3.0, 4.0] {
            r.push(Some(v));
        }
        assert_eq!(r.len(), 3);
        assert_eq!(r.capacity(), 3);
        let vals: Vec<_> = r.iter().collect();
        assert_eq!(vals, vec![Some(2.0), Some(3.0), Some(4.0)]);
        assert_eq!(r.last(), Some(4.0));
    }

    #[test]
    fn ring_tracks_none_and_max() {
        let mut r = Ring::new(4);
        r.push(None);
        assert_eq!(r.last(), None);
        assert_eq!(r.max(), None);
        r.push(Some(3.0));
        r.push(Some(7.5));
        r.push(None);
        assert_eq!(r.max(), Some(7.5));
        assert_eq!(r.last(), None);
    }

    #[test]
    fn store_separates_devices_and_series() {
        let mut s = HistoryStore::default();
        s.push("disk:sda", "read", Some(1.0));
        s.push("disk:sdb", "read", Some(2.0));
        s.push("disk:sda", "write", None);
        assert_eq!(s.values("disk:sda", "read"), vec![Some(1.0)]);
        assert_eq!(s.values("disk:sdb", "read"), vec![Some(2.0)]);
        assert_eq!(s.values("disk:sda", "write"), vec![None]);
        assert!(s.values("disk:sdc", "read").is_empty());
    }
}
