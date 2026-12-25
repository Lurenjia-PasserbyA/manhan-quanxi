// SPDX-License-Identifier: Apache-2.0
//! Test support crate: deterministic replay helpers, screenshot statistics and
//! baseline comparison utilities shared by integration tests and the MCP
//! agent interface.

use serde::{Deserialize, Serialize};

/// Aggregate statistics of one RGBA8 frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ImageStats {
    pub width: u32,
    pub height: u32,
    pub mean_luma: f32,
    pub variance: f32,
    pub min_luma: u8,
    pub max_luma: u8,
    /// Fraction of pixels with a luma difference greater than 6 from the frame mean.
    pub non_background_ratio: f32,
}

impl ImageStats {
    /// Compute statistics from tightly packed RGBA8 pixels.
    pub fn from_rgba8(rgba: &[u8], width: u32, height: u32) -> Option<Self> {
        let pixels = (width as usize) * (height as usize);
        if pixels == 0 || rgba.len() < pixels * 4 {
            return None;
        }
        let mut sum = 0.0f64;
        let mut sum_sq = 0.0f64;
        let mut min_luma = 255u8;
        let mut max_luma = 0u8;
        let mut lumas = Vec::with_capacity(pixels);
        for chunk in rgba[..pixels * 4].chunks_exact(4) {
            let luma =
                (0.2126 * chunk[0] as f32 + 0.7152 * chunk[1] as f32 + 0.0722 * chunk[2] as f32)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            lumas.push(luma);
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
            sum += luma as f64;
            sum_sq += (luma as f64) * (luma as f64);
        }
        let n = pixels as f64;
        let mean = sum / n;
        let variance = ((sum_sq / n) - mean * mean).max(0.0);
        let mean_luma = mean as f32;
        let non_background = lumas
            .iter()
            .filter(|&&l| (l as f32 - mean_luma).abs() > 6.0)
            .count() as f32
            / pixels as f32;
        Some(Self {
            width,
            height,
            mean_luma,
            variance: variance as f32,
            min_luma,
            max_luma,
            non_background_ratio: non_background,
        })
    }

    /// A frame passes the "non blank" check when it has real tonal variation.
    pub fn is_non_blank(&self, min_variance: f32) -> bool {
        self.variance >= min_variance
            && self.max_luma > self.min_luma
            && self.non_background_ratio > 0.02
    }
}

/// Difference between two RGBA8 frames of identical size.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DiffReport {
    pub mean_abs_diff: f32,
    pub max_abs_diff: u8,
    pub changed_ratio: f32,
}

impl DiffReport {
    pub fn between(a: &[u8], b: &[u8]) -> Option<Self> {
        if a.len() != b.len() || a.is_empty() || !a.len().is_multiple_of(4) {
            return None;
        }
        let pixels = a.len() / 4;
        let mut total = 0.0f64;
        let mut max_diff = 0u8;
        let mut changed = 0usize;
        for (pa, pb) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
            let dr = pa[0].abs_diff(pb[0]);
            let dg = pa[1].abs_diff(pb[1]);
            let db = pa[2].abs_diff(pb[2]);
            let diff = dr.max(dg).max(db);
            total += (dr as f64 + dg as f64 + db as f64) / 3.0;
            max_diff = max_diff.max(diff);
            if diff > 2 {
                changed += 1;
            }
        }
        Some(Self {
            mean_abs_diff: (total / pixels as f64) as f32,
            max_abs_diff: max_diff,
            changed_ratio: changed as f32 / pixels as f32,
        })
    }

    pub fn within_threshold(&self, max_mean_abs_diff: f32) -> bool {
        self.mean_abs_diff <= max_mean_abs_diff
    }
}

/// Run `produce` twice and report whether both runs agree byte-for-byte.
pub fn deterministic_replay<T: PartialEq + std::fmt::Debug>(
    mut produce: impl FnMut() -> T,
) -> Result<T, String> {
    let first = produce();
    let second = produce();
    if first != second {
        return Err(format!(
            "non-deterministic output: run1={first:?} run2={second:?}"
        ));
    }
    Ok(first)
}

/// Parse a PNG file into `(rgba, width, height)` for baseline comparisons.
pub fn read_png_rgba(path: impl AsRef<std::path::Path>) -> Result<(Vec<u8>, u32, u32), String> {
    let image = image::open(path.as_ref())
        .map_err(|e| format!("failed to open {}: {e}", path.as_ref().display()))?
        .to_rgba8();
    let (w, h) = image.dimensions();
    Ok((image.into_raw(), w, h))
}

/// Directory for generated test artifacts (screenshots, baselines).
pub fn artifact_dir() -> std::path::PathBuf {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join(".screenshots")
}

/// Repository root derived from the testkit crate location.
pub fn repo_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_frame() -> Vec<u8> {
        let mut rgba = Vec::new();
        for y in 0..8u8 {
            for x in 0..8u8 {
                rgba.extend_from_slice(&[x * 30, y * 30, 128, 255]);
            }
        }
        rgba
    }

    #[test]
    fn image_stats_detect_blank_and_diff() {
        let frame = synthetic_frame();
        let stats = ImageStats::from_rgba8(&frame, 8, 8).unwrap();
        assert!(stats.variance > 100.0);
        assert!(stats.is_non_blank(50.0));
        assert_eq!(stats.width, 8);

        let blank = vec![40u8; 8 * 8 * 4];
        let blank_stats = ImageStats::from_rgba8(&blank, 8, 8).unwrap();
        assert!(!blank_stats.is_non_blank(10.0));
        assert_eq!(blank_stats.variance, 0.0);

        let same = DiffReport::between(&frame, &frame).unwrap();
        assert_eq!(same.mean_abs_diff, 0.0);
        assert_eq!(same.max_abs_diff, 0);
        assert!(same.within_threshold(0.0));

        let mut other = frame.clone();
        for (i, b) in other.iter_mut().enumerate() {
            if i % 4 != 3 {
                *b = b.saturating_add(20);
            }
        }
        let diff = DiffReport::between(&frame, &other).unwrap();
        assert!(diff.mean_abs_diff > 5.0);
        assert_eq!(diff.changed_ratio, 1.0);
        assert!(DiffReport::between(&frame, &frame[..16]).is_none());
        assert!(ImageStats::from_rgba8(&[], 0, 0).is_none());
    }

    #[test]
    fn deterministic_replay_detects_mismatch() {
        let mut counter = 0;
        let value = deterministic_replay(|| {
            counter += 1;
            "stable"
        })
        .unwrap();
        assert_eq!(value, "stable");
        let mut state = 0;
        assert!(deterministic_replay(|| {
            state += 1;
            state
        })
        .is_err());
    }
}
