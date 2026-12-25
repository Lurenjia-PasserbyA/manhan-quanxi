// SPDX-License-Identifier: Apache-2.0
//! Skeletal animation: skeleton evaluation, keyframe sampling, pose blending,
//! a JSON state machine, procedural clips, and glTF skeletal import.

pub mod clip;
pub mod gltf_loader;
pub mod skeleton;
pub mod state_machine;

pub use clip::{
    blend_poses, procedural_clip, sample_channel, AnimationClip, BoneChannel, Keyframe,
    PROCEDURAL_CLIPS,
};
pub use gltf_loader::{load_gltf_animation, GltfAnimation};
pub use skeleton::{Bone, Skeleton};
pub use state_machine::{
    AnimError, AnimParams, AnimStateDef, AnimationController, StateMachineConfig, TransitionDef,
    TransitionEvent, TriggerDef, ANIM_SCHEMA,
};
