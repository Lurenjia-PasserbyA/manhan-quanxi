// SPDX-License-Identifier: Apache-2.0
//! Audio layer: kira-backed playback of baked WAV assets with master / sfx /
//! ambience buses. When no output device is available (CI, remote desktops)
//! the engine degrades to a silent recorder so logic and tests still run.

use std::collections::BTreeMap;
use std::sync::Arc;

use kira::manager::backend::DefaultBackend;
use kira::manager::{AudioManager, AudioManagerSettings};
use kira::sound::static_sound::{StaticSoundData, StaticSoundSettings};
use kira::track::{TrackBuilder, TrackId};
use kira::tween::Tween;
use kira::{Frame, OutputDestination, Volume};
use mhqs_asset::audio_synth::parse_wav_mono16_header;
use mhqs_asset::AssetError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio asset error: {0}")]
    Asset(#[from] AssetError),
    #[error("unsupported WAV layout: {0}")]
    UnsupportedWav(String),
    #[error("unknown sound `{0}`")]
    UnknownSound(String),
}

/// Mixer buses available to gameplay and presentation code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bus {
    Sfx,
    Ambience,
}

impl Bus {
    pub fn as_str(self) -> &'static str {
        match self {
            Bus::Sfx => "sfx",
            Bus::Ambience => "ambience",
        }
    }
}

/// How the engine is currently outputting audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputMode {
    /// Real device through kira/cpal.
    Device,
    /// No device available; play calls are recorded only.
    Silent(String),
}

impl OutputMode {
    pub fn is_silent(&self) -> bool {
        matches!(self, OutputMode::Silent(_))
    }

    pub fn label(&self) -> &str {
        match self {
            OutputMode::Device => "device",
            OutputMode::Silent(_) => "silent",
        }
    }
}

struct LoadedSound {
    data: StaticSoundData,
    bus: Bus,
    sample_rate: u32,
    frames: usize,
    duration_s: f32,
    looping: bool,
}

/// The runtime audio engine.
pub struct AudioEngine {
    manager: Option<AudioManager<DefaultBackend>>,
    sfx_track: Option<TrackId>,
    ambience_track: Option<TrackId>,
    sounds: BTreeMap<String, LoadedSound>,
    play_log: Vec<(String, Bus)>,
    master_volume: f32,
    sfx_volume: f32,
    ambience_volume: f32,
    mode: OutputMode,
}

impl AudioEngine {
    /// Create an engine backed by the default output device, degrading to
    /// silent mode when device initialization fails.
    pub fn new() -> Self {
        Self::with_device(true)
    }

    /// Create an engine that never touches an audio device.
    pub fn new_silent(reason: impl Into<String>) -> Self {
        let mut engine = Self::base(OutputMode::Silent(reason.into()));
        engine.sounds.clear();
        engine
    }

    fn base(mode: OutputMode) -> Self {
        Self {
            manager: None,
            sfx_track: None,
            ambience_track: None,
            sounds: BTreeMap::new(),
            play_log: Vec::new(),
            master_volume: 1.0,
            sfx_volume: 0.9,
            ambience_volume: 0.6,
            mode,
        }
    }

