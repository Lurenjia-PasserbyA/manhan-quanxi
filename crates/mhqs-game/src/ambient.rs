// SPDX-License-Identifier: Apache-2.0
//! Ambient passers-by (M4): strollers, guests, children and vendors that react
//! to banquet atmosphere events and festivals. They are presentation only:
//! they never change room state, never block players and never produce scores,
//! ratings, rankings or any numeric contribution.

use std::f32::consts::TAU;

use glam::Vec3;
use mhqs_scene::MapDefinition;
use serde::{Deserialize, Serialize};

pub const AMBIENT_STATES: [&str; 6] = [
    "wandering",
    "watching",
    "seated",
    "toasting",
    "photographing",
    "lion_dance",
];

/// Behaviour state of one ambient NPC (visual only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmbientState {
    Wandering,
    Watching,
    Seated,
    Toasting,
    Photographing,
    LionDance,
}

impl AmbientState {
    pub const ALL: [AmbientState; 6] = [
        AmbientState::Wandering,
        AmbientState::Watching,
        AmbientState::Seated,
        AmbientState::Toasting,
        AmbientState::Photographing,
        AmbientState::LionDance,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AmbientState::Wandering => "wandering",
            AmbientState::Watching => "watching",
            AmbientState::Seated => "seated",
            AmbientState::Toasting => "toasting",
            AmbientState::Photographing => "photographing",
            AmbientState::LionDance => "lion_dance",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "wandering" => Some(AmbientState::Wandering),
            "watching" => Some(AmbientState::Watching),
            "seated" => Some(AmbientState::Seated),
            "toasting" => Some(AmbientState::Toasting),
            "photographing" => Some(AmbientState::Photographing),
            "lion_dance" => Some(AmbientState::LionDance),
            _ => None,
        }
    }

    /// Fixed duration for timed reactions (30 Hz ticks); `None` lasts until the
    /// next atmosphere event.
    fn reaction_ticks(self) -> Option<u32> {
        match self {
            AmbientState::Wandering | AmbientState::Seated | AmbientState::Watching => None,
            AmbientState::Toasting => Some(240),
            AmbientState::Photographing => Some(180),
            AmbientState::LionDance => Some(300),
        }
    }
}

/// One ambient NPC. `home` is its spawn anchor; `seat` is the nearest banquet
/// seat used while seated.
#[derive(Debug, Clone, PartialEq)]
pub struct AmbientNpc {
    pub id: String,
    pub kind: String,
    pub home: Vec3,
    pub roam_radius: f32,
    pub phase: f32,
    pub seed: u32,
    pub seat: Option<Vec3>,
    pub position: Vec3,
    pub yaw: f32,
    pub state: AmbientState,
    pub state_ticks: u32,
}

impl AmbientNpc {
    pub fn region_id(&self, map: &MapDefinition) -> String {
        map.region_id_at_or_default(self.position)
    }
}

/// Deterministic ambient crowd simulation. No RNG stream is shared with the
/// authoritative kitchen simulation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AmbientSim {
    pub npcs: Vec<AmbientNpc>,
    pub festival_active: bool,
    tick: u64,
}

