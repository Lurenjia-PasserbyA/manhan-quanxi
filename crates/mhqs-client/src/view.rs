// SPDX-License-Identifier: Apache-2.0
//! Camera modes (first-person, third-person with collision, top-down orbit)
//! and player-facing view labels.

use glam::{Vec2, Vec3};
use mhqs_physics::{raycast_any, Aabb, Ray};
use mhqs_render::Camera;

/// The three M1 camera modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    FirstPerson,
    ThirdPerson,
    TopDown,
}

impl ViewMode {
    pub const ALL: [ViewMode; 3] = [
        ViewMode::FirstPerson,
        ViewMode::ThirdPerson,
        ViewMode::TopDown,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "first_person" | "first" | "fp" => Some(ViewMode::FirstPerson),
            "third_person" | "third" | "tp" => Some(ViewMode::ThirdPerson),
            "top_down" | "topdown" | "iso" | "isometric" => Some(ViewMode::TopDown),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ViewMode::FirstPerson => "first_person",
            ViewMode::ThirdPerson => "third_person",
            ViewMode::TopDown => "top_down",
        }
    }

    /// Chinese HUD label.
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::FirstPerson => "第一人称",
            ViewMode::ThirdPerson => "第三人称",
            ViewMode::TopDown => "俯视等距",
        }
    }

    pub fn next(self) -> ViewMode {
        match self {
            ViewMode::FirstPerson => ViewMode::ThirdPerson,
            ViewMode::ThirdPerson => ViewMode::TopDown,
            ViewMode::TopDown => ViewMode::FirstPerson,
        }
    }
}

/// Holds the active view mode and top-down orbit parameters.
#[derive(Debug, Clone)]
pub struct CameraRig {
    pub mode: ViewMode,
    /// Top-down orbit yaw in radians.
    pub topdown_yaw: f32,
    /// Top-down zoom multiplier (0.6 = close, 2.2 = far).
    pub topdown_zoom: f32,
}

impl Default for CameraRig {
    fn default() -> Self {
        Self {
            mode: ViewMode::ThirdPerson,
            topdown_yaw: 0.0,
            topdown_zoom: 1.0,
        }
    }
}

