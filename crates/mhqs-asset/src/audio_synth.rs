// SPDX-License-Identifier: Apache-2.0
//! Deterministic procedural sound-effect synthesis ("Chirrp-style" offline
//! baking). Presets generate 48 kHz mono PCM that is written as 16-bit WAV.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

use mhqs_core::Rng;
use serde::{Deserialize, Serialize};

use crate::AssetError;

pub const SAMPLE_RATE: u32 = 48_000;
pub const SFX_SCHEMA: &str = "mhqs.sfx.v1";

/// Description of one baked sound effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundPreset {
    pub name: &'static str,
    /// Salt mixed into the base seed so each sound has an independent stream.
    pub salt: u64,
    pub duration_s: f32,
    /// Peak normalization target.
    pub peak: f32,
    pub description: &'static str,
}

/// The five M1 kitchen sounds.
pub const SFX_PRESETS: [SoundPreset; 5] = [
    SoundPreset {
        name: "chop",
        salt: 0x0C40_0001,
        duration_s: 0.22,
        peak: 0.85,
        description: "切菜：刀落案板",
    },
    SoundPreset {
        name: "sizzle",
        salt: 0x0C40_0002,
        duration_s: 0.90,
        peak: 0.80,
        description: "下锅：热油爆香",
    },
    SoundPreset {
        name: "serve",
        salt: 0x0C40_0003,
        duration_s: 0.60,
        peak: 0.78,
        description: "上菜：盘盏落桌",
    },
    SoundPreset {
        name: "clink",
        salt: 0x0C40_0004,
        duration_s: 0.50,
        peak: 0.80,
        description: "碰杯：杯盏轻碰",
    },
    SoundPreset {
        name: "ambience",
        salt: 0x0C40_0005,
        duration_s: 3.00,
        peak: 0.55,
        description: "环境底噪：厨房与餐厅远景",
    },
];

pub fn sfx_preset(name: &str) -> Option<&'static SoundPreset> {
    SFX_PRESETS.iter().find(|preset| preset.name == name)
}

fn noise(rng: &mut Rng) -> f32 {
    rng.next_f32() * 2.0 - 1.0
}

fn normalize(samples: &mut [f32], peak: f32) {
    let max_abs = samples
        .iter()
        .fold(0.0f32, |acc, s| acc.max(s.abs()))
        .max(1e-6);
    let gain = peak / max_abs;
    for s in samples.iter_mut() {
        *s *= gain;
    }
}

fn synth_chop(seed: u64, duration_s: f32) -> Vec<f32> {
    let mut rng = Rng::seed(seed);
    let total = (duration_s * SAMPLE_RATE as f32) as usize;
    let mut out = Vec::with_capacity(total);
    let mut lp = 0.0f32;
    for i in 0..total {
        let t = i as f32 / SAMPLE_RATE as f32;
        let n = noise(&mut rng);
        lp += (n - lp) * 0.25;
        let strike = |t0: f32, amp: f32| -> f32 {
            if t < t0 {
                0.0
            } else {
                let dt = t - t0;
                let env = (-dt * 60.0).exp();
                (n * 0.55 + lp * 0.9) * env * amp
                    + (dt * 132.0 * TAU).sin() * (-dt * 38.0).exp() * amp * 0.8
                    + (dt * 1900.0 * TAU).sin() * (-dt * 260.0).exp() * amp * 0.30
            }
        };
        let sample = strike(0.0, 0.85) + strike(0.055, 0.5);
        out.push(sample);
    }
    normalize(&mut out, 0.85);
    out
}

