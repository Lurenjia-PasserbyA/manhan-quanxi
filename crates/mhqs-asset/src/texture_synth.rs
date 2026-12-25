// SPDX-License-Identifier: Apache-2.0
//! Deterministic procedural kitchen PBR texture synthesis.
//!
//! Four surfaces (stove, wood, brick, metal) are generated from periodic noise
//! with fixed seeds: an sRGB albedo map, a tangent-space normal map, and an ORM
//! map (R = ambient occlusion, G = roughness, B = metallic). Output bytes depend
//! only on `(surface, size, seed)` and are identical in serial and parallel mode.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

use crate::{ktx2, AssetError};

/// The four kitchen surface materials required by M1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceKind {
    Stove,
    Wood,
    Brick,
    Metal,
}

impl SurfaceKind {
    pub const ALL: [SurfaceKind; 4] = [
        SurfaceKind::Stove,
        SurfaceKind::Wood,
        SurfaceKind::Brick,
        SurfaceKind::Metal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SurfaceKind::Stove => "stove",
            SurfaceKind::Wood => "wood",
            SurfaceKind::Brick => "brick",
            SurfaceKind::Metal => "metal",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == name)
    }

    /// Base seed for this surface; combined with the user seed.
    pub fn base_seed(self) -> u64 {
        match self {
            SurfaceKind::Stove => 0x5374_6F76_6500_0001,
            SurfaceKind::Wood => 0x576F_6F64_0000_0002,
            SurfaceKind::Brick => 0x4272_6963_6B00_0003,
            SurfaceKind::Metal => 0x4D65_7461_6C00_0004,
        }
    }

    /// Normal-map strength multiplier.
    pub fn normal_strength(self) -> f32 {
        match self {
            SurfaceKind::Stove => 1.6,
            SurfaceKind::Wood => 2.4,
            SurfaceKind::Brick => 3.2,
            SurfaceKind::Metal => 1.2,
        }
    }

    /// Human-readable description recorded in the asset manifest.
    pub fn description(self) -> &'static str {
        match self {
            SurfaceKind::Stove => "灶台：铸铁与热锈蚀表面",
            SurfaceKind::Wood => "木：暖色木纹桌面与案板",
            SurfaceKind::Brick => "砖：红砖墙与灰缝",
            SurfaceKind::Metal => "金属：拉丝不锈钢台面",
        }
    }
}

/// RGBA8 texture with a full mip chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureData {
    pub width: u32,
    pub height: u32,
    pub srgb: bool,
    pub levels: Vec<Vec<u8>>,
}

impl TextureData {
    pub fn new(
        width: u32,
        height: u32,
        srgb: bool,
        levels: Vec<Vec<u8>>,
    ) -> Result<Self, AssetError> {
        if width == 0 || height == 0 {
            return Err(AssetError::InvalidTexture(
                "texture dimensions must be non-zero".into(),
            ));
        }
        if levels.is_empty() {
            return Err(AssetError::InvalidTexture(
                "texture must have at least one mip level".into(),
            ));
        }
        let expected = mip_level_count(width, height) as usize;
        if levels.len() != expected {
            return Err(AssetError::InvalidTexture(format!(
                "expected {expected} mip levels for {width}x{height}, got {}",
                levels.len()
            )));
        }
        for (index, level) in levels.iter().enumerate() {
            let (lw, lh) = mip_dimensions(width, height, index as u32);
            let expected_len = (lw as usize) * (lh as usize) * 4;
            if level.len() != expected_len {
                return Err(AssetError::InvalidTexture(format!(
                    "mip {index} size mismatch: expected {expected_len} bytes, got {}",
                    level.len()
                )));
            }
        }
        Ok(Self {
            width,
            height,
            srgb,
            levels,
        })
    }

    pub fn level_count(&self) -> u32 {
        self.levels.len() as u32
    }

    pub fn level_bytes(&self, level: usize) -> &[u8] {
        &self.levels[level]
    }

    pub fn mip_dimensions(&self, level: usize) -> (u32, u32) {
        mip_dimensions(self.width, self.height, level as u32)
    }

