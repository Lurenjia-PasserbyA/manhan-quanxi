// SPDX-License-Identifier: Apache-2.0
//! Quality tier recommendations (M4): 100-player rooms default to low/medium,
//! wasm/WebGL disables motion blur and MSAA, and large rooms downgrade the
//! snapshot rate. Purely advisory: clients may always choose a lower tier.

use mhqs_protocol::{QualityAdvice, QUALITY_LEVELS};

pub const LARGE_ROOM_THRESHOLD: usize = 50;

fn level_rank(level: &str) -> u8 {
    match level {
        "high" => 2,
        "medium" => 1,
        _ => 0,
    }
}

fn level_name(rank: u8) -> &'static str {
    match rank {
        2 => "high",
        1 => "medium",
        _ => "low",
    }
}

/// Recommend a quality tier for a player in a room of `players` participants.
///
/// * rooms with more than 50 players always recommend `low`;
/// * rooms with more than `delta_threshold` players cap at `medium`;
/// * wasm/WebGL never exceeds `medium` (motion blur + MSAA off);
/// * single-player / small rooms on native respect the reported tier.
pub fn quality_advice(
    reported_level: &str,
    platform: &str,
    players: usize,
    delta_threshold: usize,
    snapshot_hz: u32,
    large_room_snapshot_hz: u32,
) -> QualityAdvice {
    let reported = if QUALITY_LEVELS.contains(&reported_level) {
        reported_level
    } else {
        "medium"
    };
    let platform = platform.trim().to_ascii_lowercase();
    let is_wasm = platform == "wasm" || platform == "webgl" || platform == "web";
    let large = players > delta_threshold;

    let mut rank = level_rank(reported);
    let mut notes = Vec::new();
    if players > LARGE_ROOM_THRESHOLD {
        if rank > 0 {
            notes.push(format!(
                "{players} players in room: low quality tier recommended"
            ));
        }
        rank = 0;
    } else if large {
        if rank > 1 {
            notes.push("large room: quality capped at medium".to_string());
        }
        rank = rank.min(1);
    }
    if is_wasm {
        if rank > 1 {
            notes.push("wasm/WebGL: quality capped at medium".to_string());
        }
        rank = rank.min(1);
    }
    let level = level_name(rank);
    let disable_motion_blur = level == "low" || is_wasm;
    let disable_msaa = level == "low" || is_wasm;
    if is_wasm {
        notes.push("wasm/WebGL: motion blur and MSAA disabled".to_string());
    }
    if large {
        notes.push(format!(
            "large room: snapshot rate reduced to {large_room_snapshot_hz} Hz, AOI entity cap 150"
        ));
    }
    let shadow_resolution = match level {
        "high" => 2048,
        "medium" => 2048,
        _ => 1024,
    };
    QualityAdvice {
        level: level.to_string(),
        snapshot_hz: if large {
            large_room_snapshot_hz
        } else {
            snapshot_hz
        },
        max_visible_players: 150,
        disable_motion_blur,
        disable_msaa,
        shadow_resolution,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_rooms_default_to_low_or_medium_and_wasm_limits_effects() {
        let solo = quality_advice("high", "native", 1, 12, 20, 15);
        assert_eq!(solo.level, "high");
        assert_eq!(solo.snapshot_hz, 20);
        assert!(!solo.disable_motion_blur);
        assert_eq!(solo.max_visible_players, 150);

        let medium_room = quality_advice("high", "native", 30, 12, 20, 15);
        assert_eq!(medium_room.level, "medium");
        assert_eq!(medium_room.snapshot_hz, 15);
        assert_eq!(medium_room.shadow_resolution, 2048);

        let big_room = quality_advice("high", "native", 100, 12, 20, 15);
        assert_eq!(big_room.level, "low");
        assert_eq!(big_room.snapshot_hz, 15);
        assert!(big_room.disable_motion_blur);
        assert!(big_room.disable_msaa);
        assert_eq!(big_room.shadow_resolution, 1024);
        assert!(big_room.notes.iter().any(|note| note.contains("15 Hz")));

        let wasm = quality_advice("high", "wasm", 4, 12, 20, 15);
        assert_eq!(wasm.level, "medium");
        assert!(wasm.disable_motion_blur);
        assert!(wasm.disable_msaa);
        assert_eq!(wasm.snapshot_hz, 20);

        let unknown = quality_advice("ultra", "native", 4, 12, 20, 15);
        assert_eq!(unknown.level, "medium");
        for advice in [solo, medium_room, big_room, wasm, unknown] {
            let text = serde_json::to_string(&advice).unwrap().to_lowercase();
            for banned in ["score", "rating", "rank", "bonus"] {
                assert!(!text.contains(banned));
            }
        }
    }
}
