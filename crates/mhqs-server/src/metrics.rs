// SPDX-License-Identifier: Apache-2.0
//! Server-side performance metrics for the 100-player budget: tick processing
//! time and per-snapshot byte sizes (p50/p95/max), plus visible entity counts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;

const MAX_SAMPLES: usize = 4096;
/// Budget hard caps from `docs/ARCHITECTURE.md` §5.
pub const TICK_P95_BUDGET_MS: f64 = 12.0;
pub const SNAPSHOT_P95_BUDGET_BYTES: u64 = 3072;
pub const SNAPSHOT_HARD_MAX_BYTES: u64 = 8192;
pub const AOI_ENTITY_CAP: u64 = 150;

#[derive(Debug, Default)]
pub struct ServerMetrics {
    tick_us: Mutex<Vec<u32>>,
    snapshot_bytes: Mutex<Vec<u32>>,
    ticks: AtomicU64,
    snapshots: AtomicU64,
    large_mode_snapshots: AtomicU64,
    dropped_snapshots: AtomicU64,
    max_visible_entities: AtomicU64,
    max_tick_us: AtomicU64,
    max_snapshot_bytes: AtomicU64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MetricsSummary {
    pub ticks: u64,
    pub tick_p95_ms: f64,
    pub tick_max_ms: f64,
    pub snapshots: u64,
    pub large_mode_snapshots: u64,
    pub snapshot_p95_bytes: u64,
    pub snapshot_max_bytes: u64,
    pub max_visible_entities: u64,
    pub dropped_snapshots: u64,
}

fn push_sample(samples: &Mutex<Vec<u32>>, value: u32) {
    let mut guard = samples.lock().expect("metrics lock");
    guard.push(value);
    if guard.len() > MAX_SAMPLES {
        let overflow = guard.len() - MAX_SAMPLES;
        guard.drain(0..overflow);
    }
}

fn percentile(sorted: &[u32], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let index = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[index.min(sorted.len() - 1)] as u64
}

impl ServerMetrics {
    pub fn record_tick(&self, elapsed: Duration) {
        self.ticks.fetch_add(1, Ordering::Relaxed);
        let micros = elapsed.as_micros().min(u32::MAX as u128) as u32;
        self.max_tick_us
            .fetch_max(u64::from(micros), Ordering::Relaxed);
        push_sample(&self.tick_us, micros);
    }

    pub fn record_snapshot(&self, bytes: usize, large_mode: bool, visible_entities: usize) {
        self.snapshots.fetch_add(1, Ordering::Relaxed);
        if large_mode {
            self.large_mode_snapshots.fetch_add(1, Ordering::Relaxed);
        }
        self.max_visible_entities
            .fetch_max(visible_entities as u64, Ordering::Relaxed);
        self.max_snapshot_bytes
            .fetch_max(bytes as u64, Ordering::Relaxed);
        let bytes = bytes.min(u32::MAX as usize) as u32;
        push_sample(&self.snapshot_bytes, bytes);
    }

    pub fn record_dropped_snapshot(&self) {
        self.dropped_snapshots.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> MetricsSummary {
        let mut tick_samples = self.tick_us.lock().expect("metrics lock").clone();
        tick_samples.sort_unstable();
        let mut snapshot_samples = self.snapshot_bytes.lock().expect("metrics lock").clone();
        snapshot_samples.sort_unstable();
        MetricsSummary {
            ticks: self.ticks.load(Ordering::Relaxed),
            tick_p95_ms: percentile(&tick_samples, 0.95) as f64 / 1000.0,
            tick_max_ms: self.max_tick_us.load(Ordering::Relaxed) as f64 / 1000.0,
            snapshots: self.snapshots.load(Ordering::Relaxed),
            large_mode_snapshots: self.large_mode_snapshots.load(Ordering::Relaxed),
            snapshot_p95_bytes: percentile(&snapshot_samples, 0.95),
            snapshot_max_bytes: self.max_snapshot_bytes.load(Ordering::Relaxed),
            max_visible_entities: self.max_visible_entities.load(Ordering::Relaxed),
            dropped_snapshots: self.dropped_snapshots.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_and_summary_track_budget_fields() {
        let metrics = ServerMetrics::default();
        for i in 1..=100u32 {
            metrics.record_tick(Duration::from_micros(u64::from(i) * 100));
            metrics.record_snapshot(i as usize * 10, i > 50, i as usize);
        }
        metrics.record_dropped_snapshot();
        let summary = metrics.snapshot();
        assert_eq!(summary.ticks, 100);
        assert_eq!(summary.snapshots, 100);
        assert_eq!(summary.large_mode_snapshots, 50);
        assert!((summary.tick_p95_ms - 9.5).abs() < 0.6);
        assert_eq!(summary.snapshot_p95_bytes, 950);
        assert_eq!(summary.snapshot_max_bytes, 1000);
        assert_eq!(summary.max_visible_entities, 100);
        assert_eq!(summary.dropped_snapshots, 1);
        assert_eq!(ServerMetrics::default().snapshot().snapshot_p95_bytes, 0);
    }
}