    /// Decode level 0 into a `(width, height, rgba)` triple.
    pub fn to_rgba_image(&self) -> (&[u8], u32, u32) {
        (&self.levels[0], self.width, self.height)
    }
}

/// One complete PBR material set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PbrSet {
    pub surface: SurfaceKind,
    pub size: u32,
    pub seed: u64,
    pub albedo: TextureData,
    pub normal: TextureData,
    pub orm: TextureData,
}

pub fn mip_level_count(width: u32, height: u32) -> u32 {
    let mut w = width;
    let mut h = height;
    let mut count = 1;
    while w > 1 || h > 1 {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        count += 1;
    }
    count
}

pub fn mip_dimensions(width: u32, height: u32, level: u32) -> (u32, u32) {
    let shift = level.min(31);
    ((width >> shift).max(1), (height >> shift).max(1))
}

fn lattice_hash(ix: i32, iy: i32, seed: u64) -> f32 {
    let mut h = seed
        ^ (ix as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iy as u32 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    ((h >> 40) as f32) / 16_777_216.0
}

/// Periodic bilinear value noise on a `fu x fv` lattice.
fn value_noise(u: f32, v: f32, fu: i32, fv: i32, seed: u64) -> f32 {
    let fu = fu.max(1);
    let fv = fv.max(1);
    let x = u * fu as f32;
    let y = v * fv as f32;
    let x0f = x.floor();
    let y0f = y.floor();
    let tx = x - x0f;
    let ty = y - y0f;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sy = ty * ty * (3.0 - 2.0 * ty);
    let x0 = (x0f as i32).rem_euclid(fu);
    let x1 = (x0 + 1).rem_euclid(fu);
    let y0 = (y0f as i32).rem_euclid(fv);
    let y1 = (y0 + 1).rem_euclid(fv);
    let a = lattice_hash(x0, y0, seed);
    let b = lattice_hash(x1, y0, seed);
    let c = lattice_hash(x0, y1, seed);
    let d = lattice_hash(x1, y1, seed);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    top + (bottom - top) * sy
}

/// Periodic fractal noise with `octaves` octaves.
fn fbm(u: f32, v: f32, base_u: i32, base_v: i32, octaves: u32, seed: u64) -> f32 {
    let mut sum = 0.0;
    let mut amplitude = 1.0;
    let mut norm = 0.0;
    for octave in 0..octaves {
        let fu = (base_u << octave).max(1);
        let fv = (base_v << octave).max(1);
        let octave_seed =
            seed.wrapping_add((octave as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        sum += amplitude * value_noise(u, v, fu, fv, octave_seed);
        norm += amplitude;
        amplitude *= 0.5;
    }
    sum / norm
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < f32::EPSILON {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct Sample {
    albedo: [f32; 3],
    height: f32,
    roughness: f32,
    metallic: f32,
    ao: f32,
}

fn sample_wood(u: f32, v: f32, seed: u64) -> Sample {
    let planks = 4.0_f32;
    let pv = v * planks;
    let plank = pv.floor() as i32;
    let fy = pv - pv.floor();
    let seam = smoothstep(0.0, 0.035, fy) * smoothstep(0.0, 0.035, 1.0 - fy);
    let warp = fbm(u, v, 2, 2, 3, seed ^ 0x11);
    let grain = 0.5 + 0.5 * ((u * 24.0 + warp * 5.0 + v * 8.0) * TAU).sin();
    let fine = fbm(u, v, 16, 48, 3, seed ^ 0x22);
    let streak = fbm(u, v, 2, 24, 3, seed ^ 0x33);
    let plank_tint = 0.82 + 0.28 * lattice_hash(plank, 17, seed ^ 0x44);
    let base = [0.50, 0.31, 0.17];
    let shade =
        (0.72 + 0.20 * grain + 0.10 * fine + 0.12 * streak) * plank_tint * (0.30 + 0.70 * seam);
    let albedo = [base[0] * shade, base[1] * shade, base[2] * shade];
    let height = (seam * (0.55 + 0.25 * grain + 0.12 * fine)).clamp(0.0, 1.0) + 0.02;
    let roughness =
        (0.56 + 0.18 * fine + 0.12 * (1.0 - grain) + (1.0 - seam) * 0.20).clamp(0.25, 0.95);
    Sample {
        albedo,
        height,
        roughness,
        metallic: 0.0,
        ao: 0.55 + 0.45 * height.clamp(0.0, 1.0),
    }
}

fn sample_brick(u: f32, v: f32, seed: u64) -> Sample {
    let rows = 8.0_f32;
    let cols = 4.0_f32;
    let rv = v * rows;
    let row = rv.floor() as i32;
    let fy = rv - rv.floor();
    let bx = u * cols + if row % 2 == 0 { 0.25 } else { 0.75 };
    let colf = bx.floor();
    let fx = bx - colf;
    let col = (colf as i32).rem_euclid(cols as i32);
    let edge = (fx.min(1.0 - fx) / 0.055).min(fy.min(1.0 - fy) / 0.095);
    let brick_mask = smoothstep(0.0, 1.0, edge.clamp(0.0, 1.0));
    let tint = 0.82 + 0.36 * lattice_hash(col, row, seed ^ 0x71);
    let n = fbm(u, v, 8, 8, 3, seed ^ 0x72);
    let grit = fbm(u, v, 32, 32, 2, seed ^ 0x73);
    let brick = [
        0.60 * tint * (0.82 + 0.28 * n + 0.10 * grit),
        0.23 * tint * (0.82 + 0.28 * n + 0.10 * grit),
        0.14 * tint * (0.82 + 0.28 * n + 0.10 * grit),
    ];
    let mortar = [
        0.62 * (0.80 + 0.25 * grit),
        0.59 * (0.80 + 0.25 * grit),
        0.54 * (0.80 + 0.25 * grit),
    ];
    let albedo = mix3(mortar, brick, brick_mask);
    let height = (1.0 - brick_mask) * 0.30 + brick_mask * (0.62 + 0.22 * n + 0.10 * grit);
    let roughness = 0.92 - brick_mask * (0.14 - 0.10 * n);
    Sample {
        albedo,
        height,
        roughness: roughness.clamp(0.4, 1.0),
        metallic: 0.0,
        ao: 0.55 + 0.45 * height.clamp(0.0, 1.0),
    }
}

fn sample_metal(u: f32, v: f32, seed: u64) -> Sample {
    let streak = fbm(u, v, 2, 64, 3, seed ^ 0x81);
    let streak2 = value_noise(u, v, 4, 256, seed ^ 0x82);
    let scratches = smoothstep(0.86, 1.0, value_noise(u, v, 1, 6, seed ^ 0x83)) * 0.35;
    let n = fbm(u, v, 4, 4, 3, seed ^ 0x84);
    let value = 0.54 + 0.10 * streak + 0.05 * streak2 - 0.05 * n;
    let albedo = [value * 0.95, value * 0.98, value * 1.03];
    let height = 0.5 + 0.25 * streak + 0.15 * streak2;
    let roughness = (0.24 + 0.18 * streak2 + 0.12 * scratches + 0.08 * n).clamp(0.08, 0.8);
    Sample {
        albedo,
        height: height.clamp(0.0, 1.0),
        roughness,
        metallic: 0.96 - 0.12 * scratches,
        ao: 0.88 + 0.12 * streak,
    }
}

fn sample_stove(u: f32, v: f32, seed: u64) -> Sample {
    let n = fbm(u, v, 4, 4, 4, seed ^ 0x91);
    let fine = fbm(u, v, 32, 32, 2, seed ^ 0x92);
    let rust_mask = smoothstep(0.56, 0.72, fbm(u, v, 3, 3, 3, seed ^ 0x93));
    let base = 0.085 + 0.035 * n;
    let iron = [base * 1.0, base * 0.97, base * 0.92];
    let rust = [0.38 + 0.10 * n, 0.17 + 0.06 * n, 0.07 + 0.03 * n];
    let albedo = mix3(iron, rust, rust_mask * 0.82);
    let albedo = [
        albedo[0] * (0.84 + 0.24 * fine),
        albedo[1] * (0.84 + 0.24 * fine),
        albedo[2] * (0.84 + 0.24 * fine),
    ];
    let height = (0.52 + 0.20 * n + 0.15 * fine - rust_mask * 0.10).clamp(0.0, 1.0);
    let roughness = (0.40 + 0.16 * fine + 0.26 * rust_mask).clamp(0.15, 0.95);
    Sample {
        albedo,
        height,
        roughness,
        metallic: 0.88 * (1.0 - 0.55 * rust_mask),
        ao: 0.62 + 0.38 * height,
    }
}

fn sample_surface(surface: SurfaceKind, u: f32, v: f32, seed: u64) -> Sample {
    match surface {
        SurfaceKind::Stove => sample_stove(u, v, seed),
        SurfaceKind::Wood => sample_wood(u, v, seed),
        SurfaceKind::Brick => sample_brick(u, v, seed),
        SurfaceKind::Metal => sample_metal(u, v, seed),
    }
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn render_rows<F>(size: u32, parallel: bool, f: F) -> Vec<u8>
where
    F: Fn(u32, &mut [u8]) + Sync + Send,
{
    let row_bytes = (size as usize) * 4;
    if parallel {
        let rows: Vec<Vec<u8>> = (0..size)
            .into_par_iter()
            .map(|y| {
                let mut row = vec![0u8; row_bytes];
                f(y, &mut row);
                row
            })
            .collect();
        rows.concat()
    } else {
        let mut out = vec![0u8; row_bytes * size as usize];
        for y in 0..size {
            let start = y as usize * row_bytes;
            f(y, &mut out[start..start + row_bytes]);
        }
        out
    }
}

fn normalize_normal_encode(nx: f32, ny: f32, nz: f32) -> [u8; 3] {
    let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
    [
        to_u8(nx / len * 0.5 + 0.5),
        to_u8(ny / len * 0.5 + 0.5),
        to_u8(nz / len * 0.5 + 0.5),
    ]
}

/// Downsample a level-0 RGBA8 buffer into a full mip chain. Box filtering;
/// normal maps (`renormalize == true`) are re-normalized after averaging.
pub fn generate_mips(
    level0: &[u8],
    width: u32,
    height: u32,
    renormalize: bool,
) -> Result<Vec<Vec<u8>>, AssetError> {
    let expected = (width as usize) * (height as usize) * 4;
    if level0.len() != expected {
        return Err(AssetError::InvalidTexture(format!(
            "level 0 expected {expected} bytes, got {}",
            level0.len()
        )));
    }
    let mut levels = Vec::with_capacity(mip_level_count(width, height) as usize);
    levels.push(level0.to_vec());
    let mut w = width;
    let mut h = height;
    while w > 1 || h > 1 {
        let nw = (w / 2).max(1);
        let nh = (h / 2).max(1);
        let prev = levels.last().expect("at least level 0");
        let mut next = vec![0u8; (nw as usize) * (nh as usize) * 4];
        for ty in 0..nh {
            for tx in 0..nw {
                let sx0 = (tx * 2).min(w - 1);
                let sx1 = (tx * 2 + 1).min(w - 1);
                let sy0 = (ty * 2).min(h - 1);
                let sy1 = (ty * 2 + 1).min(h - 1);
                let mut acc = [0u32; 4];
                for (sx, sy) in [(sx0, sy0), (sx1, sy0), (sx0, sy1), (sx1, sy1)] {
                    let idx = ((sy * w + sx) as usize) * 4;
                    for c in 0..4 {
                        acc[c] += u32::from(prev[idx + c]);
                    }
                }
                let dst = ((ty * nw + tx) as usize) * 4;
                if renormalize {
                    let nx = (acc[0] as f32 / 1020.0) * 2.0 - 1.0;
                    let ny = (acc[1] as f32 / 1020.0) * 2.0 - 1.0;
                    let nz = (acc[2] as f32 / 1020.0) * 2.0 - 1.0;
                    let enc = normalize_normal_encode(nx, ny, nz);
                    next[dst] = enc[0];
                    next[dst + 1] = enc[1];
                    next[dst + 2] = enc[2];
                    next[dst + 3] = 255;
                } else {
                    for c in 0..4 {
                        next[dst + c] = ((acc[c] + 2) / 4) as u8;
                    }
                }
            }
        }
        levels.push(next);
        w = nw;
        h = nh;
    }
    Ok(levels)
}

/// Generate one PBR set. `size` must be a power of two, at least 4.
pub fn generate_pbr_set(surface: SurfaceKind, size: u32, seed: u64) -> PbrSet {
    generate_pbr_set_impl(surface, size, seed, true).expect("generate_pbr_set preconditions hold")
}

fn generate_pbr_set_impl(
    surface: SurfaceKind,
    size: u32,
    seed: u64,
    parallel: bool,
) -> Result<PbrSet, AssetError> {
    if size < 4 || !size.is_power_of_two() {
        return Err(AssetError::InvalidTexture(format!(
            "texture size must be a power of two >= 4, got {size}"
        )));
    }
    let effective_seed = seed ^ surface.base_seed();
    let n = size as usize;

    // Pass 1: albedo + ORM + height field.
    let albedo = render_rows(size, parallel, |y, row| {
        let v = (y as f32 + 0.5) / size as f32;
        for x in 0..n {
            let u = (x as f32 + 0.5) / size as f32;
            let sample = sample_surface(surface, u, v, effective_seed);
            let o = x * 4;
            row[o] = to_u8(sample.albedo[0]);
            row[o + 1] = to_u8(sample.albedo[1]);
            row[o + 2] = to_u8(sample.albedo[2]);
            row[o + 3] = 255;
        }
    });
    let orm = render_rows(size, parallel, |y, row| {
        let v = (y as f32 + 0.5) / size as f32;
        for x in 0..n {
            let u = (x as f32 + 0.5) / size as f32;
            let sample = sample_surface(surface, u, v, effective_seed);
            let o = x * 4;
            row[o] = to_u8(sample.ao);
            row[o + 1] = to_u8(sample.roughness);
            row[o + 2] = to_u8(sample.metallic);
            row[o + 3] = 255;
        }
    });
    let height = render_rows(size, parallel, |y, row| {
        let v = (y as f32 + 0.5) / size as f32;
        for x in 0..n {
            let u = (x as f32 + 0.5) / size as f32;
            let sample = sample_surface(surface, u, v, effective_seed);
            let o = x * 4;
            let h = to_u8(sample.height);
            row[o] = h;
            row[o + 1] = h;
            row[o + 2] = h;
            row[o + 3] = 255;
        }
    });

    // Pass 2: tangent-space normal map from the height field (wrapped neighbors).
    // The multiplier keeps per-texel slopes gentle (roughly <= 30 degrees) so
    // averaged mip levels do not bias the surface normal away from +Z.
    let strength = surface.normal_strength() * 1.4;
    let normal = render_rows(size, parallel, |y, row| {
        let yu = (y + size - 1) % size;
        let yd = (y + 1) % size;
        for x in 0..n {
            let xl = (x + size as usize - 1) % n;
            let xr = (x + 1) % n;
            let h_l = height[(y as usize * n + xl) * 4] as f32 / 255.0;
            let h_r = height[(y as usize * n + xr) * 4] as f32 / 255.0;
            let h_u = height[(yu as usize * n + x) * 4] as f32 / 255.0;
            let h_d = height[(yd as usize * n + x) * 4] as f32 / 255.0;
            let dx = ((h_r - h_l) * 0.5 * strength).clamp(-0.85, 0.85);
            let dy = ((h_d - h_u) * 0.5 * strength).clamp(-0.85, 0.85);
            let enc = normalize_normal_encode(-dx, -dy, 1.0);
            let o = x * 4;
            row[o] = enc[0];
            row[o + 1] = enc[1];
            row[o + 2] = enc[2];
            row[o + 3] = 255;
        }
    });

    let albedo_levels = generate_mips(&albedo, size, size, false)?;
    let normal_levels = generate_mips(&normal, size, size, true)?;
    let orm_levels = generate_mips(&orm, size, size, false)?;

    Ok(PbrSet {
        surface,
        size,
        seed,
        albedo: TextureData::new(size, size, true, albedo_levels)?,
        normal: TextureData::new(size, size, false, normal_levels)?,
        orm: TextureData::new(size, size, false, orm_levels)?,
    })
}

/// Serial-mode generation used by determinism tests to compare against rayon.
pub fn generate_pbr_set_serial(
    surface: SurfaceKind,
    size: u32,
    seed: u64,
) -> Result<PbrSet, AssetError> {
    generate_pbr_set_impl(surface, size, seed, false)
}

/// Encode and write a PBR set as KTX2 files into `out_dir` with explicit
/// compression options (Zstd on/off, Zstd level, writer, extra metadata).
/// Returns `(albedo_path, normal_path, orm_path)`.
pub fn write_pbr_files_with_options(
    set: &PbrSet,
    out_dir: &std::path::Path,
    options: &ktx2::Ktx2EncodeOptions,
) -> Result<[std::path::PathBuf; 3], AssetError> {
    std::fs::create_dir_all(out_dir).map_err(|source| AssetError::Io {
        path: out_dir.display().to_string(),
        source,
    })?;
    let mut paths = Vec::with_capacity(3);
    for (suffix, texture) in [
        ("albedo", &set.albedo),
        ("normal", &set.normal),
        ("orm", &set.orm),
    ] {
        let mut kvd = options.kvd.clone();
        for (key, value) in [
            ("mhqs:surface", set.surface.as_str().to_string()),
            ("mhqs:seed", set.seed.to_string()),
            ("mhqs:map", suffix.to_string()),
        ] {
            if !kvd.iter().any(|(existing, _)| existing == key) {
                kvd.push((key.to_string(), value));
            }
        }
        let mut level_options = options.clone();
        level_options.kvd = kvd;
        let bytes = ktx2::encode_ktx2(texture, &level_options)?;
        let path = out_dir.join(format!("{}_{}.ktx2", set.surface.as_str(), suffix));
        std::fs::write(&path, bytes).map_err(|source| AssetError::Io {
            path: path.display().to_string(),
            source,
        })?;
        paths.push(path);
    }
    let [a, b, c] = [paths[0].clone(), paths[1].clone(), paths[2].clone()];
    Ok([a, b, c])
}

/// Encode and write a PBR set as KTX2 files into `out_dir`.
/// Returns `(albedo_path, normal_path, orm_path)`.
pub fn write_pbr_files(
    set: &PbrSet,
    out_dir: &std::path::Path,
    zstd_supercompress: bool,
) -> Result<[std::path::PathBuf; 3], AssetError> {
    write_pbr_files_with_options(
        set,
        out_dir,
        &ktx2::Ktx2EncodeOptions {
            writer: "mhqs-asset-baker".to_string(),
            zstd_supercompress,
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::sha256_hex;

    #[test]
    fn texture_bytes_deterministic_serial_vs_parallel() {
        for surface in SurfaceKind::ALL {
            let parallel = generate_pbr_set(surface, 64, 42);
            let serial = generate_pbr_set_serial(surface, 64, 42).unwrap();
            assert_eq!(parallel, serial, "serial/parallel mismatch for {surface:?}");
            let again = generate_pbr_set(surface, 64, 42);
            assert_eq!(
                sha256_hex(&parallel.albedo.levels[0]),
                sha256_hex(&again.albedo.levels[0])
            );
            assert_eq!(parallel.albedo.levels.len(), 7);
            assert_eq!(parallel.albedo.levels[6].len(), 4);
        }
    }

    #[test]
    fn different_seeds_produce_different_textures() {
        let a = generate_pbr_set(SurfaceKind::Wood, 32, 1);
        let b = generate_pbr_set(SurfaceKind::Wood, 32, 2);
        assert_ne!(a.albedo.levels[0], b.albedo.levels[0]);
    }

    #[test]
    fn textures_are_non_trivial_and_plausible() {
        for surface in SurfaceKind::ALL {
            let set = generate_pbr_set(surface, 64, 42);
            let albedo = &set.albedo.levels[0];
            let normal = &set.normal.levels[0];
            let orm = &set.orm.levels[0];
            let min = albedo.iter().copied().min().unwrap();
            let max = albedo.iter().copied().max().unwrap();
            assert!(max > min, "{surface:?} albedo is flat");
            // Normals should mostly point outward (blue channel dominant).
            let avg_b: u32 = normal.chunks_exact(4).map(|p| u32::from(p[2])).sum::<u32>()
                / (normal.len() / 4) as u32;
            assert!(avg_b > 180, "{surface:?} normal map avg blue = {avg_b}");
            // ORM alpha is 255; metal surfaces have high metallic, wood/brick low.
            assert!(orm.chunks_exact(4).all(|p| p[3] == 255));
            let avg_metal: f32 = orm
                .chunks_exact(4)
                .map(|p| p[2] as f32 / 255.0)
                .sum::<f32>()
                / (orm.len() / 4) as f32;
            if matches!(surface, SurfaceKind::Wood | SurfaceKind::Brick) {
                assert!(avg_metal < 0.05, "{surface:?} should be non-metallic");
            } else {
                assert!(avg_metal > 0.4, "{surface:?} should be metallic");
            }
        }
    }

    #[test]
    fn invalid_size_is_rejected() {
        assert!(generate_pbr_set_serial(SurfaceKind::Metal, 30, 1).is_err());
        assert!(generate_pbr_set_serial(SurfaceKind::Metal, 2, 1).is_err());
    }

    #[test]
    fn pbr_files_switch_zstd_and_quality_levels() {
        let dir = std::env::temp_dir().join(format!("mhqs-texture-options-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let set = generate_pbr_set(SurfaceKind::Brick, 32, 42);
        let raw_dir = dir.join("raw");
        let compressed_dir = dir.join("zstd9");
        let raw_paths = write_pbr_files_with_options(
            &set,
            &raw_dir,
            &ktx2::Ktx2EncodeOptions {
                zstd_supercompress: false,
                ..Default::default()
            },
        )
        .unwrap();
        let compressed_paths = write_pbr_files_with_options(
            &set,
            &compressed_dir,
            &ktx2::Ktx2EncodeOptions {
                zstd_supercompress: true,
                zstd_level: 9,
                ..Default::default()
            },
        )
        .unwrap();
        let expected = [&set.albedo, &set.normal, &set.orm];
        let mut total_raw = 0usize;
        let mut total_compressed = 0usize;
        for (i, (raw_path, compressed_path)) in raw_paths.iter().zip(&compressed_paths).enumerate()
        {
            let raw_bytes = std::fs::read(raw_path).unwrap();
            let compressed_bytes = std::fs::read(compressed_path).unwrap();
            total_raw += raw_bytes.len();
            total_compressed += compressed_bytes.len();
            let raw_reader = ::ktx2::Reader::new(raw_bytes.as_slice()).unwrap();
            let compressed_reader = ::ktx2::Reader::new(compressed_bytes.as_slice()).unwrap();
            assert_eq!(
                raw_reader
                    .header()
                    .supercompression_scheme
                    .map(|scheme| scheme.value())
                    .unwrap_or(0),
                0
            );
            assert_eq!(
                compressed_reader
                    .header()
                    .supercompression_scheme
                    .unwrap()
                    .value(),
                2
            );
            assert!(compressed_reader
                .key_value_data()
                .any(|(k, v)| k == "mhqs:zstd_level" && v == b"9"));
            assert!(compressed_reader
                .key_value_data()
                .any(|(k, v)| k == "mhqs:surface" && v == b"brick"));
            let raw_decoded = ktx2::decode_ktx2(&raw_bytes).unwrap();
            let compressed_decoded = ktx2::decode_ktx2(&compressed_bytes).unwrap();
            assert_eq!(raw_decoded.levels, expected[i].levels);
            assert_eq!(compressed_decoded.levels, expected[i].levels);
        }
        assert!(
            total_compressed < total_raw,
            "zstd output should be smaller: raw={total_raw} compressed={total_compressed}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