fn synth_sizzle(seed: u64, duration_s: f32) -> Vec<f32> {
    let mut rng = Rng::seed(seed);
    let total = (duration_s * SAMPLE_RATE as f32) as usize;
    let mut out = Vec::with_capacity(total);
    let mut lp = 0.0f32;
    let mut crackle_env = 0.0f32;
    for i in 0..total {
        let t = i as f32 / SAMPLE_RATE as f32;
        let n = noise(&mut rng);
        lp += (n - lp) * 0.12;
        let hp = n - lp;
        // Random crackle pulses (oil pops).
        if rng.chance(0.0025) {
            crackle_env = 1.0;
        }
        crackle_env *= 0.995;
        let env = (1.0 - (-t * 55.0).exp()) * (-t * 2.8).exp();
        let whoosh = (t * (260.0 - 140.0 * t) * TAU).sin() * (-t * 7.0).exp() * 0.22;
        let sample = hp * env * (0.38 + 0.55 * crackle_env) + whoosh * env;
        out.push(sample);
    }
    normalize(&mut out, 0.80);
    out
}

fn synth_serve(seed: u64, duration_s: f32) -> Vec<f32> {
    let mut rng = Rng::seed(seed);
    let total = (duration_s * SAMPLE_RATE as f32) as usize;
    let mut out = Vec::with_capacity(total);
    let mut lp = 0.0f32;
    for i in 0..total {
        let t = i as f32 / SAMPLE_RATE as f32;
        let n = noise(&mut rng);
        lp += (n - lp) * 0.08;
        let swell = (t * 12.0).min(1.0) * (-t * 6.0).exp();
        let mut sample = lp * swell * 0.5;
        for (freq, decay, amp) in [
            (660.0, 9.0, 0.42),
            (990.0, 11.0, 0.30),
            (1485.0, 15.0, 0.18),
        ] {
            let glide = 1.0 - 0.04 * t;
            sample += (t * freq * glide * TAU).sin() * (-t * decay).exp() * amp;
        }
        // Soft plate contact at t = 0.22 s.
        if t >= 0.22 {
            let dt = t - 0.22;
            sample += (dt * 2500.0 * TAU).sin() * (-dt * 55.0).exp() * 0.25;
        }
        out.push(sample);
    }
    normalize(&mut out, 0.78);
    out
}

fn synth_clink(seed: u64, duration_s: f32) -> Vec<f32> {
    let mut rng = Rng::seed(seed);
    let total = (duration_s * SAMPLE_RATE as f32) as usize;
    let mut out = Vec::with_capacity(total);
    let partials = [
        (2350.0, 13.0, 0.70),
        (3130.0, 17.0, 0.50),
        (4390.0, 23.0, 0.32),
        (5870.0, 30.0, 0.18),
    ];
    for i in 0..total {
        let t = i as f32 / SAMPLE_RATE as f32;
        let attack = (t * 900.0).min(1.0);
        let mut sample = noise(&mut rng) * (-t * 900.0).exp() * 0.25;
        for (freq, decay, amp) in partials {
            let beat = 1.0 + 0.12 * (t * 6.0 * TAU).sin();
            sample += ((t * freq * TAU).sin() + (t * (freq * 1.003) * TAU).sin() * 0.5)
                * (-t * decay).exp()
                * amp
                * 0.6
                * beat;
        }
        out.push(sample * attack);
    }
    normalize(&mut out, 0.80);
    out
}

fn synth_ambience(seed: u64, duration_s: f32) -> Vec<f32> {
    let mut rng = Rng::seed(seed);
    let total = (duration_s * SAMPLE_RATE as f32) as usize;
    let mut out = Vec::with_capacity(total);
    let mut lp_rumble = 0.0f32;
    let mut lp_chatter = 0.0f32;
    for i in 0..total {
        let t = i as f32 / SAMPLE_RATE as f32;
        let n = noise(&mut rng);
        // Brown-ish room rumble.
        lp_rumble += (n - lp_rumble) * 0.015;
        // Muffled chatter band.
        lp_chatter += (noise(&mut rng) - lp_chatter) * 0.30;
        let chatter = lp_chatter - lp_rumble;
        let slow = 0.55 + 0.25 * (t * 0.7 * TAU).sin() + 0.20 * (t * 1.9 * TAU + 1.0).sin();
        let mut sample = lp_rumble * 2.2
            + chatter * 0.28 * slow
            + (t * 55.0 * TAU).sin() * 0.10
            + (t * 63.0 * TAU).sin() * 0.08;
        // Distant clink around t = 1.35 s.
        if t >= 1.35 {
            let dt = t - 1.35;
            sample += (dt * 2600.0 * TAU).sin() * (-dt * 9.0).exp() * 0.10;
        }
        // Fade in/out to avoid clicks.
        let fade = (t * 8.0).min(1.0) * ((duration_s - t) * 6.0).clamp(0.0, 1.0);
        out.push(sample * fade);
    }
    normalize(&mut out, 0.55);
    out
}

