// SPDX-License-Identifier: Apache-2.0
//! Builds renderer resources from the map, official KTX2 PBR materials and the
//! chef skeleton, and composes per-frame draw lists from the simulation state.

use std::collections::BTreeMap;

use glam::{Mat4, Quat, Vec3};
use mhqs_asset::{encode_ktx2, generate_mips, AssetLibrary, Ktx2EncodeOptions, TextureData};
use mhqs_game::{
    station_size, station_top, IngredientKind, KitchenSim, StationState, TABLE_HEIGHT,
    TABLE_TOP_RADIUS,
};
use mhqs_render::renderer::{DrawCall, MaterialHandle, MaterialTextures, MeshHandle, PointLight};
use mhqs_render::{MeshData, Renderer};
use mhqs_scene::MapDefinition;

use crate::ClientError;

const UNIT_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// Material keys used by the scene builder.
pub mod mat {
    pub const STOVE: &str = "stove";
    pub const WOOD: &str = "wood";
    pub const BRICK: &str = "brick";
    pub const METAL: &str = "metal";
    pub const CLOTH: &str = "cloth";
    pub const SKIN: &str = "skin";
    pub const GOLD: &str = "gold";
    pub const VEG: &str = "veg";
    pub const WHITE: &str = "white";
    pub const GLOW: &str = "glow";
}

struct CharPart {
    bone: usize,
    material: &'static str,
    mesh: MeshHandle,
}

pub struct RenderScene {
    materials: BTreeMap<String, MaterialHandle>,
    static_draws: Vec<DrawCall>,
    unit_box: MeshHandle,
    unit_cylinder: MeshHandle,
    unit_sphere: MeshHandle,
    char_parts: Vec<CharPart>,
    pub lantern_lights: Vec<PointLight>,
    skeleton: mhqs_animation::Skeleton,
}

type SolidKtx2 = (Vec<u8>, Vec<u8>, Vec<u8>);

fn solid_ktx2_three() -> Result<SolidKtx2, ClientError> {
    let size = 4u32;
    let albedo_base = vec![255u8; (size * size * 4) as usize];
    let mut normal_base = Vec::with_capacity((size * size * 4) as usize);
    let mut orm_base = Vec::with_capacity((size * size * 4) as usize);
    for _ in 0..(size * size) {
        normal_base.extend_from_slice(&[128, 128, 255, 255]);
        orm_base.extend_from_slice(&[255, 200, 0, 255]);
    }
    let make = |base: &[u8], srgb: bool, renormalize: bool| -> Result<Vec<u8>, ClientError> {
        let levels = generate_mips(base, size, size, renormalize)?;
        let tex = TextureData::new(size, size, srgb, levels)?;
        Ok(encode_ktx2(
            &tex,
            &Ktx2EncodeOptions {
                writer: "mhqs-client/solid".into(),
                zstd_supercompress: false,
                zstd_level: 3,
                kvd: Vec::new(),
            },
        )?)
    };
    Ok((
        make(&albedo_base, true, false)?,
        make(&normal_base, false, true)?,
        make(&orm_base, false, false)?,
    ))
}

