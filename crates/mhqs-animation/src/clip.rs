// SPDX-License-Identifier: Apache-2.0
//! Animation clips, keyframe sampling, pose blending and procedural clips.

use std::f32::consts::TAU;

use glam::{EulerRot, Quat, Vec3};
use mhqs_scene::Transform;

use crate::skeleton::Skeleton;

/// A keyframe for one bone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keyframe {
    pub time: f32,
    pub transform: Transform,
}

/// Keyframes for a single bone.
#[derive(Debug, Clone, PartialEq)]
pub struct BoneChannel {
    pub bone: usize,
    pub keys: Vec<Keyframe>,
}

/// A named animation clip.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationClip {
    pub name: String,
    pub duration: f32,
    pub looping: bool,
    pub channels: Vec<BoneChannel>,
}

/// Interpolate two transforms: lerp translation/scale, slerp rotation.
pub fn lerp_transform(a: &Transform, b: &Transform, t: f32) -> Transform {
    let t = t.clamp(0.0, 1.0);
    Transform {
        translation: a.translation.lerp(b.translation, t),
        rotation: a.rotation.slerp(b.rotation, t),
        scale: a.scale.lerp(b.scale, t),
    }
}

/// Sample one channel at time `t` (before looping is applied).
pub fn sample_channel(keys: &[Keyframe], t: f32) -> Option<Transform> {
    if keys.is_empty() {
        return None;
    }
    if t <= keys[0].time {
        return Some(keys[0].transform);
    }
    let last = keys[keys.len() - 1];
    if t >= last.time {
        return Some(last.transform);
    }
    for pair in keys.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t >= a.time && t <= b.time {
            let span = (b.time - a.time).max(1e-6);
            let alpha = (t - a.time) / span;
            return Some(lerp_transform(&a.transform, &b.transform, alpha));
        }
    }
    Some(last.transform)
}

impl AnimationClip {
    /// Sample the clip into local bone poses. Bones without channels keep their
    /// rest pose. `looping` overrides the clip's own loop flag.
    pub fn sample_with_looping(
        &self,
        skeleton: &Skeleton,
        time: f32,
        looping: bool,
    ) -> Vec<Transform> {
        let mut pose = skeleton.rest_locals();
        let t = if looping && self.duration > 0.0 {
            time.rem_euclid(self.duration)
        } else {
            time.clamp(0.0, self.duration.max(0.0))
        };
        for channel in &self.channels {
            if let Some(transform) = sample_channel(&channel.keys, t) {
                if channel.bone < pose.len() {
                    pose[channel.bone] = transform;
                }
            }
        }
        pose
    }

    pub fn sample(&self, skeleton: &Skeleton, time: f32) -> Vec<Transform> {
        self.sample_with_looping(skeleton, time, self.looping)
    }
}

/// Blend two full-skeleton poses.
pub fn blend_poses(a: &[Transform], b: &[Transform], t: f32) -> Vec<Transform> {
    let len = a.len().max(b.len());
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        match (a.get(i), b.get(i)) {
            (Some(ta), Some(tb)) => out.push(lerp_transform(ta, tb, t)),
            (Some(ta), None) => out.push(*ta),
            (None, Some(tb)) => out.push(*tb),
            (None, None) => out.push(Transform::IDENTITY),
        }
    }
    out
}

pub const PROCEDURAL_CLIPS: [&str; 5] = ["idle", "walk", "cook", "serve", "sit"];

fn channel_rot(
    bone: usize,
    rest: Transform,
    duration: f32,
    steps: usize,
    f: impl Fn(f32) -> Quat,
) -> BoneChannel {
    let keys = (0..=steps)
        .map(|i| {
            let time = duration * i as f32 / steps as f32;
            let mut transform = rest;
            transform.rotation = f(time) * rest.rotation;
            Keyframe { time, transform }
        })
        .collect();
    BoneChannel { bone, keys }
}

fn channel_pos(
    bone: usize,
    rest: Transform,
    duration: f32,
    steps: usize,
    f: impl Fn(f32) -> Vec3,
) -> BoneChannel {
    let keys = (0..=steps)
        .map(|i| {
            let time = duration * i as f32 / steps as f32;
            let mut transform = rest;
            transform.translation = rest.translation + f(time);
            Keyframe { time, transform }
        })
        .collect();
    BoneChannel { bone, keys }
}