/// Synthesize one sound effect by preset name. The same `(name, seed)` always
/// produces identical samples.
pub fn synth_sfx(name: &str, seed: u64) -> Result<Vec<f32>, AssetError> {
    let preset = sfx_preset(name)
        .ok_or_else(|| AssetError::Audio(format!("unknown sound preset `{name}`")))?;
    let samples = match name {
        "chop" => synth_chop(seed, preset.duration_s),
        "sizzle" => synth_sizzle(seed, preset.duration_s),
        "serve" => synth_serve(seed, preset.duration_s),
        "clink" => synth_clink(seed, preset.duration_s),
        "ambience" => synth_ambience(seed, preset.duration_s),
        other => return Err(AssetError::Audio(format!("no synthesizer for `{other}`"))),
    };
    Ok(samples)
}

/// Encode mono f32 samples as a 16-bit PCM WAV file.
pub fn encode_wav_mono16(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let value = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Parse the header of a 16-bit mono WAV file, returning `(sample_rate, frames)`.
pub fn parse_wav_mono16_header(bytes: &[u8]) -> Result<(u32, usize), AssetError> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(AssetError::Audio("not a RIFF/WAVE file".into()));
    }
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let sample_rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
    let data_len = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    if channels != 1 || bits != 16 {
        return Err(AssetError::Audio(format!(
            "expected mono 16-bit PCM, got {channels} channels / {bits} bits"
        )));
    }
    if bytes.len() < 44 + data_len {
        return Err(AssetError::Audio(format!(
            "truncated WAV: declared {data_len} data bytes, file has {}",
            bytes.len() - 44
        )));
    }
    Ok((sample_rate, data_len / 2))
}

/// One baked sound with its reproducible seed and WAV bytes.
#[derive(Debug, Clone)]
pub struct BakedSfx {
    pub name: &'static str,
    pub seed: u64,
    pub duration_s: f32,
    pub description: &'static str,
    pub wav: Vec<u8>,
}