impl RenderScene {
    pub fn new(
        renderer: &mut Renderer,
        assets: &AssetLibrary,
        map: &MapDefinition,
    ) -> Result<Self, ClientError> {
        let read = |id: &str| -> Result<Vec<u8>, ClientError> {
            assets
                .manifest()
                .read_approved(assets.root(), id)
                .map_err(ClientError::from)
        };

        let mut materials = BTreeMap::new();
        // Four procedural PBR sets from official KTX2 assets.
        for (name, surface) in [
            (mat::STOVE, "stove"),
            (mat::WOOD, "wood"),
            (mat::BRICK, "brick"),
            (mat::METAL, "metal"),
        ] {
            let albedo = read(&format!("tex.{surface}.albedo"))?;
            let normal = read(&format!("tex.{surface}.normal"))?;
            let orm = read(&format!("tex.{surface}.orm"))?;
            let desc = MaterialTextures::from_ktx2(
                &albedo,
                &normal,
                &orm,
                [1.0, 1.0, 1.0, 1.0],
                1.0,
                1.0,
                1.0,
                0.0,
            )?;
            materials.insert(name.to_string(), renderer.create_material(&desc));
        }
        // Flat tinted materials derived from one tiny generated solid set.
        let (solid_albedo, solid_normal, solid_orm) = solid_ktx2_three()?;
        for (name, color, roughness, emissive) in [
            (mat::CLOTH, [0.62, 0.14, 0.11, 1.0], 0.85, 0.0),
            (mat::SKIN, [0.86, 0.66, 0.52, 1.0], 0.8, 0.0),
            (mat::GOLD, [0.88, 0.62, 0.22, 1.0], 0.5, 0.0),
            (mat::VEG, [0.32, 0.58, 0.24, 1.0], 0.8, 0.0),
            (mat::WHITE, [0.93, 0.90, 0.83, 1.0], 0.6, 0.0),
            (mat::GLOW, [1.0, 0.62, 0.28, 1.0], 0.5, 2.2),
        ] {
            let desc = MaterialTextures::from_ktx2(
                &solid_albedo,
                &solid_normal,
                &solid_orm,
                color,
                roughness,
                1.0,
                1.0,
                emissive,
            )?;
            materials.insert(name.to_string(), renderer.create_material(&desc));
        }

        let unit_box = renderer.create_mesh(&MeshData::box_mesh(Vec3::ONE, 1.0, UNIT_COLOR));
        let unit_cylinder =
            renderer.create_mesh(&MeshData::cylinder(0.5, 0.5, 1.0, 20, 1.0, UNIT_COLOR));
        let unit_sphere = renderer.create_mesh(&MeshData::sphere(0.5, 10, 16, 1.0, UNIT_COLOR));

        // --- Static architecture & furniture, merged per material. ---
        let mut wood = MeshData::new();
        let mut brick = MeshData::new();
        let mut stove = MeshData::new();
        let mut metal = MeshData::new();
        let mut cloth = MeshData::new();
        let mut veg = MeshData::new();
        let mut white = MeshData::new();
        let mut glow = MeshData::new();
        let mut lantern_lights = Vec::new();

        let min = map.room.min_vec();
        let max = map.room.max_vec();
        let room_h = max.y - min.y;

        // Floor (wood planks) and brick walls facing inward.
        wood.append_transformed(
            &MeshData::floor_rect(min.x, min.z, max.x, max.z, 0.0, 0.5, UNIT_COLOR),
            &Mat4::IDENTITY,
        );
        brick.append_transformed(
            &MeshData::wall(
                Vec3::new(min.x, 0.0, min.z),
                Vec3::new(max.x, 0.0, min.z),
                room_h,
                0.45,
                UNIT_COLOR,
            ),
            &Mat4::IDENTITY,
        );
        brick.append_transformed(
            &MeshData::wall(
                Vec3::new(max.x, 0.0, max.z),
                Vec3::new(min.x, 0.0, max.z),
                room_h,
                0.45,
                UNIT_COLOR,
            ),
            &Mat4::IDENTITY,
        );
        brick.append_transformed(
            &MeshData::wall(
                Vec3::new(min.x, 0.0, max.z),
                Vec3::new(min.x, 0.0, min.z),
                room_h,
                0.45,
                UNIT_COLOR,
            ),
            &Mat4::IDENTITY,
        );
        brick.append_transformed(
            &MeshData::wall(
                Vec3::new(max.x, 0.0, min.z),
                Vec3::new(max.x, 0.0, max.z),
                room_h,
                0.45,
                UNIT_COLOR,
            ),
            &Mat4::IDENTITY,
        );

        // Workstations.
        for station in &map.workstations {
            let pos = Vec3::from_array(station.position);
            let size = station_size(&station.kind);
            let top = station_top(&station.kind);
            match station.kind.as_str() {
                "pantry" => {
                    let body = MeshData::box_mesh(Vec3::new(size.x, 1.05, size.z), 0.7, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(pos + Vec3::new(0.0, 0.525, 0.0)));
                    wood.append_transformed(&body, &Mat4::IDENTITY);
                    let back = MeshData::box_mesh(Vec3::new(size.x, 1.1, 0.1), 0.7, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(pos + Vec3::new(0.0, 1.6, -0.3)));
                    wood.append_transformed(&back, &Mat4::IDENTITY);
                    let shelf = MeshData::box_mesh(Vec3::new(size.x, 0.08, 0.45), 0.7, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(pos + Vec3::new(0.0, 1.5, -0.1)));
                    wood.append_transformed(&shelf, &Mat4::IDENTITY);
                    // Crates and jars on the pantry shelves.
                    let crates: [(f32, f32, [f32; 3]); 3] = [
                        (-0.7, -0.1, [0.4, 0.3, 0.3]),
                        (-0.15, -0.1, [0.32, 0.32, 0.32]),
                        (0.5, -0.1, [0.36, 0.26, 0.3]),
                    ];
                    for (i, &(x, z, dims)) in crates.iter().enumerate() {
                        let crate_box = MeshData::box_mesh(Vec3::from_array(dims), 1.0, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(pos + Vec3::new(x, 1.66, z)));
                        if i % 2 == 0 {
                            wood.append_transformed(&crate_box, &Mat4::IDENTITY);
                        } else {
                            metal.append_transformed(&crate_box, &Mat4::IDENTITY);
                        }
                    }
                }
                "prep_table" => {
                    let body =
                        MeshData::box_mesh(Vec3::new(size.x, top - 0.06, size.z), 0.8, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(
                                pos + Vec3::new(0.0, (top - 0.06) * 0.5, 0.0),
                            ));
                    wood.append_transformed(&body, &Mat4::IDENTITY);
                    let board = MeshData::box_mesh(Vec3::new(0.9, 0.05, 0.55), 1.0, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(
                            pos + Vec3::new(0.0, top + 0.025, 0.0),
                        ));
                    metal.append_transformed(&board, &Mat4::IDENTITY);
                }
                "stove" => {
                    let body =
                        MeshData::box_mesh(Vec3::new(size.x, top - 0.06, size.z), 0.6, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(
                                pos + Vec3::new(0.0, (top - 0.06) * 0.5, 0.0),
                            ));
                    stove.append_transformed(&body, &Mat4::IDENTITY);
                    let plate = MeshData::box_mesh(
                        Vec3::new(size.x + 0.06, 0.07, size.z + 0.06),
                        0.8,
                        UNIT_COLOR,
                    )
                    .transformed(&Mat4::from_translation(pos + Vec3::new(0.0, top, 0.0)));
                    metal.append_transformed(&plate, &Mat4::IDENTITY);
                    let ring = MeshData::cylinder(0.42, 0.46, 0.07, 24, 1.0, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(
                            pos + Vec3::new(0.0, top + 0.04, 0.0),
                        ));
                    metal.append_transformed(&ring, &Mat4::IDENTITY);
                    let chimney = MeshData::box_mesh(
                        Vec3::new(0.8, room_h - top - 0.2, 0.6),
                        0.5,
                        UNIT_COLOR,
                    )
                    .transformed(&Mat4::from_translation(
                        pos + Vec3::new(0.0, top + (room_h - top) * 0.5, -0.25),
                    ));
                    stove.append_transformed(&chimney, &Mat4::IDENTITY);
                }
                "serving_counter" => {
                    let body =
                        MeshData::box_mesh(Vec3::new(size.x, top - 0.06, size.z), 0.8, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(
                                pos + Vec3::new(0.0, (top - 0.06) * 0.5, 0.0),
                            ));
                    wood.append_transformed(&body, &Mat4::IDENTITY);
                    let top_slab = MeshData::box_mesh(
                        Vec3::new(size.x + 0.08, 0.07, size.z + 0.08),
                        0.8,
                        UNIT_COLOR,
                    )
                    .transformed(&Mat4::from_translation(pos + Vec3::new(0.0, top, 0.0)));
                    metal.append_transformed(&top_slab, &Mat4::IDENTITY);
                }
                _ => {}
            }
        }

        // Banquet tables and stools.
        for table in &map.banquet_tables {
            let center = Vec3::from_array(table.position);
            let top_mesh =
                MeshData::cylinder(TABLE_TOP_RADIUS, TABLE_TOP_RADIUS, 0.1, 32, 0.6, UNIT_COLOR)
                    .transformed(&Mat4::from_translation(
                        center + Vec3::new(0.0, TABLE_HEIGHT - 0.1, 0.0),
                    ));
            wood.append_transformed(&top_mesh, &Mat4::IDENTITY);
            let base = MeshData::cylinder(0.3, 0.45, TABLE_HEIGHT - 0.1, 20, 1.0, UNIT_COLOR)
                .transformed(&Mat4::from_translation(center + Vec3::new(0.0, 0.0, 0.0)));
            wood.append_transformed(&base, &Mat4::IDENTITY);
            // Lazy-susan and centerpiece.
            let lazy = MeshData::cylinder(0.55, 0.55, 0.04, 24, 1.0, UNIT_COLOR).transformed(
                &Mat4::from_translation(center + Vec3::new(0.0, TABLE_HEIGHT + 0.02, 0.0)),
            );
            white.append_transformed(&lazy, &Mat4::IDENTITY);
            let vase = MeshData::cylinder(0.12, 0.07, 0.28, 16, 1.0, UNIT_COLOR).transformed(
                &Mat4::from_translation(center + Vec3::new(0.0, TABLE_HEIGHT + 0.04, 0.0)),
            );
            glow.append_transformed(&vase, &Mat4::IDENTITY);
            for seat in &table.seats {
                let sp = Vec3::from_array(seat.position);
                let stool_seat = MeshData::cylinder(0.24, 0.24, 0.06, 20, 1.0, UNIT_COLOR)
                    .transformed(&Mat4::from_translation(
                        sp + Vec3::new(0.0, mhqs_game::SEAT_HEIGHT - 0.06, 0.0),
                    ));
                wood.append_transformed(&stool_seat, &Mat4::IDENTITY);
                let stool_leg = MeshData::cylinder(
                    0.06,
                    0.06,
                    mhqs_game::SEAT_HEIGHT - 0.06,
                    10,
                    1.0,
                    UNIT_COLOR,
                )
                .transformed(&Mat4::from_translation(sp + Vec3::new(0.0, 0.0, 0.0)));
                metal.append_transformed(&stool_leg, &Mat4::IDENTITY);
            }
        }

        // Props: lanterns, shelves, plants, banners.
        for prop in &map.props {
            let p = Vec3::from_array(prop.position);
            let s = prop.scale.max(0.2);
            match prop.kind.as_str() {
                "lantern" => {
                    let body =
                        MeshData::cylinder(0.24 * s, 0.20 * s, 0.46 * s, 16, 1.0, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(
                                p - Vec3::new(0.0, 0.75 * s, 0.0),
                            ));
                    glow.append_transformed(&body, &Mat4::IDENTITY);
                    let cap = MeshData::cylinder(0.14 * s, 0.14 * s, 0.07 * s, 12, 1.0, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(p - Vec3::new(0.0, 0.28 * s, 0.0)));
                    metal.append_transformed(&cap, &Mat4::IDENTITY);
                    let cord = MeshData::box_mesh(Vec3::new(0.03, 0.5, 0.03), 1.0, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(p - Vec3::new(0.0, 0.12, 0.0)));
                    metal.append_transformed(&cord, &Mat4::IDENTITY);
                    let center = p - Vec3::new(0.0, 0.75 * s, 0.0);
                    lantern_lights.push(PointLight {
                        position: center,
                        color: Vec3::new(1.0, 0.58, 0.28),
                        intensity: 9.0 * s,
                        radius: 6.5 * s,
                    });
                }
                "shelf" => {
                    let frame = MeshData::box_mesh(Vec3::new(1.2, 1.9, 0.36), 0.8, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(p + Vec3::new(0.0, 0.95, 0.0)));
                    wood.append_transformed(&frame, &Mat4::IDENTITY);
                    for level in 0..3 {
                        let shelf = MeshData::box_mesh(Vec3::new(1.3, 0.06, 0.44), 0.8, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(
                                p + Vec3::new(0.0, 0.5 + level as f32 * 0.55, 0.0),
                            ));
                        metal.append_transformed(&shelf, &Mat4::IDENTITY);
                    }
                }
                "plant" => {
                    let pot = MeshData::cylinder(0.22 * s, 0.3 * s, 0.42 * s, 16, 1.0, UNIT_COLOR)
                        .transformed(&Mat4::from_translation(p));
                    metal.append_transformed(&pot, &Mat4::IDENTITY);
                    for (offset, scale) in [
                        (Vec3::new(0.0, 0.85, 0.0), 0.72),
                        (Vec3::new(0.22, 1.05, 0.08), 0.52),
                        (Vec3::new(-0.2, 1.0, -0.12), 0.48),
                    ] {
                        let leaves = MeshData::sphere(0.5 * scale * s, 8, 12, 1.0, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(p + offset * s));
                        veg.append_transformed(&leaves, &Mat4::IDENTITY);
                    }
                }
                "banner" => {
                    let cloth_mesh =
                        MeshData::box_mesh(Vec3::new(1.6 * s, 1.3 * s, 0.05), 1.0, UNIT_COLOR)
                            .transformed(&Mat4::from_translation(p));
                    cloth.append_transformed(&cloth_mesh, &Mat4::IDENTITY);
                    for side in [-1.0f32, 1.0] {
                        let pole =
                            MeshData::box_mesh(Vec3::new(0.06, 1.7 * s, 0.06), 1.0, UNIT_COLOR)
                                .transformed(&Mat4::from_translation(
                                    p + Vec3::new(side * 0.82 * s, 0.0, 0.05),
                                ));
                        metal.append_transformed(&pole, &Mat4::IDENTITY);
                    }
                }
                _ => {}
            }
        }

        let mut static_draws = Vec::new();
        for (name, mesh) in [
            (mat::WOOD, &wood),
            (mat::BRICK, &brick),
            (mat::STOVE, &stove),
            (mat::METAL, &metal),
            (mat::CLOTH, &cloth),
            (mat::VEG, &veg),
            (mat::WHITE, &white),
            (mat::GLOW, &glow),
        ] {
            if mesh.is_empty() {
                continue;
            }
            let handle = renderer.create_mesh(mesh);
            static_draws.push(DrawCall {
                mesh: handle,
                material: materials[name],
                transform: Mat4::IDENTITY,
                cast_shadow: name != mat::GLOW,
            });
        }

        // --- Chef character: rigid parts skinned to the 12-bone skeleton. ---
        let skeleton = mhqs_animation::Skeleton::humanoid();
        let mut char_parts = Vec::new();
        let mut add_part =
            |bone: &str, mesh: MeshData, material: &'static str, renderer: &mut Renderer| {
                if let Some(index) = skeleton.bone_index(bone) {
                    let handle = renderer.create_mesh(&mesh);
                    char_parts.push(CharPart {
                        bone: index,
                        material,
                        mesh: handle,
                    });
                }
            };
        let bx = |size: Vec3, center: Vec3| {
            MeshData::box_mesh(size, 1.0, UNIT_COLOR).transformed(&Mat4::from_translation(center))
        };
        add_part(
            "hips",
            bx(Vec3::new(0.36, 0.24, 0.24), Vec3::new(0.0, 0.95, 0.0)),
            mat::CLOTH,
            renderer,
        );
        add_part(
            "spine",
            bx(Vec3::new(0.42, 0.52, 0.26), Vec3::new(0.0, 1.25, 0.0)),
            mat::CLOTH,
            renderer,
        );
        add_part(
            "spine",
            bx(Vec3::new(0.30, 0.44, 0.02), Vec3::new(0.0, 1.16, -0.14)),
            mat::WHITE,
            renderer,
        );
        add_part(
            "head",
            bx(Vec3::new(0.26, 0.28, 0.26), Vec3::new(0.0, 1.64, 0.0)),
            mat::SKIN,
            renderer,
        );
        add_part(
            "head",
            bx(Vec3::new(0.32, 0.18, 0.32), Vec3::new(0.0, 1.87, 0.0)),
            mat::WHITE,
            renderer,
        );
        for (bone, side) in [("upper_arm_l", -1.0f32), ("upper_arm_r", 1.0)] {
            add_part(
                bone,
                bx(
                    Vec3::new(0.14, 0.34, 0.16),
                    Vec3::new(side * 0.26, 1.30, 0.0),
                ),
                mat::SKIN,
                renderer,
            );
        }
        for (bone, side) in [("lower_arm_l", -1.0f32), ("lower_arm_r", 1.0)] {
            add_part(
                bone,
                bx(
                    Vec3::new(0.11, 0.32, 0.13),
                    Vec3::new(side * 0.26, 1.00, 0.0),
                ),
                mat::SKIN,
                renderer,
            );
        }
        for (bone, side) in [("upper_leg_l", -1.0f32), ("upper_leg_r", 1.0)] {
            add_part(
                bone,
                bx(
                    Vec3::new(0.16, 0.48, 0.18),
                    Vec3::new(side * 0.13, 0.70, 0.0),
                ),
                mat::CLOTH,
                renderer,
            );
        }
        for (bone, side) in [("lower_leg_l", -1.0f32), ("lower_leg_r", 1.0)] {
            add_part(
                bone,
                bx(
                    Vec3::new(0.14, 0.46, 0.17),
                    Vec3::new(side * 0.13, 0.25, 0.0),
                ),
                mat::WHITE,
                renderer,
            );
        }

