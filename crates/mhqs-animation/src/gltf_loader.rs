// SPDX-License-Identifier: Apache-2.0
//! Minimal glTF 2.0 skeletal animation importer: reads the first skin's joint
//! hierarchy and all animation clips (translation / rotation / scale channels).

use glam::{Quat, Vec3};
use gltf::animation::util::ReadOutputs;
use mhqs_scene::Transform;

use crate::clip::{AnimationClip, BoneChannel, Keyframe};
use crate::skeleton::{Bone, Skeleton};
use crate::state_machine::AnimError;

/// Skeleton and clips imported from a glTF/GLB file.
#[derive(Debug, Clone)]
pub struct GltfAnimation {
    pub skeleton: Skeleton,
    pub clips: Vec<AnimationClip>,
}

fn gltf_err(context: &str, err: impl std::fmt::Display) -> AnimError {
    AnimError::Gltf(format!("{context}: {err}"))
}

/// Import the first skin and all animation clips from glTF/GLB bytes.
pub fn load_gltf_animation(bytes: &[u8]) -> Result<GltfAnimation, AnimError> {
    let (document, buffers, _images) =
        gltf::import_slice(bytes).map_err(|err| gltf_err("failed to import glTF", err))?;
    let skin = document
        .skins()
        .next()
        .ok_or_else(|| AnimError::Gltf("glTF contains no skin".into()))?;
    let joint_nodes: Vec<gltf::Node> = skin.joints().collect();
    if joint_nodes.is_empty() {
        return Err(AnimError::Gltf("skin has no joints".into()));
    }
    let joint_position = |node_index: usize| -> Option<usize> {
        joint_nodes.iter().position(|n| n.index() == node_index)
    };
    // gltf 1.x exposes no `parent()` accessor, so build a node -> parent map.
    let mut node_parent: Vec<Option<usize>> = vec![None; document.nodes().count()];
    for node in document.nodes() {
        for child in node.children() {
            if let Some(slot) = node_parent.get_mut(child.index()) {
                *slot = Some(node.index());
            }
        }
    }

    let mut bones = Vec::with_capacity(joint_nodes.len());
    for node in &joint_nodes {
        let (t, r, s) = node.transform().decomposed();
        let parent = node_parent
            .get(node.index())
            .copied()
            .flatten()
            .and_then(joint_position);
        bones.push(Bone {
            name: node.name().unwrap_or("bone").to_string(),
            parent,
            rest: Transform {
                translation: Vec3::from_array(t),
                rotation: Quat::from_xyzw(r[0], r[1], r[2], r[3]).normalize(),
                scale: Vec3::from_array(s),
            },
        });
    }
    let skeleton = Skeleton { bones };

    let get_buffer = |buffer: gltf::Buffer<'_>| -> Option<&[u8]> {
        buffers.get(buffer.index()).map(|data| data.0.as_slice())
    };

    let mut clips = Vec::new();
    for animation in document.animations() {
        let mut channels = Vec::new();
        let mut duration = 0.0f32;
        for channel in animation.channels() {
            let target = channel.target().node();
            let Some(bone) = joint_position(target.index()) else {
                continue;
            };
            let reader = channel.reader(get_buffer);
            let Some(times) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = times.collect();
            let Some(outputs) = reader.read_outputs() else {
                continue;
            };
            let keys: Vec<Keyframe> = match outputs {
                ReadOutputs::Translations(values) => times
                    .iter()
                    .zip(values)
                    .map(|(time, value)| Keyframe {
                        time: *time,
                        transform: Transform {
                            translation: Vec3::from_array(value),
                            ..skeleton.bones[bone].rest
                        },
                    })
                    .collect(),
                ReadOutputs::Rotations(values) => times
                    .iter()
                    .zip(values.into_f32())
                    .map(|(time, value)| Keyframe {
                        time: *time,
                        transform: Transform {
                            rotation: Quat::from_xyzw(value[0], value[1], value[2], value[3])
                                .normalize(),
                            ..skeleton.bones[bone].rest
                        },
                    })
                    .collect(),
                ReadOutputs::Scales(values) => times
                    .iter()
                    .zip(values)
                    .map(|(time, value)| Keyframe {
                        time: *time,
                        transform: Transform {
                            scale: Vec3::from_array(value),
                            ..skeleton.bones[bone].rest
                        },
                    })
                    .collect(),
                ReadOutputs::MorphTargetWeights(_) => continue,
            };
            for key in &keys {
                duration = duration.max(key.time);
            }
            channels.push(BoneChannel { bone, keys });
        }
        clips.push(AnimationClip {
            name: animation.name().unwrap_or("clip").to_string(),
            duration,
            // glTF carries no loop flag; players decide per clip.
            looping: false,
            channels,
        });
    }
    Ok(GltfAnimation { skeleton, clips })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny GLB in memory: one joint with a translation animation.
    fn tiny_glb() -> Vec<u8> {
        // BIN: times [0, 1] (f32), translations [(0,0,0),(0,1,0)], inverse bind identity (mat4).
        let mut bin = Vec::new();
        bin.extend_from_slice(&0.0f32.to_le_bytes());
        bin.extend_from_slice(&1.0f32.to_le_bytes());
        for v in [0.0f32, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let identity: [f32; 16] = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        for v in identity {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        let json = r#"{
          "asset": {"version": "2.0"},
          "scene": 0,
          "scenes": [{"nodes": [0]}],
          "nodes": [
            {"name": "root", "children": [1]},
            {"name": "arm", "translation": [0.0, 0.0, 0.0]}
          ],
          "skins": [{"joints": [1], "inverseBindMatrices": 2}],
          "buffers": [{"byteLength": 96}],
          "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 8},
            {"buffer": 0, "byteOffset": 8, "byteLength": 24},
            {"buffer": 0, "byteOffset": 32, "byteLength": 64}
          ],
          "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0.0], "max": [1.0]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": 1, "type": "MAT4"}
          ],
          "animations": [{
            "name": "wave",
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "translation"}}],
            "samplers": [{"input": 0, "output": 1, "interpolation": "LINEAR"}]
          }]
        }"#;
        let mut json_bytes = json.as_bytes().to_vec();
        while !json_bytes.len().is_multiple_of(4) {
            json_bytes.push(b' ');
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        glb
    }

    #[test]
    fn imports_skeleton_and_animation_from_glb() {
        let glb = tiny_glb();
        let imported = load_gltf_animation(&glb).unwrap();
        assert_eq!(imported.skeleton.len(), 1);
        assert_eq!(imported.skeleton.bones[0].name, "arm");
        assert_eq!(imported.clips.len(), 1);
        let clip = &imported.clips[0];
        assert_eq!(clip.name, "wave");
        assert!((clip.duration - 1.0).abs() < 1e-5);
        let start = clip.sample(&imported.skeleton, 0.0);
        let mid = clip.sample(&imported.skeleton, 0.5);
        let end = clip.sample(&imported.skeleton, 1.0);
        assert!((start[0].translation.y - 0.0).abs() < 1e-5);
        assert!((mid[0].translation.y - 0.5).abs() < 1e-5);
        assert!((end[0].translation.y - 1.0).abs() < 1e-5);
        // Loose trailing bytes / garbage must fail cleanly.
        assert!(load_gltf_animation(b"not a glb").is_err());
    }
}
