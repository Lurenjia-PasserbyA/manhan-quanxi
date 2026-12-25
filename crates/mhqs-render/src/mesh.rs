// SPDX-License-Identifier: Apache-2.0
//! CPU mesh data and procedural low-poly primitive builders.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};

/// Interleaved PBR vertex.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub tangent: [f32; 4],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl Vertex {
    pub fn new(position: Vec3, normal: Vec3, tangent: Vec3, uv: Vec2, color: [f32; 4]) -> Self {
        let tangent = tangent.normalize_or_zero();
        Self {
            position: position.to_array(),
            normal: normal.normalize_or_zero().to_array(),
            tangent: [tangent.x, tangent.y, tangent.z, 1.0],
            uv: uv.to_array(),
            color,
        }
    }
}

/// Indexed triangle mesh on the CPU.
#[derive(Debug, Clone, Default)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Append another mesh transformed by `transform` (positions, normals and tangents).
    pub fn append_transformed(&mut self, other: &MeshData, transform: &Mat4) {
        let base = self.vertices.len() as u32;
        let normal_mat = glam::Mat3::from_mat4(*transform).inverse().transpose();
        let rot = glam::Mat3::from_mat4(*transform);
        for v in &other.vertices {
            let p = transform.transform_point3(Vec3::from_array(v.position));
            let n = (normal_mat * Vec3::from_array(v.normal)).normalize_or_zero();
            let t = (rot * Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2])).normalize_or_zero();
            self.vertices.push(Vertex {
                position: p.to_array(),
                normal: n.to_array(),
                tangent: [t.x, t.y, t.z, v.tangent[3]],
                uv: v.uv,
                color: v.color,
            });
        }
        self.indices.extend(other.indices.iter().map(|i| i + base));
    }

    pub fn transformed(&self, transform: &Mat4) -> MeshData {
        let mut out = MeshData::new();
        out.append_transformed(self, transform);
        out
    }

    /// Axis-aligned bounds of the vertices.
    pub fn aabb(&self) -> Option<(Vec3, Vec3)> {
        if self.vertices.is_empty() {
            return None;
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &self.vertices {
            let p = Vec3::from_array(v.position);
            min = min.min(p);
            max = max.max(p);
        }
        Some((min, max))
    }

    /// Add one planar quad. `u` and `v` define the surface orientation; the
    /// normal is `u x v`, and the quad spans `center ± u * half_u ± v * half_v`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_face(
        &mut self,
        center: Vec3,
        u: Vec3,
        v: Vec3,
        half_u: f32,
        half_v: f32,
        uv_scale: f32,
        color: [f32; 4],
    ) {
        let u = u.normalize_or_zero();
        let v = v.normalize_or_zero();
        let normal = u.cross(v).normalize_or_zero();
        let base = self.vertices.len() as u32;
        let corners = [
            (-1.0, -1.0, 0.0, 2.0 * half_v),
            (1.0, -1.0, 2.0 * half_u, 2.0 * half_v),
            (1.0, 1.0, 2.0 * half_u, 0.0),
            (-1.0, 1.0, 0.0, 0.0),
        ];
        for (su, sv, tu, tv) in corners {
            let pos = center + u * (half_u * su) + v * (half_v * sv);
            let uv = Vec2::new(tu * uv_scale, tv * uv_scale);
            self.vertices.push(Vertex::new(pos, normal, u, uv, color));
        }
        self.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Horizontal quad on the XZ plane facing +Y, centered at `center`.
    pub fn plane(center: Vec3, width: f32, depth: f32, uv_scale: f32, color: [f32; 4]) -> MeshData {
        let mut mesh = MeshData::new();
        // u = +X, v = -Z gives normal +Y.
        mesh.add_face(
            center,
            Vec3::X,
            Vec3::NEG_Z,
            width * 0.5,
            depth * 0.5,
            uv_scale,
            color,
        );
        mesh
    }

    /// Floor quad spanning `min..max` in XZ at height `y` (facing +Y).
    pub fn floor_rect(
        min_x: f32,
        min_z: f32,
        max_x: f32,
        max_z: f32,
        y: f32,
        uv_scale: f32,
        color: [f32; 4],
    ) -> MeshData {
        let center = Vec3::new((min_x + max_x) * 0.5, y, (min_z + max_z) * 0.5);
        Self::plane(center, max_x - min_x, max_z - min_z, uv_scale, color)
    }

    /// Axis-aligned box centered at the origin with the given full size.
    pub fn box_mesh(size: Vec3, uv_scale: f32, color: [f32; 4]) -> MeshData {
        let h = size * 0.5;
        let mut mesh = MeshData::new();
        // +Z
        mesh.add_face(
            Vec3::new(0.0, 0.0, h.z),
            Vec3::X,
            Vec3::Y,
            h.x,
            h.y,
            uv_scale,
            color,
        );
        // -Z
        mesh.add_face(
            Vec3::new(0.0, 0.0, -h.z),
            -Vec3::X,
            Vec3::Y,
            h.x,
            h.y,
            uv_scale,
            color,
        );
        // +X
        mesh.add_face(
            Vec3::new(h.x, 0.0, 0.0),
            -Vec3::Z,
            Vec3::Y,
            h.z,
            h.y,
            uv_scale,
            color,
        );
        // -X
        mesh.add_face(
            Vec3::new(-h.x, 0.0, 0.0),
            Vec3::Z,
            Vec3::Y,
            h.z,
            h.y,
            uv_scale,
            color,
        );
        // +Y
        mesh.add_face(
            Vec3::new(0.0, h.y, 0.0),
            Vec3::X,
            -Vec3::Z,
            h.x,
            h.z,
            uv_scale,
            color,
        );
        // -Y
        mesh.add_face(
            Vec3::new(0.0, -h.y, 0.0),
            Vec3::X,
            Vec3::Z,
            h.x,
            h.z,
            uv_scale,
            color,
        );
        mesh
    }

    /// Vertical wall quad from `a` to `b` (XZ) with the given height, facing
    /// right of the a→b direction.
    pub fn wall(a: Vec3, b: Vec3, height: f32, uv_scale: f32, color: [f32; 4]) -> MeshData {
        let dir = b - a;
        let length = dir.length();
        let u = dir.normalize_or_zero();
        let up = Vec3::Y;
        let normal = u.cross(up);
        let mut mesh = MeshData::new();
        let base = 0u32;
        let up_offset = up * height;
        let corners = [
            (a, 0.0, 0.0),
            (b, length * uv_scale, 0.0),
            (b + up_offset, length * uv_scale, height * uv_scale),
            (a + up_offset, 0.0, height * uv_scale),
        ];
        for (pos, tu, tv) in corners {
            mesh.vertices
                .push(Vertex::new(pos, normal, u, Vec2::new(tu, tv), color));
        }
        mesh.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        mesh
    }

    /// Vertical cylinder along +Y, base at y = 0, with optional caps.
    pub fn cylinder(
        radius_bottom: f32,
        radius_top: f32,
        height: f32,
        segments: u32,
        uv_scale: f32,
        color: [f32; 4],
    ) -> MeshData {
        let segments = segments.max(3);
        let stride = segments + 1;
        let mut mesh = MeshData::new();
        let tau = std::f32::consts::TAU;

        // Side: bottom ring then top ring.
        let side_base = mesh.vertices.len() as u32;
        for (radius, y) in [(radius_bottom, 0.0), (radius_top, height)] {
            for i in 0..=segments {
                let u = i as f32 / segments as f32;
                let a = u * tau;
                let (s, c) = a.sin_cos();
                let pos = Vec3::new(c * radius, y, s * radius);
                let normal = Vec3::new(c, 0.0, s);
                let tangent = Vec3::new(-s, 0.0, c);
                mesh.vertices.push(Vertex::new(
                    pos,
                    normal,
                    tangent,
                    Vec2::new(u * tau * radius * uv_scale, y * uv_scale),
                    color,
                ));
            }
        }
        for i in 0..segments {
            let b0 = side_base + i;
            let b1 = b0 + 1;
            let t0 = side_base + stride + i;
            let t1 = t0 + 1;
            mesh.indices.extend([b0, t1, b1, b0, t0, t1]);
        }

        // Caps
        if radius_top > 0.0 {
            let center_idx = mesh.vertices.len() as u32;
            mesh.vertices.push(Vertex::new(
                Vec3::new(0.0, height, 0.0),
                Vec3::Y,
                Vec3::X,
                Vec2::new(0.5, 0.5),
                color,
            ));
            let ring_start = mesh.vertices.len() as u32;
            for i in 0..=segments {
                let a = i as f32 / segments as f32 * tau;
                let (s, c) = a.sin_cos();
                mesh.vertices.push(Vertex::new(
                    Vec3::new(c * radius_top, height, s * radius_top),
                    Vec3::Y,
                    Vec3::Z,
                    Vec2::new(c * 0.5 + 0.5, s * 0.5 + 0.5),
                    color,
                ));
            }
            for i in 0..segments {
                mesh.indices
                    .extend([center_idx, ring_start + i + 1, ring_start + i]);
            }
        }
        if radius_bottom > 0.0 {
            let center_idx = mesh.vertices.len() as u32;
            mesh.vertices.push(Vertex::new(
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::NEG_Y,
                Vec3::X,
                Vec2::new(0.5, 0.5),
                color,
            ));
            let ring_start = mesh.vertices.len() as u32;
            for i in 0..=segments {
                let a = i as f32 / segments as f32 * tau;
                let (s, c) = a.sin_cos();
                mesh.vertices.push(Vertex::new(
                    Vec3::new(c * radius_bottom, 0.0, s * radius_bottom),
                    Vec3::NEG_Y,
                    Vec3::Z,
                    Vec2::new(c * 0.5 + 0.5, s * 0.5 + 0.5),
                    color,
                ));
            }
            for i in 0..segments {
                mesh.indices
                    .extend([center_idx, ring_start + i, ring_start + i + 1]);
            }
        }
        mesh
    }

    /// UV sphere centered at the origin.
    pub fn sphere(
        radius: f32,
        rings: u32,
        segments: u32,
        uv_scale: f32,
        color: [f32; 4],
    ) -> MeshData {
        let rings = rings.max(2);
        let segments = segments.max(3);
        let mut mesh = MeshData::new();
        for r in 0..=rings {
            let v = r as f32 / rings as f32;
            let theta = v * std::f32::consts::PI;
            let (sin_t, cos_t) = theta.sin_cos();
            for s in 0..=segments {
                let u = s as f32 / segments as f32;
                let phi = u * std::f32::consts::TAU;
                let (sin_p, cos_p) = phi.sin_cos();
                let normal = Vec3::new(cos_p * sin_t, cos_t, sin_p * sin_t);
                let pos = normal * radius;
                let tangent = Vec3::new(-sin_p, 0.0, cos_p);
                mesh.vertices.push(Vertex::new(
                    pos,
                    normal,
                    tangent,
                    Vec2::new(
                        u * uv_scale * radius * std::f32::consts::TAU,
                        v * uv_scale * radius * std::f32::consts::PI,
                    ),
                    color,
                ));
            }
        }
        let stride = segments + 1;
        for r in 0..rings {
            for s in 0..segments {
                let a = r * stride + s;
                let b = a + 1;
                let c = a + stride;
                let d = c + 1;
                mesh.indices.extend([a, c, b, b, c, d]);
            }
        }
        mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_and_box_have_expected_geometry() {
        let plane = MeshData::plane(Vec3::ZERO, 4.0, 2.0, 0.5, [1.0; 4]);
        assert_eq!(plane.vertex_count(), 4);
        assert_eq!(plane.triangle_count(), 2);
        assert!(plane.vertices.iter().all(|v| v.position[1] == 0.0));
        assert!(plane.vertices.iter().all(|v| v.normal == [0.0, 1.0, 0.0]));
        let bounds = plane.aabb().unwrap();
        assert_eq!(bounds.0, Vec3::new(-2.0, 0.0, -1.0));
        assert_eq!(bounds.1, Vec3::new(2.0, 0.0, 1.0));

        let cube = MeshData::box_mesh(Vec3::new(2.0, 4.0, 6.0), 1.0, [1.0; 4]);
        assert_eq!(cube.vertex_count(), 24);
        assert_eq!(cube.triangle_count(), 12);
        let b = cube.aabb().unwrap();
        assert_eq!(b.0, Vec3::new(-1.0, -2.0, -3.0));
        assert_eq!(b.1, Vec3::new(1.0, 2.0, 3.0));
        // Every face normal must be axis-aligned and unit length.
        for v in &cube.vertices {
            let n = Vec3::from_array(v.normal);
            assert!((n.length() - 1.0).abs() < 1e-5);
            assert_eq!(n.abs().max_element(), 1.0);
        }
    }

    #[test]
    fn transform_composes() {
        let cube = MeshData::box_mesh(Vec3::splat(1.0), 1.0, [1.0; 4]);
        let m = Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0));
        let moved = cube.transformed(&m);
        let (min, max) = moved.aabb().unwrap();
        assert!((min.x - 4.5).abs() < 1e-4);
        assert!((max.x - 5.5).abs() < 1e-4);
    }

    #[test]
    fn cylinder_and_sphere_build_valid_indices() {
        let cyl = MeshData::cylinder(0.5, 0.4, 1.0, 16, 1.0, [1.0; 4]);
        assert!(cyl.vertex_count() > 32);
        assert!(cyl
            .indices
            .iter()
            .all(|&i| (i as usize) < cyl.vertex_count()));
        assert_eq!(cyl.indices.len() % 3, 0);
        let ball = MeshData::sphere(0.5, 8, 12, 1.0, [1.0; 4]);
        assert!(ball
            .indices
            .iter()
            .all(|&i| (i as usize) < ball.vertex_count()));
        let (min, max) = ball.aabb().unwrap();
        assert!(min.y >= -0.5 - 1e-4 && max.y <= 0.5 + 1e-4);
    }
}
