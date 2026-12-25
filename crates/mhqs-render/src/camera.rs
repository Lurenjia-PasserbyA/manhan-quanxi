// SPDX-License-Identifier: Apache-2.0
//! Camera with perspective (first/third person) and orthographic (top-down) modes.

use glam::{Mat4, Vec3, Vec4};

/// View + projection definition used by the renderer and player controller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
    pub aspect: f32,
    /// When set, the camera uses an orthographic projection with this half-height.
    pub ortho_half_height: Option<f32>,
}

impl Camera {
    pub fn perspective(
        eye: Vec3,
        target: Vec3,
        fov_y_deg: f32,
        aspect: f32,
        near: f32,
        far: f32,
    ) -> Self {
        Self {
            eye,
            target,
            up: Vec3::Y,
            fov_y: fov_y_deg.to_radians(),
            near,
            far,
            aspect: aspect.max(0.01),
            ortho_half_height: None,
        }
    }

    pub fn orthographic(
        eye: Vec3,
        target: Vec3,
        up: Vec3,
        half_height: f32,
        aspect: f32,
        near: f32,
        far: f32,
    ) -> Self {
        Self {
            eye,
            target,
            up,
            fov_y: 45.0_f32.to_radians(),
            near,
            far,
            aspect: aspect.max(0.01),
            ortho_half_height: Some(half_height.max(0.1)),
        }
    }

    pub fn forward(&self) -> Vec3 {
        (self.target - self.eye).normalize_or_zero()
    }

    pub fn view_matrix(&self) -> Mat4 {
        Mat4::look_at_rh(self.eye, self.target, self.up)
    }

    pub fn projection_matrix(&self) -> Mat4 {
        match self.ortho_half_height {
            Some(half_h) => {
                let half_w = half_h * self.aspect;
                Mat4::orthographic_rh(-half_w, half_w, -half_h, half_h, self.near, self.far)
            }
            None => Mat4::perspective_rh(self.fov_y, self.aspect, self.near, self.far),
        }
    }

    pub fn view_projection(&self) -> Mat4 {
        self.projection_matrix() * self.view_matrix()
    }

    pub fn is_orthographic(&self) -> bool {
        self.ortho_half_height.is_some()
    }

    /// World-space corners of the frustum slice between `near` and `far` view
    /// depths. Used for cascade shadow fitting.
    pub fn frustum_slice_corners(&self, near: f32, far: f32) -> [Vec3; 8] {
        let mut corners = [Vec3::ZERO; 8];
        let xs = [-1.0f32, 1.0];
        let ys = [-1.0f32, 1.0];
        // For perspective cameras, NDC z=0/1 maps to near/far only at the
        // projection's own near/far. To slice at arbitrary depths we instead
        // build the slice in view space along the frustum edges.
        let n = near.clamp(0.001, self.far * 0.99);
        let f = far.clamp(n + 0.01, self.far);
        let (view_n, view_f) = match self.ortho_half_height {
            Some(half_h) => {
                let half_w = half_h * self.aspect;
                let mut out_n = [Vec3::ZERO; 4];
                let mut out_f = [Vec3::ZERO; 4];
                let mut i = 0;
                for x in xs {
                    for y in ys {
                        out_n[i] = Vec3::new(x * half_w, y * half_h, -n);
                        out_f[i] = Vec3::new(x * half_w, y * half_h, -f);
                        i += 1;
                    }
                }
                (out_n, out_f)
            }
            None => {
                let tan_half = (self.fov_y * 0.5).tan();
                let mut out_n = [Vec3::ZERO; 4];
                let mut out_f = [Vec3::ZERO; 4];
                let mut i = 0;
                for x in xs {
                    for y in ys {
                        out_n[i] = Vec3::new(x * n * tan_half * self.aspect, y * n * tan_half, -n);
                        out_f[i] = Vec3::new(x * f * tan_half * self.aspect, y * f * tan_half, -f);
                        i += 1;
                    }
                }
                (out_n, out_f)
            }
        };
        let inv_view = self.view_matrix().inverse();
        for i in 0..4 {
            corners[i] = inv_view.transform_point3(view_n[i]);
            corners[i + 4] = inv_view.transform_point3(view_f[i]);
        }
        corners
    }

    /// Project a world point into NDC; returns `None` when behind the camera.
    pub fn world_to_ndc(&self, world: Vec3) -> Option<Vec3> {
        let clip: Vec4 = self.view_projection() * world.extend(1.0);
        if clip.w.abs() < 1e-6 || clip.w < 0.0 {
            return None;
        }
        Some(Vec3::new(clip.x / clip.w, clip.y / clip.w, clip.z / clip.w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perspective_depth_maps_near_to_zero_and_far_to_one() {
        let cam = Camera::perspective(Vec3::ZERO, Vec3::NEG_Z, 60.0, 16.0 / 9.0, 0.1, 100.0);
        let near_ndc = cam.world_to_ndc(Vec3::new(0.0, 0.0, -0.1)).unwrap();
        let far_ndc = cam.world_to_ndc(Vec3::new(0.0, 0.0, -100.0)).unwrap();
        assert!(near_ndc.z.abs() < 1e-3, "near z = {}", near_ndc.z);
        assert!((far_ndc.z - 1.0).abs() < 1e-3, "far z = {}", far_ndc.z);
        assert!(cam.world_to_ndc(Vec3::new(0.0, 0.0, 1.0)).is_none());
        assert!(near_ndc.x.abs() < 1e-5 && near_ndc.y.abs() < 1e-5);
    }

    #[test]
    fn orthographic_projection_fits_configured_height() {
        let cam = Camera::orthographic(
            Vec3::new(0.0, 20.0, 0.0),
            Vec3::ZERO,
            Vec3::NEG_Z,
            8.0,
            16.0 / 9.0,
            0.1,
            80.0,
        );
        let top = cam.world_to_ndc(Vec3::new(0.0, 0.0, -8.0)).unwrap();
        assert!((top.y - 1.0).abs() < 1e-3, "top y = {}", top.y);
        let right = cam
            .world_to_ndc(Vec3::new(8.0 * 16.0 / 9.0, 0.0, 0.0))
            .unwrap();
        assert!((right.x - 1.0).abs() < 1e-3, "right x = {}", right.x);
        let mid = cam.world_to_ndc(Vec3::ZERO).unwrap();
        assert!(mid.x.abs() < 1e-5 && mid.y.abs() < 1e-5);
        assert!(cam.is_orthographic());
    }

    #[test]
    fn frustum_corners_span_slice() {
        let cam = Camera::perspective(
            Vec3::new(0.0, 2.0, 5.0),
            Vec3::new(0.0, 1.0, 0.0),
            60.0,
            16.0 / 9.0,
            0.1,
            50.0,
        );
        let corners = cam.frustum_slice_corners(2.0, 8.0);
        for c in corners {
            assert!(c.is_finite());
        }
        let view = cam.view_matrix();
        let near_z = -view.transform_point3(corners[0]).z;
        let far_z = -view.transform_point3(corners[4]).z;
        assert!((near_z - 2.0).abs() < 0.05, "near corner depth {}", near_z);
        assert!((far_z - 8.0).abs() < 0.05, "far corner depth {}", far_z);
    }
}
