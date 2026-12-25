// SPDX-License-Identifier: Apache-2.0
//! JSON-configured animation state machine with cross-fade blending.

use std::collections::BTreeMap;
use std::path::Path;

use glam::Mat4;
use mhqs_scene::Transform;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::clip::{blend_poses, procedural_clip, AnimationClip, PROCEDURAL_CLIPS};
use crate::skeleton::Skeleton;

pub const ANIM_SCHEMA: &str = "mhqs.anim.v1";

#[derive(Debug, Error)]
pub enum AnimError {
    #[error("failed to read animation config `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse animation config: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("unsupported animation schema `{0}`, expected `{ANIM_SCHEMA}`")]
    UnsupportedSchema(String),
    #[error("animation initial state `{0}` is not defined")]
    UnknownInitialState(String),
    #[error("transition references unknown state `{0}`")]
    UnknownTransitionState(String),
    #[error("state `{state}` references unknown clip `{clip}` (known: {})", PROCEDURAL_CLIPS.join(", "))]
    UnknownClip { state: String, clip: String },
    #[error("transition threshold for `{from}` -> `{to}` is not finite")]
    InvalidThreshold { from: String, to: String },
    #[error("action trigger on `{from}` -> `{to}` has an empty action name")]
    EmptyAction { from: String, to: String },
    #[error("glTF error: {0}")]
    Gltf(String),
}