/// Build one of the five built-in procedural clips.
pub fn procedural_clip(name: &str, skeleton: &Skeleton) -> Option<AnimationClip> {
    let rest = skeleton.rest_locals();
    let idx = |bone: &str| skeleton.bone_index(bone);
    let mut channels = Vec::new();
    let (duration, looping) = match name {
        "idle" => {
            let d = 2.0;
            if let Some(i) = idx("spine") {
                channels.push(channel_rot(i, rest[i], d, 8, |t| {
                    let a = t / d * TAU;
                    Quat::from_euler(EulerRot::XYZ, 0.025 * a.sin(), 0.0, 0.015 * (a * 0.5).sin())
                }));
            }
            if let Some(i) = idx("head") {
                channels.push(channel_rot(i, rest[i], d, 8, |t| {
                    let a = t / d * TAU;
                    Quat::from_euler(EulerRot::XYZ, 0.03 * (a + 0.8).sin(), 0.05 * a.sin(), 0.0)
                }));
            }
            if let Some(i) = idx("upper_arm_l") {
                channels.push(channel_rot(i, rest[i], d, 8, |t| {
                    Quat::from_rotation_x(0.05 * (t / d * TAU).sin())
                }));
            }
            if let Some(i) = idx("upper_arm_r") {
                channels.push(channel_rot(i, rest[i], d, 8, |t| {
                    Quat::from_rotation_x(-0.05 * (t / d * TAU).sin())
                }));
            }
            (d, true)
        }
        "walk" => {
            let d = 0.8;
            for (bone, sign, amp) in [
                ("upper_leg_l", 1.0f32, 0.55f32),
                ("upper_leg_r", -1.0, 0.55),
            ] {
                if let Some(i) = idx(bone) {
                    channels.push(channel_rot(i, rest[i], d, 16, move |t| {
                        Quat::from_rotation_x(sign * amp * (t / d * TAU).sin())
                    }));
                }
            }
            for (bone, sign, amp) in [
                ("lower_leg_l", -1.0f32, 0.45f32),
                ("lower_leg_r", -1.0, 0.45),
            ] {
                if let Some(i) = idx(bone) {
                    channels.push(channel_rot(i, rest[i], d, 16, move |t| {
                        let phase = (t / d * TAU).sin();
                        Quat::from_rotation_x(-sign.abs() * amp * (0.5 - 0.5 * phase).max(0.0))
                    }));
                }
            }
            for (bone, sign) in [("upper_arm_l", -1.0f32), ("upper_arm_r", 1.0f32)] {
                if let Some(i) = idx(bone) {
                    channels.push(channel_rot(i, rest[i], d, 16, move |t| {
                        Quat::from_rotation_x(sign * 0.38 * (t / d * TAU).sin())
                    }));
                }
            }
            if let Some(i) = idx("spine") {
                channels.push(channel_rot(i, rest[i], d, 16, |t| {
                    Quat::from_euler(EulerRot::XYZ, 0.06, 0.07 * (t / d * TAU).sin(), 0.0)
                }));
            }
            if let Some(i) = idx("hips") {
                channels.push(channel_pos(i, rest[i], d, 16, |t| {
                    Vec3::new(0.0, 0.035 * (2.0 * t / d * TAU).sin().abs(), 0.0)
                }));
            }
            (d, true)
        }
        "cook" => {
            let d = 0.6;
            if let Some(i) = idx("upper_arm_r") {
                channels.push(channel_rot(i, rest[i], d, 12, |t| {
                    Quat::from_rotation_x(-1.05 + 0.42 * (t / d * TAU * 2.0).sin())
                }));
            }
            if let Some(i) = idx("lower_arm_r") {
                channels.push(channel_rot(i, rest[i], d, 12, |t| {
                    Quat::from_rotation_x(-0.55 + 0.35 * (t / d * TAU * 2.0).sin())
                }));
            }
            if let Some(i) = idx("upper_arm_l") {
                channels.push(channel_rot(i, rest[i], d, 12, |t| {
                    Quat::from_rotation_x(-0.95 + 0.08 * (t / d * TAU).sin())
                }));
            }
            if let Some(i) = idx("spine") {
                channels.push(channel_rot(i, rest[i], d, 12, |_| {
                    Quat::from_rotation_x(-0.16)
                }));
            }
            (d, true)
        }
        "serve" => {
            let d = 0.8;
            for bone in ["upper_arm_l", "upper_arm_r"] {
                if let Some(i) = idx(bone) {
                    channels.push(channel_rot(i, rest[i], d, 10, |t| {
                        let lift = (t / d).min(1.0);
                        Quat::from_rotation_x(-0.25 - 0.95 * lift + 0.05 * (t / d * TAU).sin())
                    }));
                }
            }
            for bone in ["lower_arm_l", "lower_arm_r"] {
                if let Some(i) = idx(bone) {
                    channels.push(channel_rot(i, rest[i], d, 10, |t| {
                        Quat::from_rotation_x(-0.35 - 0.25 * (t / d).min(1.0))
                    }));
                }
            }
            if let Some(i) = idx("spine") {
                channels.push(channel_rot(i, rest[i], d, 10, |t| {
                    Quat::from_rotation_x(-0.08 * (t / d).min(1.0))
                }));
            }
            (d, false)
        }
        "sit" => {
            let d = 0.5;
            if let Some(i) = idx("hips") {
                channels.push(channel_pos(i, rest[i], d, 10, |t| {
                    let s = (t / d).clamp(0.0, 1.0);
                    Vec3::new(0.0, -0.42 * s, 0.06 * s)
                }));
                channels.push(channel_rot(i, rest[i], d, 10, |t| {
                    Quat::from_rotation_x(-0.12 * (t / d).clamp(0.0, 1.0))
                }));
            }
            for bone in ["upper_leg_l", "upper_leg_r"] {
                if let Some(i) = idx(bone) {
                    channels.push(channel_rot(i, rest[i], d, 10, |t| {
                        Quat::from_rotation_x(1.35 * (t / d).clamp(0.0, 1.0))
                    }));
                }
            }
            for bone in ["lower_leg_l", "lower_leg_r"] {
                if let Some(i) = idx(bone) {
                    channels.push(channel_rot(i, rest[i], d, 10, |t| {
                        Quat::from_rotation_x(-1.35 * (t / d).clamp(0.0, 1.0))
                    }));
                }
            }
            if let Some(i) = idx("spine") {
                channels.push(channel_rot(i, rest[i], d, 10, |_| {
                    Quat::from_rotation_x(0.12)
                }));
            }
            (d, false)
        }
        _ => return None,
    };
    Some(AnimationClip {
        name: name.to_string(),
        duration,
        looping,
        channels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedural_clips_sample_and_loop() {
        let skeleton = Skeleton::humanoid();
        for name in PROCEDURAL_CLIPS {
            let clip = procedural_clip(name, &skeleton).unwrap();
            assert_eq!(clip.name, name);
            assert!(clip.duration > 0.0);
            let a = clip.sample(&skeleton, 0.0);
            let b = clip.sample(&skeleton, clip.duration * 0.37);
            assert_eq!(a.len(), skeleton.len());
            assert!(a
                .iter()
                .all(|t| t.translation.is_finite() && t.rotation.is_finite()));
            assert_ne!(a, b, "{name} should animate");
            if clip.looping {
                let end = clip.sample(&skeleton, clip.duration);
                assert_eq!(end, a, "{name} should loop seamlessly");
                let wrapped = clip.sample(&skeleton, clip.duration + 0.01);
                let direct = clip.sample(&skeleton, 0.01);
                for (w, d) in wrapped.iter().zip(direct.iter()) {
                    assert!(
                        (w.translation - d.translation).length() < 1e-5,
                        "{name} wrapped translation"
                    );
                    assert!(
                        w.rotation.dot(d.rotation).abs() > 1.0 - 1e-5,
                        "{name} wrapped rotation"
                    );
                }
            }
        }
        assert!(procedural_clip("unknown", &skeleton).is_none());
    }

    #[test]
    fn blending_midpoint_is_between_poses() {
        let skeleton = Skeleton::humanoid();
        let a = skeleton.rest_locals();
        let mut b = a.clone();
        b[1].translation += Vec3::new(0.0, 1.0, 0.0);
        let mid = blend_poses(&a, &b, 0.5);
        assert!((mid[1].translation.y - (a[1].translation.y + 0.5)).abs() < 1e-5);
        assert_eq!(blend_poses(&a, &b, 0.0), a);
        assert_eq!(blend_poses(&a, &b, 1.0), b);
    }

    #[test]
    fn channel_interpolation_handles_edges() {
        let keys = vec![
            Keyframe {
                time: 0.0,
                transform: Transform::from_xyz(0.0, 0.0, 0.0),
            },
            Keyframe {
                time: 1.0,
                transform: Transform::from_xyz(2.0, 0.0, 0.0),
            },
        ];
        assert_eq!(sample_channel(&keys, -1.0).unwrap().translation, Vec3::ZERO);
        assert_eq!(
            sample_channel(&keys, 2.0).unwrap().translation,
            Vec3::new(2.0, 0.0, 0.0)
        );
        assert_eq!(
            sample_channel(&keys, 0.25).unwrap().translation,
            Vec3::new(0.5, 0.0, 0.0)
        );
        assert!(sample_channel(&[], 0.5).is_none());
    }
}
