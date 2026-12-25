// SPDX-License-Identifier: Apache-2.0
//! Quality presets controlling shadows and post-processing features.

use serde::{Deserialize, Serialize};

/// Per-tier rendering feature switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualitySettings {
    /// Enable cascaded shadow maps.
    pub shadows: bool,
    /// Number of shadow cascades (1 or 2).
    pub shadow_cascades: u32,
    /// Use a 3x3 PCF kernel when sampling shadows.
    pub shadow_pcf: bool,
    /// Enable screen-space ambient occlusion.
    pub ssao: bool,
    /// Enable bloom.
    pub bloom: bool,
    /// Enable camera motion blur.
    pub motion_blur: bool,
    /// Enable distance/height fog.
    pub fog: bool,
    /// Enable temporal anti-aliasing (reserved for the post chain).
    pub taa: bool,
}

impl QualitySettings {
    /// Low tier: no shadows, only tonemap and fog.
    pub fn low() -> Self {
        Self {
            shadows: false,
            shadow_cascades: 1,
            shadow_pcf: false,
            ssao: false,
            bloom: false,
            motion_blur: false,
            fog: true,
            taa: false,
        }
    }

    /// Medium tier (default): 2-cascade shadows with SSAO, bloom and motion blur.
    pub fn medium() -> Self {
        Self {
            shadows: true,
            shadow_cascades: 2,
            shadow_pcf: true,
            ssao: true,
            bloom: true,
            motion_blur: true,
            fog: true,
            taa: false,
        }
    }

    /// High tier: same feature set as medium with TAA and PCF enabled.
    pub fn high() -> Self {
        Self {
            shadows: true,
            shadow_cascades: 2,
            shadow_pcf: true,
            ssao: true,
            bloom: true,
            motion_blur: true,
            fog: true,
            taa: true,
        }
    }

    /// Clamp unsupported values (e.g. 0 or >2 cascades) to valid ranges.
    pub fn sanitized(mut self) -> Self {
        self.shadow_cascades = self.shadow_cascades.clamp(1, 2);
        self
    }
}

impl Default for QualitySettings {
    fn default() -> Self {
        Self::medium()
    }
}

/// Named quality tiers loaded from `configs/quality.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityConfig {
    pub default: String,
    pub low: QualitySettings,
    pub medium: QualitySettings,
    pub high: QualitySettings,
}

impl QualityConfig {
    pub fn tier(&self, name: &str) -> Option<QualitySettings> {
        match name {
            "low" => Some(self.low),
            "medium" => Some(self.medium),
            "high" => Some(self.high),
            _ => None,
        }
    }

    pub fn default_tier(&self) -> Option<QualitySettings> {
        self.tier(&self.default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_degrade_gracefully() {
        let low = QualitySettings::low();
        let medium = QualitySettings::medium();
        let high = QualitySettings::high();
        assert!(!low.shadows && !low.ssao && !low.bloom && !low.motion_blur);
        assert!(medium.shadows && medium.shadow_cascades == 2 && medium.bloom);
        assert!(high.taa);
        assert_eq!(low.sanitized().shadow_cascades, 1);
        assert_eq!(
            QualitySettings {
                shadow_cascades: 9,
                ..low
            }
            .sanitized()
            .shadow_cascades,
            2
        );
    }

    #[test]
    fn quality_config_parses_repo_file() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../configs/quality.toml");
        let text = std::fs::read_to_string(path).expect("configs/quality.toml must exist");
        let config: QualityConfig = toml::from_str(&text).unwrap();
        assert_eq!(config.default, "medium");
        assert_eq!(config.default_tier(), Some(QualitySettings::medium()));
        assert!(config.tier("low").unwrap().fog);
        assert!(config.tier("unknown").is_none());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let text = r#"
            default = "low"
            [low]
            shadows = true
            shadow_cascades = 1
            shadow_pcf = false
            ssao = false
            bloom = false
            motion_blur = false
            fog = false
            taa = false
            bogus = 1
        "#;
        assert!(toml::from_str::<QualityConfig>(text).is_err());
    }
}