fn default_speed() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimStateDef {
    pub clip: String,
    #[serde(default = "default_speed")]
    pub speed: f32,
    #[serde(default)]
    pub looping: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TriggerDef {
    SpeedAbove { threshold: f32 },
    SpeedBelow { threshold: f32 },
    Action { name: String },
    ActionDone,
    Seated,
    NotSeated,
}

impl TriggerDef {
    pub fn matches(&self, params: &AnimParams) -> bool {
        match self {
            TriggerDef::SpeedAbove { threshold } => params.speed > *threshold,
            TriggerDef::SpeedBelow { threshold } => params.speed < *threshold,
            TriggerDef::Action { name } => params.action.as_deref() == Some(name.as_str()),
            TriggerDef::ActionDone => params.action_done,
            TriggerDef::Seated => params.seated,
            TriggerDef::NotSeated => !params.seated,
        }
    }
}

// `deny_unknown_fields` is intentionally omitted: serde does not support it
// together with `#[serde(flatten)]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransitionDef {
    pub from: String,
    pub to: String,
    #[serde(flatten)]
    pub trigger: TriggerDef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateMachineConfig {
    pub schema: String,
    pub initial: String,
    pub states: BTreeMap<String, AnimStateDef>,
    #[serde(default)]
    pub transitions: Vec<TransitionDef>,
}

impl StateMachineConfig {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, AnimError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|source| AnimError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_json(&text)
    }

    pub fn from_json(json: &str) -> Result<Self, AnimError> {
        let config: Self = serde_json::from_str(json)?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        if self.schema != ANIM_SCHEMA {
            return Err(AnimError::UnsupportedSchema(self.schema.clone()));
        }
        if !self.states.contains_key(&self.initial) {
            return Err(AnimError::UnknownInitialState(self.initial.clone()));
        }
        for (state_name, state) in &self.states {
            if !PROCEDURAL_CLIPS.contains(&state.clip.as_str()) {
                return Err(AnimError::UnknownClip {
                    state: state_name.clone(),
                    clip: state.clip.clone(),
                });
            }
            if !state.speed.is_finite() || state.speed <= 0.0 {
                return Err(AnimError::InvalidThreshold {
                    from: state_name.clone(),
                    to: state_name.clone(),
                });
            }
        }
        for transition in &self.transitions {
            if !self.states.contains_key(&transition.from) {
                return Err(AnimError::UnknownTransitionState(transition.from.clone()));
            }
            if !self.states.contains_key(&transition.to) {
                return Err(AnimError::UnknownTransitionState(transition.to.clone()));
            }
            match &transition.trigger {
                TriggerDef::SpeedAbove { threshold } | TriggerDef::SpeedBelow { threshold } => {
                    if !threshold.is_finite() {
                        return Err(AnimError::InvalidThreshold {
                            from: transition.from.clone(),
                            to: transition.to.clone(),
                        });
                    }
                }
                TriggerDef::Action { name } if name.trim().is_empty() => {
                    return Err(AnimError::EmptyAction {
                        from: transition.from.clone(),
                        to: transition.to.clone(),
                    });
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Inputs evaluated by transitions each update.
#[derive(Debug, Clone, Default)]
pub struct AnimParams {
    pub speed: f32,
    pub action: Option<String>,
    pub action_done: bool,
    pub seated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionEvent {
    pub from: String,
    pub to: String,
}

/// Runs the state machine, samples clips and cross-fades between states.
pub struct AnimationController {
    config: StateMachineConfig,
    skeleton: Skeleton,
    clips: BTreeMap<String, AnimationClip>,
    clips_by_name: BTreeMap<String, AnimationClip>,
    state: String,
    time: f32,
    previous_pose: Option<Vec<Transform>>,
    blend_elapsed: f32,
    blend_duration: f32,
}

impl AnimationController {
    pub fn new(config: StateMachineConfig, skeleton: Skeleton) -> Result<Self, AnimError> {
        config.validate()?;
        let mut clips = BTreeMap::new();
        let mut clips_by_name = BTreeMap::new();
        for clip_name in PROCEDURAL_CLIPS {
            if let Some(clip) = procedural_clip(clip_name, &skeleton) {
                clips_by_name.insert(clip_name.to_string(), clip);
            }
        }
        for state in config.states.values() {
            let clip = clips_by_name
                .get(&state.clip)
                .ok_or_else(|| AnimError::UnknownClip {
                    state: state.clip.clone(),
                    clip: state.clip.clone(),
                })?
                .clone();
            clips.insert(state.clip.clone(), clip);
        }
        let state = config.initial.clone();
        Ok(Self {
            config,
            skeleton,
            clips,
            clips_by_name,
            state,
            time: 0.0,
            previous_pose: None,
            blend_elapsed: 0.0,
            blend_duration: 0.15,
        })
    }

    pub fn skeleton(&self) -> &Skeleton {
        &self.skeleton
    }

    pub fn current_state(&self) -> &str {
        &self.state
    }

    pub fn current_clip_name(&self) -> &str {
        &self.config.states[&self.state].clip
    }

    pub fn current_time(&self) -> f32 {
        self.time
    }

    pub fn blend_progress(&self) -> f32 {
        if self.blend_duration <= 0.0 {
            1.0
        } else {
            (self.blend_elapsed / self.blend_duration).clamp(0.0, 1.0)
        }
    }

    /// Advance the state machine and playback timers. Transitions are evaluated
    /// in configuration order from the current state.
    pub fn update(&mut self, dt: f32, params: &AnimParams) -> Vec<TransitionEvent> {
        let mut events = Vec::new();
        let current = self.state.clone();
        let next = self
            .config
            .transitions
            .iter()
            .find(|t| t.from == current && t.trigger.matches(params))
            .map(|t| t.to.clone());
        if let Some(next) = next {
            if next != current {
                let pose_before = self.sample_local();
                self.previous_pose = Some(pose_before);
                self.blend_elapsed = 0.0;
                self.time = 0.0;
                self.state = next.clone();
                events.push(TransitionEvent {
                    from: current,
                    to: next,
                });
            }
        }
        let speed = self.config.states[&self.state].speed.max(0.0);
        self.time += dt.max(0.0) * speed;
        if self.previous_pose.is_some() {
            self.blend_elapsed += dt.max(0.0);
            if self.blend_elapsed >= self.blend_duration {
                self.previous_pose = None;
            }
        }
        events
    }

    /// Sample the current pose (with cross-fade blend if active).
    pub fn sample_local(&self) -> Vec<Transform> {
        let state_def = &self.config.states[&self.state];
        let clip = &self.clips[&state_def.clip];
        let looping = state_def.looping.unwrap_or(clip.looping);
        let current = clip.sample_with_looping(&self.skeleton, self.time, looping);
        match &self.previous_pose {
            Some(prev) if self.blend_elapsed < self.blend_duration => {
                let w = (self.blend_elapsed / self.blend_duration).clamp(0.0, 1.0);
                blend_poses(prev, &current, w)
            }
            _ => current,
        }
    }

    /// Skin matrices for the current pose.
    pub fn skin_matrices(&self) -> Vec<Mat4> {
        self.skeleton.skin_matrices(&self.sample_local())
    }

    /// Available clips (for inspection / tooling).
    pub fn available_clips(&self) -> &BTreeMap<String, AnimationClip> {
        &self.clips_by_name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> StateMachineConfig {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../configs/animation.json");
        StateMachineConfig::load(path).expect("configs/animation.json must be valid")
    }

    fn controller() -> AnimationController {
        AnimationController::new(config(), Skeleton::humanoid()).unwrap()
    }

    #[test]
    fn repo_config_is_valid_and_looping_transitions_work() {
        let mut ctrl = controller();
        assert_eq!(ctrl.current_state(), "idle");
        // idle -> walk
        let events = ctrl.update(
            0.1,
            &AnimParams {
                speed: 1.0,
                ..Default::default()
            },
        );
        assert_eq!(
            events,
            vec![TransitionEvent {
                from: "idle".into(),
                to: "walk".into()
            }]
        );
        assert_eq!(ctrl.current_state(), "walk");
        // stays walking
        assert!(ctrl
            .update(
                0.1,
                &AnimParams {
                    speed: 0.8,
                    ..Default::default()
                }
            )
            .is_empty());
        // walk -> idle
        let events = ctrl.update(
            0.1,
            &AnimParams {
                speed: 0.0,
                ..Default::default()
            },
        );
        assert_eq!(events[0].to, "idle");
        assert_eq!(ctrl.current_state(), "idle");
    }

    #[test]
    fn action_and_seated_transitions() {
        let mut ctrl = controller();
        let params = AnimParams {
            action: Some("cook".into()),
            ..Default::default()
        };
        assert_eq!(ctrl.update(0.05, &params)[0].to, "cook");
        assert_eq!(ctrl.current_state(), "cook");
        // ActionDone returns to idle.
        let done = AnimParams {
            action_done: true,
            ..Default::default()
        };
        assert_eq!(ctrl.update(0.05, &done)[0].to, "idle");
        // Seated -> sit, NotSeated -> idle.
        let seated = AnimParams {
            seated: true,
            ..Default::default()
        };
        assert_eq!(ctrl.update(0.05, &seated)[0].to, "sit");
        let events = ctrl.update(0.05, &AnimParams::default());
        assert_eq!(events[0].to, "idle");
        // Serve action.
        let serve = AnimParams {
            action: Some("serve".into()),
            ..Default::default()
        };
        assert_eq!(ctrl.update(0.05, &serve)[0].to, "serve");
    }

    #[test]
    fn cross_fade_blends_between_poses() {
        let mut ctrl = controller();
        // Start cooking and finish the blend so poses are pure.
        ctrl.update(
            0.016,
            &AnimParams {
                action: Some("cook".into()),
                ..Default::default()
            },
        );
        for _ in 0..20 {
            ctrl.update(
                0.016,
                &AnimParams {
                    action: Some("cook".into()),
                    ..Default::default()
                },
            );
        }
        assert!(ctrl.previous_pose.is_none());
        let cook_pose = ctrl.sample_local();
        // Switch back to idle: mid-blend pose differs from both endpoints.
        ctrl.update(
            0.016,
            &AnimParams {
                action_done: true,
                ..Default::default()
            },
        );
        assert!(ctrl.previous_pose.is_some());
        assert!(ctrl.blend_progress() < 1.0);
        let blended = ctrl.sample_local();
        assert_ne!(blended, cook_pose);
        let skin = ctrl.skin_matrices();
        assert_eq!(skin.len(), 12);
        assert!(skin
            .iter()
            .all(|m| m.to_cols_array().iter().all(|v| v.is_finite())));
        // After the blend window the previous pose is dropped.
        for _ in 0..20 {
            ctrl.update(0.016, &AnimParams::default());
        }
        assert!(ctrl.previous_pose.is_none());
    }

    #[test]
    fn invalid_configs_report_clear_errors() {
        let base = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../configs/animation.json"
        ))
        .unwrap();
        let wrong_schema = base.replace("mhqs.anim.v1", "mhqs.anim.v9");
        assert!(matches!(
            StateMachineConfig::from_json(&wrong_schema),
            Err(AnimError::UnsupportedSchema(_))
        ));
        let bad_initial = base.replace("\"initial\": \"idle\"", "\"initial\": \"flying\"");
        assert!(matches!(
            StateMachineConfig::from_json(&bad_initial),
            Err(AnimError::UnknownInitialState(_))
        ));
        let bad_clip = base.replace("\"clip\": \"walk\"", "\"clip\": \"moonwalk\"");
        assert!(matches!(
            StateMachineConfig::from_json(&bad_clip),
            Err(AnimError::UnknownClip { .. })
        ));
        let bad_target = base.replace("\"to\": \"walk\"", "\"to\": \"dance\"");
        assert!(matches!(
            StateMachineConfig::from_json(&bad_target),
            Err(AnimError::UnknownTransitionState(_))
        ));
        let broken_json = base.replace("{", "");
        assert!(matches!(
            StateMachineConfig::from_json(&broken_json),
            Err(AnimError::Parse(_))
        ));
    }
}