fn fnv1a(text: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in text.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn nearest_seat(map: &MapDefinition, home: Vec3, index: usize) -> Option<Vec3> {
    let mut seats: Vec<Vec3> = Vec::new();
    for table in &map.banquet_tables {
        for seat in &table.seats {
            seats.push(Vec3::from_array(seat.position));
        }
    }
    if seats.is_empty() {
        return None;
    }
    seats.sort_by(|a, b| {
        a.distance_squared(home)
            .partial_cmp(&b.distance_squared(home))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // Nearby NPCs pick nearby (but distinct) seats deterministically.
    let span = seats.len().min(6);
    Some(seats[index % span])
}

impl AmbientSim {
    pub fn from_map(map: &MapDefinition) -> Self {
        let npcs = map
            .ambient_spawns
            .iter()
            .enumerate()
            .map(|(index, spawn)| {
                let hash = fnv1a(&spawn.id);
                let phase = (hash % 1000) as f32 / 1000.0 * TAU;
                let home = Vec3::from_array(spawn.position);
                AmbientNpc {
                    id: spawn.id.clone(),
                    kind: spawn.kind.clone(),
                    home,
                    roam_radius: spawn.roam_radius,
                    phase,
                    seed: index as u32,
                    seat: nearest_seat(map, home, index),
                    position: home,
                    yaw: spawn.yaw_deg.to_radians(),
                    state: AmbientState::Wandering,
                    state_ticks: 0,
                }
            })
            .collect();
        Self {
            npcs,
            festival_active: false,
            tick: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.npcs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.npcs.is_empty()
    }

    /// Set a reaction state for one NPC.
    fn set_state(npc: &mut AmbientNpc, state: AmbientState) {
        npc.state = state;
        npc.state_ticks = state.reaction_ticks().unwrap_or(0);
        match state {
            AmbientState::Seated | AmbientState::Toasting => {
                if let Some(seat) = npc.seat {
                    npc.position = seat;
                }
            }
            AmbientState::Wandering => {
                npc.position = npc.home;
            }
            _ => {}
        }
    }

    /// React to a banquet/atmosphere intent. Purely visual.
    pub fn on_atmosphere(&mut self, kind: &str) {
        match kind {
            "open" => {
                for npc in &mut self.npcs {
                    if npc.seat.is_some() {
                        Self::set_state(npc, AmbientState::Seated);
                    } else {
                        Self::set_state(npc, AmbientState::Watching);
                    }
                }
            }
            "together" => {
                for npc in &mut self.npcs {
                    if npc.state == AmbientState::Seated {
                        Self::set_state(npc, AmbientState::Toasting);
                    } else if npc.state == AmbientState::Wandering {
                        Self::set_state(npc, AmbientState::Watching);
                    }
                }
            }
            "toast" => {
                for npc in &mut self.npcs {
                    if npc.state == AmbientState::Seated || npc.state == AmbientState::Toasting {
                        Self::set_state(npc, AmbientState::Toasting);
                    }
                }
            }
            "celebrate" => {
                for (index, npc) in self.npcs.iter_mut().enumerate() {
                    let state = match index % 3 {
                        0 => AmbientState::LionDance,
                        1 => AmbientState::Photographing,
                        _ => AmbientState::Toasting,
                    };
                    Self::set_state(npc, state);
                }
            }
            "close" => {
                for npc in &mut self.npcs {
                    Self::set_state(npc, AmbientState::Wandering);
                }
            }
            _ => {}
        }
    }

    /// Festival visuals: lion dance for some strollers, otherwise idle.
    pub fn set_festival_active(&mut self, active: bool) {
        if self.festival_active == active {
            return;
        }
        self.festival_active = active;
        for (index, npc) in self.npcs.iter_mut().enumerate() {
            if active {
                if index % 4 == 0 && npc.state == AmbientState::Wandering {
                    Self::set_state(npc, AmbientState::LionDance);
                }
            } else if matches!(
                npc.state,
                AmbientState::LionDance | AmbientState::Photographing
            ) {
                Self::set_state(npc, AmbientState::Wandering);
            }
        }
    }

    /// Advance ambient animation one 30 Hz tick. Deterministic for a given tick.
    pub fn tick(&mut self, map: &MapDefinition) {
        self.tick += 1;
        let now = self.tick;
        let bounds = &map.room;
        for npc in &mut self.npcs {
            if npc.state_ticks > 0 {
                npc.state_ticks -= 1;
                if npc.state_ticks == 0 {
                    let next = if self.festival_active && npc.seed % 4 == 0 {
                        AmbientState::LionDance
                    } else {
                        AmbientState::Wandering
                    };
                    Self::set_state(npc, next);
                }
            }
            let (tx, tz) = match npc.state {
                AmbientState::Wandering => {
                    let angle = npc.phase + now as f32 * 0.012;
                    let tx = npc.home.x + angle.cos() * npc.roam_radius;
                    let tz = npc.home.z + angle.sin() * npc.roam_radius * 0.7;
                    let dx = -angle.sin() * npc.roam_radius;
                    let dz = angle.cos() * npc.roam_radius * 0.7;
                    npc.yaw = (-dx).atan2(-dz);
                    (tx, tz)
                }
                AmbientState::Watching => {
                    if let Some(seat) = npc.seat {
                        let dx = seat.x - npc.position.x;
                        let dz = seat.z - npc.position.z;
                        npc.yaw = (-dx).atan2(-dz);
                    }
                    (npc.position.x, npc.position.z)
                }
                AmbientState::LionDance => {
                    let angle = npc.phase + now as f32 * 0.05;
                    let tx = npc.home.x + angle.cos() * 0.9;
                    let tz = npc.home.z + angle.sin() * 0.9;
                    npc.yaw = angle;
                    (tx, tz)
                }
                AmbientState::Seated | AmbientState::Toasting | AmbientState::Photographing => {
                    (npc.position.x, npc.position.z)
                }
            };
            let clamp = |value: f32, min: f32, max: f32| value.clamp(min + 0.5, max - 0.5);
            npc.position.x = clamp(tx, bounds.min[0], bounds.max[0]);
            npc.position.z = clamp(tz, bounds.min[2], bounds.max[2]);
            npc.position.y = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn map() -> MapDefinition {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        MapDefinition::load(root.join("maps/banquet_hall.json")).unwrap()
    }

    #[test]
    fn ambient_crowd_is_deterministic_and_stays_in_room() {
        let map = map();
        let mut a = AmbientSim::from_map(&map);
        let mut b = AmbientSim::from_map(&map);
        assert!(a.len() >= 40, "banquet hall should have an ambient crowd");
        for _ in 0..120 {
            a.tick(&map);
            b.tick(&map);
        }
        assert_eq!(a, b, "ambient simulation must be deterministic");
        for npc in &a.npcs {
            let x = npc.position.x;
            let z = npc.position.z;
            assert!(x >= map.room.min[0] && x <= map.room.max[0]);
            assert!(z >= map.room.min[2] && z <= map.room.max[2]);
        }
        assert!(a
            .npcs
            .iter()
            .all(|n| AmbientState::parse(n.state.as_str()).is_some()));
    }

    #[test]
    fn atmosphere_and_festival_drive_presentation_states_only() {
        let map = map();
        let mut sim = AmbientSim::from_map(&map);
        assert!(sim
            .npcs
            .iter()
            .all(|npc| npc.state == AmbientState::Wandering));

        sim.on_atmosphere("open");
        assert!(sim.npcs.iter().any(|npc| npc.state == AmbientState::Seated));
        assert!(sim
            .npcs
            .iter()
            .all(|npc| npc.state == AmbientState::Seated || npc.state == AmbientState::Watching));

        sim.on_atmosphere("together");
        assert!(sim
            .npcs
            .iter()
            .any(|npc| npc.state == AmbientState::Toasting));

        sim.on_atmosphere("celebrate");
        assert!(sim
            .npcs
            .iter()
            .any(|npc| npc.state == AmbientState::LionDance));
        assert!(sim
            .npcs
            .iter()
            .any(|npc| npc.state == AmbientState::Photographing));

        sim.on_atmosphere("close");
        assert!(sim
            .npcs
            .iter()
            .all(|npc| npc.state == AmbientState::Wandering));

        sim.set_festival_active(true);
        assert!(sim
            .npcs
            .iter()
            .any(|npc| npc.state == AmbientState::LionDance));
        sim.set_festival_active(false);
        assert!(sim
            .npcs
            .iter()
            .all(|npc| npc.state == AmbientState::Wandering));

        // Timed reactions expire back to wandering.
        sim.on_atmosphere("celebrate");
        for _ in 0..400 {
            sim.tick(&map);
        }
        assert!(sim
            .npcs
            .iter()
            .all(|npc| npc.state == AmbientState::Wandering));
    }

    #[test]
    fn ambient_states_have_unique_wire_names() {
        let names: std::collections::BTreeSet<&str> = AmbientState::ALL
            .iter()
            .map(|state| state.as_str())
            .collect();
        assert_eq!(names.len(), AMBIENT_STATES.len());
    }
}
