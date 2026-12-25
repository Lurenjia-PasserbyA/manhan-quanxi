// SPDX-License-Identifier: Apache-2.0
//! Skeleton definition and pose evaluation.

use glam::Mat4;
use mhqs_scene::Transform;

/// One bone in a skeleton hierarchy.
#[derive(Debug, Clone, PartialEq)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// Rest-pose local transform relative to the parent bone.
    pub rest: Transform,
}

/// Skeleton with a built-in low-poly chef humanoid hierarchy.
#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton {
    pub bones: Vec<Bone>,
}

impl Skeleton {
    /// Built-in humanoid rig (12 bones). Forward is `-Z`, up is `+Y`.
    pub fn humanoid() -> Self {
        let mut bones = Vec::new();
        let mut add = |name: &str, parent: Option<usize>, t: [f32; 3]| {
            bones.push(Bone {
                name: name.to_string(),
                parent,
                rest: Transform::from_xyz(t[0], t[1], t[2]),
            });
        };
        add("root", None, [0.0, 0.0, 0.0]); // 0
        add("hips", Some(0), [0.0, 0.95, 0.0]); // 1
        add("spine", Some(1), [0.0, 0.28, 0.0]); // 2
        add("head", Some(2), [0.0, 0.36, 0.0]); // 3
        add("upper_arm_l", Some(2), [-0.26, 0.20, 0.0]); // 4
        add("lower_arm_l", Some(4), [0.0, -0.28, 0.0]); // 5
        add("upper_arm_r", Some(2), [0.26, 0.20, 0.0]); // 6
        add("lower_arm_r", Some(6), [0.0, -0.28, 0.0]); // 7
        add("upper_leg_l", Some(1), [-0.13, -0.02, 0.0]); // 8
        add("lower_leg_l", Some(8), [0.0, -0.45, 0.0]); // 9
        add("upper_leg_r", Some(1), [0.13, -0.02, 0.0]); // 10
        add("lower_leg_r", Some(10), [0.0, -0.45, 0.0]); // 11
        Self { bones }
    }

    pub fn len(&self) -> usize {
        self.bones.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bones.is_empty()
    }

    pub fn bone_index(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    pub fn rest_locals(&self) -> Vec<Transform> {
        self.bones.iter().map(|b| b.rest).collect()
    }

    /// Compute world-space matrices for every bone from local poses.
    pub fn compute_world(&self, locals: &[Transform]) -> Vec<Mat4> {
        let mut world = vec![Mat4::IDENTITY; self.bones.len()];
        for (i, bone) in self.bones.iter().enumerate() {
            let local = locals.get(i).copied().unwrap_or(bone.rest).matrix();
            world[i] = match bone.parent {
                Some(parent) if parent < i => world[parent] * local,
                _ => local,
            };
        }
        world
    }

    /// Rest-pose world matrices.
    pub fn rest_world(&self) -> Vec<Mat4> {
        self.compute_world(&self.rest_locals())
    }

    /// Skin matrices `world * inverse(rest_world)` mapping rest-space vertices
    /// into the current pose.
    pub fn skin_matrices(&self, locals: &[Transform]) -> Vec<Mat4> {
        let world = self.compute_world(locals);
        let rest = self.rest_world();
        world
            .into_iter()
            .zip(rest)
            .map(|(w, r)| w * r.inverse())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn humanoid_rest_and_skin_matrices() {
        let skeleton = Skeleton::humanoid();
        assert_eq!(skeleton.len(), 12);
        assert_eq!(skeleton.bone_index("head"), Some(3));
        let rest_locals = skeleton.rest_locals();
        let skin = skeleton.skin_matrices(&rest_locals);
        for m in &skin {
            // At rest, skin matrices are identity.
            let e = *m - Mat4::IDENTITY;
            assert!(e.to_cols_array().iter().all(|v| v.abs() < 1e-5));
        }
        let world = skeleton.compute_world(&rest_locals);
        let head = world[3].transform_point3(Vec3::ZERO);
        assert!(
            (head - Vec3::new(0.0, 1.59, 0.0)).length() < 1e-4,
            "head at {head:?}"
        );
    }

    #[test]
    fn rotating_a_parent_moves_children() {
        let skeleton = Skeleton::humanoid();
        let mut locals = skeleton.rest_locals();
        let arm_idx = skeleton.bone_index("upper_arm_r").unwrap();
        locals[arm_idx].rotation = glam::Quat::from_rotation_z(-0.5);
        let world = skeleton.compute_world(&locals);
        let hand = world[skeleton.bone_index("lower_arm_r").unwrap()].transform_point3(Vec3::ZERO);
        let rest = skeleton.rest_world()[7].transform_point3(Vec3::ZERO);
        assert!(
            (hand - rest).length() > 0.05,
            "child bone must move with rotated parent"
        );
        assert!(hand.is_finite());
    }
}