impl CameraRig {
    pub fn new(mode: ViewMode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    fn player_forward(yaw: f32) -> Vec3 {
        Vec3::new(-yaw.sin(), 0.0, -yaw.cos())
    }

    pub fn camera(&self, player: Vec3, yaw: f32, colliders: &[Aabb], aspect: f32) -> Camera {
        let forward = Self::player_forward(yaw);
        match self.mode {
            ViewMode::FirstPerson => {
                // Eye at standing head height; near plane small enough for melee
                // interaction but clear of geometry behind the player.
                let eye = player + Vec3::new(0.0, 1.58, 0.0);
                let target = eye + forward * 4.0;
                Camera::perspective(eye, target, 68.0, aspect, 0.06, 80.0)
            }
            ViewMode::ThirdPerson => {
                let target = player + Vec3::new(0.0, 1.35, 0.0);
                let right = Vec3::new(-forward.z, 0.0, forward.x);
                let desired = 3.4;
                let offset_dir = (-forward + Vec3::new(0.0, 0.35, 0.0) + right * 0.35).normalize();
                let mut distance = desired;
                // Camera collision: pull the camera in when geometry lies between
                // the head target and the ideal eye position.
                let ray = Ray::new(target, offset_dir);
                if let Some(hit) = raycast_any(&ray, colliders, desired) {
                    distance = (hit.distance - 0.22).clamp(0.6, desired);
                }
                let eye = target + offset_dir * distance;
                Camera::perspective(eye, target, 60.0, aspect, 0.08, 120.0)
            }
            ViewMode::TopDown => {
                let focus = player + Vec3::new(0.0, 0.6, 0.0);
                let (sin_y, cos_y) = self.topdown_yaw.sin_cos();
                let horizontal = Vec3::new(sin_y, 0.0, cos_y) * 8.6 * self.topdown_zoom;
                let eye = focus + horizontal + Vec3::new(0.0, 12.0 * self.topdown_zoom, 0.0);
                let half_height = 5.2 * self.topdown_zoom;
                Camera::orthographic(eye, focus, Vec3::Y, half_height, aspect, 0.1, 80.0)
            }
        }
    }

    /// Rotate the top-down orbit (no-op in other modes).
    pub fn orbit(&mut self, delta_yaw: f32) {
        if self.mode == ViewMode::TopDown {
            self.topdown_yaw = (self.topdown_yaw + delta_yaw).rem_euclid(std::f32::consts::TAU);
        }
    }

    /// Zoom the top-down camera (clamped).
    pub fn zoom(&mut self, factor: f32) {
        if self.mode == ViewMode::TopDown {
            self.topdown_zoom = (self.topdown_zoom * factor).clamp(0.6, 2.2);
        }
    }

    /// Movement axis in world space given camera yaw (used by the windowed
    /// controller so WASD is camera-relative in top-down mode).
    pub fn movement_basis(&self, player_yaw: f32) -> (Vec2, Vec2) {
        match self.mode {
            ViewMode::TopDown => {
                // Camera looks from (sin(yaw), cos(yaw)) toward the focus, so
                // "forward" on screen points opposite the horizontal eye offset.
                let f = Vec2::new(-self.topdown_yaw.sin(), -self.topdown_yaw.cos());
                let r = Vec2::new(-f.y, f.x);
                (f, r)
            }
            _ => (
                Vec2::new(-player_yaw.sin(), -player_yaw.cos()),
                Vec2::new(player_yaw.cos(), -player_yaw.sin()),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mhqs_physics::PlayerBody;

    #[test]
    fn view_mode_roundtrip_and_cycle() {
        for mode in ViewMode::ALL {
            assert_eq!(ViewMode::parse(mode.as_str()), Some(mode));
            assert_eq!(mode.next().next().next(), mode);
            assert!(!mode.label().is_empty());
        }
        assert_eq!(ViewMode::parse("nope"), None);
    }

    #[test]
    fn third_person_camera_pulls_in_against_walls() {
        let player = Vec3::new(0.0, 0.0, 0.0);
        let yaw = 0.0; // facing -Z, camera sits behind at +Z
        let rig = CameraRig::new(ViewMode::ThirdPerson);

        let open = rig.camera(player, yaw, &[], 16.0 / 9.0);
        assert!(open.eye.z > 1.0, "camera behind the player: {:?}", open.eye);
        let open_dist = open.eye.distance(Vec3::new(0.0, 1.35, 0.0));

        // A wall right behind the player must pull the camera closer.
        let wall = Aabb::new(Vec3::new(-2.0, 0.0, 0.9), Vec3::new(2.0, 3.0, 1.1));
        let blocked = rig.camera(player, yaw, &[wall], 16.0 / 9.0);
        let blocked_dist = blocked.eye.distance(Vec3::new(0.0, 1.35, 0.0));
        assert!(
            blocked_dist < open_dist,
            "blocked {blocked_dist} should be closer than open {open_dist}"
        );
        assert!(
            blocked.eye.z < 0.9,
            "camera stays in front of the wall: {:?}",
            blocked.eye
        );
        // Camera never ends up inside the collider.
        let body = PlayerBody::default();
        assert!(!wall.contains_point(blocked.eye));
        assert!(body.height > 0.0);
    }

    #[test]
    fn first_person_and_top_down_cameras_are_stable() {
        let player = Vec3::new(1.0, 0.0, 2.0);
        let fp = CameraRig::new(ViewMode::FirstPerson).camera(player, 0.0, &[], 16.0 / 9.0);
        assert!((fp.eye - (player + Vec3::new(0.0, 1.58, 0.0))).length() < 1e-5);
        assert!(
            fp.forward().z < -0.9,
            "first person looks along -Z at yaw 0"
        );

        let mut rig = CameraRig::new(ViewMode::TopDown);
        let td = rig.camera(player, 0.0, &[], 16.0 / 9.0);
        assert!(td.is_orthographic());
        assert!(td.eye.y > 9.0);
        assert!(td.ortho_half_height.is_some());
        rig.orbit(std::f32::consts::FRAC_PI_2);
        assert!((rig.topdown_yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        rig.zoom(10.0);
        assert!(rig.topdown_zoom <= 2.2 + 1e-6);
        rig.zoom(0.001);
        assert!(rig.topdown_zoom >= 0.6 - 1e-6);
        // Orbit rotates the eye around the focus.
        rig.topdown_yaw = 0.0;
        let a = rig.camera(player, 0.0, &[], 16.0 / 9.0).eye;
        rig.orbit(1.0);
        let b = rig.camera(player, 0.0, &[], 16.0 / 9.0).eye;
        assert!((a - b).length() > 1.0);
    }
}