        Ok(Self {
            materials,
            static_draws,
            unit_box,
            unit_cylinder,
            unit_sphere,
            char_parts,
            lantern_lights,
            skeleton,
        })
    }

    pub fn skeleton(&self) -> &mhqs_animation::Skeleton {
        &self.skeleton
    }

    pub fn material(&self, name: &str) -> MaterialHandle {
        self.materials[name]
    }

    /// Compose all draws for this frame: static geometry, character, station
    /// contents, plated dishes and the carried dish/plate.
    pub fn build_draws(
        &self,
        sim: &KitchenSim,
        skin_matrices: &[Mat4],
        time_s: f32,
        show_character: bool,
    ) -> Vec<DrawCall> {
        let mut draws = self.static_draws.clone();
        let box_m = self.unit_box;
        let cyl_m = self.unit_cylinder;
        let sph_m = self.unit_sphere;

        // --- Chef character. ---
        let player = sim.player.position;
        let yaw = sim.player.yaw;
        let root = Mat4::from_rotation_translation(Quat::from_rotation_y(yaw), player);
        if show_character {
            // First-person hides the chef's own body to avoid self-occlusion.
            for part in &self.char_parts {
                let skin = skin_matrices
                    .get(part.bone)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY);
                draws.push(DrawCall {
                    mesh: part.mesh,
                    material: self.materials[part.material],
                    transform: root * skin,
                    cast_shadow: true,
                });
            }
        }

        // --- Station contents. ---
        for station in &sim.map.workstations {
            let pos = Vec3::from_array(station.position);
            let top = station_top(&station.kind);
            match (station.kind.as_str(), sim.stations.get(&station.id)) {
                (
                    "prep_table",
                    Some(StationState::Prep {
                        item: Some(item), ..
                    }),
                ) => {
                    let count = item.ingredients.len().max(1);
                    for (i, kind) in item.ingredients.iter().enumerate() {
                        let x = -0.3 + 0.3 * i as f32;
                        let center = pos + Vec3::new(x, top + 0.09, 0.02);
                        let color = kind.tint();
                        draws.push(DrawCall {
                            mesh: if item.chopped { sph_m } else { box_m },
                            material: self.tinted_material(color, kind.is_seasoning()),
                            transform: Mat4::from_translation(center)
                                * Mat4::from_scale(if item.chopped {
                                    Vec3::new(0.13, 0.09, 0.13)
                                } else {
                                    Vec3::new(0.16, 0.12, 0.16)
                                }),
                            cast_shadow: true,
                        });
                    }
                    let _ = count;
                }
                (
                    "stove",
                    Some(StationState::Stove {
                        item: Some(item),
                        progress,
                    }),
                ) => {
                    // Wok and contents; glow grows while cooking.
                    let wok_center = pos + Vec3::new(0.0, top + 0.10, 0.0);
                    draws.push(DrawCall {
                        mesh: cyl_m,
                        material: self.materials[mat::METAL],
                        transform: Mat4::from_translation(pos + Vec3::new(0.0, top + 0.06, 0.0))
                            * Mat4::from_scale(Vec3::new(0.72, 0.06, 0.72)),
                        cast_shadow: true,
                    });
                    for (i, kind) in item.ingredients.iter().enumerate() {
                        let angle = i as f32 * 2.1;
                        let c =
                            wok_center + Vec3::new(angle.cos() * 0.14, 0.02, angle.sin() * 0.14);
                        draws.push(DrawCall {
                            mesh: sph_m,
                            material: self.tinted_material(kind.tint(), kind.is_seasoning()),
                            transform: Mat4::from_translation(c)
                                * Mat4::from_scale(Vec3::splat(0.13)),
                            cast_shadow: true,
                        });
                    }
                    if !item.cooked {
                        let heat =
                            (*progress as f32 / mhqs_game::COOK_TICKS as f32).clamp(0.0, 1.0);
                        let flicker = 0.85 + 0.15 * (time_s * 9.0).sin();
                        draws.push(DrawCall {
                            mesh: sph_m,
                            material: self.materials[mat::GLOW],
                            transform: Mat4::from_translation(
                                wok_center + Vec3::new(0.0, -0.02, 0.0),
                            ) * Mat4::from_scale(Vec3::new(
                                0.5 + 0.2 * heat,
                                0.10,
                                0.5 + 0.2 * heat,
                            )),
                            cast_shadow: false,
                        });
                        let _ = flicker;
                    }
                }
                ("serving_counter", _) => {
                    // A stack of clean plates on the pass.
                    for i in 0..3 {
                        draws.push(DrawCall {
                            mesh: cyl_m,
                            material: self.materials[mat::WHITE],
                            transform: Mat4::from_translation(
                                pos + Vec3::new(0.0, top + 0.05, -0.8 + i as f32 * 0.5),
                            ) * Mat4::from_scale(Vec3::new(0.34, 0.03, 0.34)),
                            cast_shadow: false,
                        });
                    }
                }
                _ => {}
            }
        }

        // --- Plated dishes on banquet tables. ---
        for (table_id, dish) in &sim.table_dishes {
            let Some(table) = sim.map.table(table_id) else {
                continue;
            };
            let center = Vec3::from_array(table.position);
            let index = sim
                .table_dishes
                .iter()
                .position(|(id, _)| id == table_id)
                .unwrap_or(0);
            let angle = index as f32 * 1.3;
            let plate_pos =
                center + Vec3::new(angle.cos() * 0.72, TABLE_HEIGHT + 0.06, angle.sin() * 0.72);
            draws.push(DrawCall {
                mesh: cyl_m,
                material: self.materials[mat::WHITE],
                transform: Mat4::from_translation(plate_pos - Vec3::new(0.0, 0.015, 0.0))
                    * Mat4::from_scale(Vec3::new(0.42, 0.03, 0.42)),
                cast_shadow: true,
            });
            for (i, kind) in dish.recipe.ingredients.iter().enumerate() {
                let a = i as f32 * 1.7 + 0.4;
                let c = plate_pos + Vec3::new(a.cos() * 0.11, 0.07, a.sin() * 0.11);
                draws.push(DrawCall {
                    mesh: sph_m,
                    material: self.tinted_material(kind.tint(), kind.is_seasoning()),
                    transform: Mat4::from_translation(c) * Mat4::from_scale(Vec3::splat(0.15)),
                    cast_shadow: true,
                });
            }
        }

        // --- Carried ingredients / dish in the chef's hands. ---
        let forward = Vec3::new(-yaw.sin(), 0.0, -yaw.cos());
        let hands = player + Vec3::new(0.0, 1.08, 0.0) + forward * 0.34;
        if let Some(dish) = &sim.player.carried_dish {
            draws.push(DrawCall {
                mesh: cyl_m,
                material: self.materials[mat::WHITE],
                transform: Mat4::from_translation(hands - Vec3::new(0.0, 0.02, 0.0))
                    * Mat4::from_scale(Vec3::new(0.40, 0.03, 0.40)),
                cast_shadow: true,
            });
            for (i, kind) in dish.recipe.ingredients.iter().enumerate() {
                let a = i as f32 * 1.7;
                let c = hands + Vec3::new(a.cos() * 0.10, 0.06, a.sin() * 0.10);
                draws.push(DrawCall {
                    mesh: sph_m,
                    material: self.tinted_material(kind.tint(), kind.is_seasoning()),
                    transform: Mat4::from_translation(c) * Mat4::from_scale(Vec3::splat(0.14)),
                    cast_shadow: true,
                });
            }
        } else {
            for (i, kind) in sim.player.carried.iter().enumerate() {
                let side = if i % 2 == 0 { -0.12 } else { 0.12 };
                let c = hands + Vec3::new(side, 0.03 * (i / 2) as f32, 0.0);
                draws.push(DrawCall {
                    mesh: sph_m,
                    material: self.tinted_material(kind.tint(), kind.is_seasoning()),
                    transform: Mat4::from_translation(c) * Mat4::from_scale(Vec3::splat(0.15)),
                    cast_shadow: true,
                });
            }
        }
        draws
    }

    /// Pick a material approximating an ingredient tint. Pigments map onto
    /// prebuilt solid materials so no per-frame GPU resources are created.
    fn tinted_material(&self, tint: [f32; 3], seasoning: bool) -> MaterialHandle {
        if seasoning {
            return self.materials[mat::WHITE];
        }
        // Choose the closest of the available flat materials by hue.
        let palette: [(&str, [f32; 3]); 4] = [
            (mat::VEG, [0.32, 0.58, 0.24]),
            (mat::CLOTH, [0.62, 0.14, 0.11]),
            (mat::GOLD, [0.88, 0.62, 0.22]),
            (mat::SKIN, [0.86, 0.66, 0.52]),
        ];
        let mut best = mat::GOLD;
        let mut best_d = f32::MAX;
        for (name, color) in palette {
            let d = (tint[0] - color[0]).powi(2)
                + (tint[1] - color[1]).powi(2)
                + (tint[2] - color[2]).powi(2);
            if d < best_d {
                best_d = d;
                best = name;
            }
        }
        self.materials[best]
    }

    /// Point lights nearest to the player (up to 4), including stove glow.
    pub fn point_lights(&self, sim: &KitchenSim, time_s: f32) -> Vec<PointLight> {
        let player = sim.player.position;
        let mut lights = self.lantern_lights.clone();
        // Add stove cooking light when the wok is active.
        for station in &sim.map.workstations {
            if station.kind == "stove" {
                if let Some(StationState::Stove {
                    item: Some(item), ..
                }) = sim.stations.get(&station.id)
                {
                    let pos = Vec3::from_array(station.position) + Vec3::new(0.0, 1.35, 0.0);
                    let warmth = if item.cooked { 4.0 } else { 7.5 };
                    let flicker = 0.88 + 0.12 * (time_s * 11.0).sin();
                    lights.push(PointLight {
                        position: pos,
                        color: Vec3::new(1.0, 0.45, 0.18),
                        intensity: warmth * flicker,
                        radius: 5.0,
                    });
                }
            }
        }
        lights.sort_by(|a, b| {
            let da = (a.position - player).length_squared();
            let db = (b.position - player).length_squared();
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
        lights.truncate(4);
        lights
    }

    /// Total static + character draw count (for diagnostics and tests).
    pub fn static_draw_count(&self) -> usize {
        self.static_draws.len() + self.char_parts.len()
    }

    /// Decode and summarise the loaded materials (used by tests).
    pub fn material_names(&self) -> Vec<&str> {
        self.materials.keys().map(String::as_str).collect()
    }
}

/// Ingredient tint helper exposed for HUD/tests.
pub fn ingredient_tint(kind: IngredientKind) -> [f32; 3] {
    kind.tint()
}