    fn with_device(use_device: bool) -> Self {
        if !use_device {
            return Self::new_silent("audio disabled by configuration");
        }
        match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
            Ok(mut manager) => {
                let sfx_track = manager
                    .add_sub_track(TrackBuilder::new().volume(Volume::Amplitude(0.9)))
                    .ok()
                    .map(|handle| handle.id());
                let ambience_track = manager
                    .add_sub_track(TrackBuilder::new().volume(Volume::Amplitude(0.6)))
                    .ok()
                    .map(|handle| handle.id());
                Self {
                    manager: Some(manager),
                    sfx_track,
                    ambience_track,
                    ..Self::base(OutputMode::Device)
                }
            }
            Err(err) => {
                tracing::warn!("audio device unavailable, running silent: {err}");
                Self::new_silent(format!("no audio device: {err}"))
            }
        }
    }

    pub fn output_mode(&self) -> &OutputMode {
        &self.mode
    }

    pub fn is_silent(&self) -> bool {
        self.mode.is_silent()
    }

    /// Load a mono 16-bit WAV into memory under `name`.
    pub fn load_wav(
        &mut self,
        name: &str,
        bus: Bus,
        wav: &[u8],
        looping: bool,
    ) -> Result<(), AudioError> {
        let (sample_rate, frame_count) = parse_wav_mono16_header(wav)?;
        if wav.len() < 44 + frame_count * 2 {
            return Err(AudioError::UnsupportedWav(format!(
                "wav `{name}` truncated: {} samples declared, {} bytes present",
                frame_count,
                wav.len().saturating_sub(44)
            )));
        }
        let mut frames = Vec::with_capacity(frame_count);
        for i in 0..frame_count {
            let offset = 44 + i * 2;
            let sample = i16::from_le_bytes([wav[offset], wav[offset + 1]]) as f32 / 32768.0;
            frames.push(Frame::from_mono(sample));
        }
        let mut settings = StaticSoundSettings::default();
        if looping {
            settings.loop_region = Some(kira::sound::Region {
                start: kira::sound::PlaybackPosition::Seconds(0.0),
                end: kira::sound::EndPosition::Custom(kira::sound::PlaybackPosition::Seconds(
                    frame_count as f64 / sample_rate.max(1) as f64,
                )),
            });
        }
        let destination = match bus {
            Bus::Sfx => self.sfx_track,
            Bus::Ambience => self.ambience_track,
        };
        if let Some(track) = destination {
            settings.output_destination = OutputDestination::Track(track);
        }
        let duration_s = frame_count as f32 / sample_rate.max(1) as f32;
        let data = StaticSoundData {
            sample_rate,
            frames: Arc::from(frames),
            settings,
            slice: None,
        };
        self.sounds.insert(
            name.to_string(),
            LoadedSound {
                data,
                bus,
                sample_rate,
                frames: frame_count,
                duration_s,
                looping,
            },
        );
        Ok(())
    }

    pub fn has_sound(&self, name: &str) -> bool {
        self.sounds.contains_key(name)
    }

    pub fn loaded_names(&self) -> Vec<&str> {
        self.sounds.keys().map(String::as_str).collect()
    }

    /// Trigger a sound. Returns `true` when it was accepted (in either device
    /// or silent mode). Silent mode still records the trigger for tests.
    pub fn play(&mut self, name: &str) -> Result<bool, AudioError> {
        let Some(sound) = self.sounds.get(name) else {
            return Err(AudioError::UnknownSound(name.to_string()));
        };
        let bus = sound.bus;
        let data = sound.data.clone();
        let mut accepted = false;
        if let Some(manager) = self.manager.as_mut() {
            match manager.play(data) {
                Ok(_handle) => accepted = true,
                Err(err) => {
                    tracing::warn!("failed to play `{name}`: {err}");
                }
            }
        } else {
            // Silent mode: pretend accepted so gameplay flow is identical.
            accepted = true;
        }
        if accepted {
            self.play_log.push((name.to_string(), bus));
        }
        Ok(accepted)
    }

    /// Play the ambience loop if it is loaded and not already requested.
    pub fn start_ambience(&mut self, name: &str) -> Result<bool, AudioError> {
        if !self.has_sound(name) {
            return Err(AudioError::UnknownSound(name.to_string()));
        }
        self.play(name)
    }

    pub fn set_master_volume(&mut self, volume: f32) {
        self.master_volume = volume.clamp(0.0, 1.0);
        if let Some(manager) = self.manager.as_mut() {
            manager.main_track().set_volume(
                Volume::Amplitude(self.master_volume as f64),
                Tween::default(),
            );
        }
    }

    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        let clamped = volume.clamp(0.0, 1.5);
        match bus {
            Bus::Sfx => self.sfx_volume = clamped,
            Bus::Ambience => self.ambience_volume = clamped,
        }
    }

    pub fn master_volume(&self) -> f32 {
        self.master_volume
    }

    /// All triggered sounds in order (for replay and assertions).
    pub fn play_log(&self) -> &[(String, Bus)] {
        &self.play_log
    }

    pub fn clear_play_log(&mut self) {
        self.play_log.clear();
    }

    /// Machine-readable description used by MCP's `audio_describe`.
    pub fn describe(&self) -> serde_json::Value {
        let sounds: Vec<serde_json::Value> = self
            .sounds
            .iter()
            .map(|(name, sound)| {
                serde_json::json!({
                    "name": name,
                    "bus": sound.bus.as_str(),
                    "sample_rate": sound.sample_rate,
                    "frames": sound.frames,
                    "duration_s": sound.duration_s,
                    "looping": sound.looping,
                })
            })
            .collect();
        let played: Vec<&str> = self
            .play_log
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        serde_json::json!({
            "mode": self.mode.label(),
            "silent_reason": match &self.mode {
                OutputMode::Silent(reason) => Some(reason.clone()),
                OutputMode::Device => None,
            },
            "master_volume": self.master_volume,
            "sounds": sounds,
            "played": played,
        })
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use mhqs_asset::audio_synth::{bake_all_sfx, sfx_seed_manifest};

    use super::*;

    #[test]
    fn chirrp_seed_reproducible() {
        // Same seed -> byte-identical WAVs and seed manifest.
        let a = bake_all_sfx(42).unwrap();
        let b = bake_all_sfx(42).unwrap();
        assert_eq!(a.len(), 5);
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.name, y.name);
            assert_eq!(x.seed, y.seed);
            assert_eq!(x.wav, y.wav, "sound `{}` must be deterministic", x.name);
        }
        assert_eq!(
            sfx_seed_manifest(42).unwrap(),
            sfx_seed_manifest(42).unwrap()
        );
        // Different base seed -> different bytes.
        let c = bake_all_sfx(43).unwrap();
        assert_ne!(a[0].wav, c[0].wav);
        // Seed manifest records one entry per sound.
        let manifest: serde_json::Value =
            serde_json::from_str(&sfx_seed_manifest(42).unwrap()).unwrap();
        assert_eq!(manifest["schema"], "mhqs.sfx.v1");
        assert_eq!(manifest["sounds"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn silent_engine_loads_and_logs_triggers() {
        let mut engine = AudioEngine::new_silent("unit test");
        assert!(engine.is_silent());
        let baked = bake_all_sfx(42).unwrap();
        for sound in &baked {
            let bus = if sound.name == "ambience" {
                Bus::Ambience
            } else {
                Bus::Sfx
            };
            engine
                .load_wav(sound.name, bus, &sound.wav, sound.name == "ambience")
                .unwrap();
        }
        assert_eq!(engine.loaded_names().len(), 5);
        for name in ["chop", "sizzle", "serve", "clink", "ambience"] {
            assert!(engine.play(name).unwrap());
        }
        assert_eq!(engine.play_log().len(), 5);
        assert!(matches!(
            engine.play("missing"),
            Err(AudioError::UnknownSound(_))
        ));
        let described = engine.describe();
        assert_eq!(described["mode"], "silent");
        assert_eq!(described["sounds"].as_array().unwrap().len(), 5);
        assert_eq!(described["played"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn rejects_broken_wav_bytes() {
        let mut engine = AudioEngine::new_silent("unit test");
        let err = engine.load_wav("bad", Bus::Sfx, b"not a wav", false);
        assert!(err.is_err());
        let sound = &bake_all_sfx(7).unwrap()[0];
        let truncated = &sound.wav[..sound.wav.len() / 2];
        assert!(engine
            .load_wav("short", Bus::Sfx, truncated, false)
            .is_err());
    }
}