/// Bake all five sound effects from a base seed. Per-sound seeds are derived
/// as `base_seed ^ preset.salt` and recorded in the seed manifest.
pub fn bake_all_sfx(base_seed: u64) -> Result<Vec<BakedSfx>, AssetError> {
    let mut out = Vec::with_capacity(SFX_PRESETS.len());
    for preset in SFX_PRESETS {
        let seed = base_seed ^ preset.salt;
        let samples = synth_sfx(preset.name, seed)?;
        out.push(BakedSfx {
            name: preset.name,
            seed,
            duration_s: preset.duration_s,
            description: preset.description,
            wav: encode_wav_mono16(&samples, SAMPLE_RATE),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SfxSeedEntry {
    name: String,
    file: String,
    seed: u64,
    duration_s: f32,
    sample_rate: u32,
    description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SfxSeedManifest {
    schema: String,
    base_seed: u64,
    sample_rate: u32,
    sounds: Vec<SfxSeedEntry>,
}

/// Deterministic JSON seed manifest for a bake run.
pub fn sfx_seed_manifest(base_seed: u64) -> Result<String, AssetError> {
    let baked = bake_all_sfx(base_seed)?;
    let manifest = SfxSeedManifest {
        schema: SFX_SCHEMA.to_string(),
        base_seed,
        sample_rate: SAMPLE_RATE,
        sounds: baked
            .into_iter()
            .map(|sound| SfxSeedEntry {
                name: sound.name.to_string(),
                file: format!("{}.wav", sound.name),
                seed: sound.seed,
                duration_s: sound.duration_s,
                sample_rate: SAMPLE_RATE,
                description: sound.description.to_string(),
            })
            .collect(),
    };
    Ok(serde_json::to_string_pretty(&manifest)?)
}

/// Write all WAV files and `sfx_seeds.json` into `out_dir`.
pub fn write_sfx_files(
    out_dir: &Path,
    base_seed: u64,
) -> Result<Vec<(String, PathBuf)>, AssetError> {
    std::fs::create_dir_all(out_dir).map_err(|source| AssetError::Io {
        path: out_dir.display().to_string(),
        source,
    })?;
    let baked = bake_all_sfx(base_seed)?;
    let mut written = Vec::with_capacity(baked.len());
    for sound in &baked {
        let path = out_dir.join(format!("{}.wav", sound.name));
        std::fs::write(&path, &sound.wav).map_err(|source| AssetError::Io {
            path: path.display().to_string(),
            source,
        })?;
        written.push((sound.name.to_string(), path));
    }
    let manifest_path = out_dir.join("sfx_seeds.json");
    std::fs::write(&manifest_path, sfx_seed_manifest(base_seed)?).map_err(|source| {
        AssetError::Io {
            path: manifest_path.display().to_string(),
            source,
        }
    })?;
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sha256_hex;

    #[test]
    fn chirrp_seed_reproducible() {
        for preset in SFX_PRESETS {
            let a = synth_sfx(preset.name, 1234).unwrap();
            let b = synth_sfx(preset.name, 1234).unwrap();
            let wa = encode_wav_mono16(&a, SAMPLE_RATE);
            let wb = encode_wav_mono16(&b, SAMPLE_RATE);
            assert_eq!(sha256_hex(&wa), sha256_hex(&wb), "{}", preset.name);
            let c = synth_sfx(preset.name, 1235).unwrap();
            assert_ne!(a, c, "{} must vary with seed", preset.name);
            let (rate, frames) = parse_wav_mono16_header(&wa).unwrap();
            assert_eq!(rate, 48_000);
            assert_eq!(frames, a.len());
            let rms = (a.iter().map(|s| s * s).sum::<f32>() / a.len() as f32).sqrt();
            assert!(rms > 0.01, "{} is silent (rms {rms})", preset.name);
            assert!(a.iter().all(|s| s.abs() <= 1.0));
        }
    }

    #[test]
    fn bake_manifest_lists_all_sounds_with_hashes_stable() {
        let m1 = sfx_seed_manifest(42).unwrap();
        let m2 = sfx_seed_manifest(42).unwrap();
        assert_eq!(m1, m2);
        let value: serde_json::Value = serde_json::from_str(&m1).unwrap();
        assert_eq!(value["schema"], SFX_SCHEMA);
        assert_eq!(value["sounds"].as_array().unwrap().len(), 5);
        for entry in value["sounds"].as_array().unwrap() {
            let name = entry["name"].as_str().unwrap();
            let seed = entry["seed"].as_u64().unwrap();
            let baked = synth_sfx(name, seed).unwrap();
            let wav = encode_wav_mono16(&baked, SAMPLE_RATE);
            let m = sfx_seed_manifest(42).unwrap();
            let again: serde_json::Value = serde_json::from_str(&m).unwrap();
            let again_entry = again["sounds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"] == name)
                .unwrap();
            assert_eq!(again_entry["seed"].as_u64().unwrap(), seed);
            assert_eq!(
                encode_wav_mono16(&synth_sfx(name, seed).unwrap(), SAMPLE_RATE),
                wav
            );
        }
    }

    #[test]
    fn unknown_preset_and_bad_wav_are_rejected() {
        assert!(synth_sfx("gong", 1).is_err());
        assert!(parse_wav_mono16_header(b"junk").is_err());
    }
}
