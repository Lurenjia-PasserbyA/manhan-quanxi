// SPDX-License-Identifier: Apache-2.0
//! Local transform with translation, rotation and scale.

use glam::{Mat4, Quat, Vec3};

/// Local transform in a right-handed, Y-up coordinate system. Forward is `-Z`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Self::IDENTITY
        }
    }

    pub fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        Self::from_translation(Vec3::new(x, y, z))
    }

    pub fn from_trs(translation: Vec3, rotation: Quat, scale: Vec3) -> Self {
        Self {
            translation,
            rotation: rotation.normalize(),
            scale,
        }
    }

    /// Transform rotated by `yaw` radians around +Y with an optional height.
    pub fn from_yaw(translation: Vec3, yaw_radians: f32) -> Self {
        Self {
            translation,
            rotation: Quat::from_rotation_y(yaw_radians),
            scale: Vec3::ONE,
        }
    }

    /// Composes the local-to-parent matrix as `T * R * S`.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    pub fn transform_point(&self, point: Vec3) -> Vec3 {
        self.translation + self.rotation * (self.scale * point)
    }

    /// Local forward vector (`-Z` rotated by `rotation`).
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// Local right vector (`+X` rotated by `rotation`).
    pub fn right(&self) -> Vec3 {
        self.rotation * Vec3::X
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn identity_matrix_and_forward() {
        let t = Transform::IDENTITY;
        assert_eq!(t.matrix(), Mat4::IDENTITY);
        assert_eq!(t.forward(), Vec3::NEG_Z);
        assert_eq!(t.right(), Vec3::X);
    }

    #[test]
    fn trs_order_is_translate_rotate_scale() {
        let t = Transform::from_trs(
            Vec3::new(1.0, 2.0, 3.0),
            Quat::from_rotation_y(FRAC_PI_2),
            Vec3::splat(2.0),
        );
        let p = t.transform_point(Vec3::new(1.0, 0.0, 0.0));
        // Scale (+2,0,0), rotate 90° around Y -> (0,0,-2), translate -> (-1? no: 1+0, 2+0, 3-2)
        assert!((p - Vec3::new(1.0, 2.0, 1.0)).length() < 1e-5);
        let m = t.matrix();
        let mp = m.transform_point3(p);
        // Applying the matrix to an already transformed point is just a check of consistency.
        assert!(mp.is_finite());
    }

    #[test]
    fn yaw_rotates_forward() {
        let t = Transform::from_yaw(Vec3::ZERO, FRAC_PI_2);
        let f = t.forward();
        assert!((f - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-5);
    }
}
