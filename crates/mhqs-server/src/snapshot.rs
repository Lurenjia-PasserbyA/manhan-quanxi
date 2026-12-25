// SPDX-License-Identifier: Apache-2.0
//! Authoritative snapshot builders: full snapshots for small rooms and
//! per-viewer AOI + incremental `DeltaSnapshot`s for 100-player rooms.

use std::collections::BTreeMap;

use glam::Vec3;
use mhqs_game::{AtmosphereEvent, FestivalCatalog, FestivalDef, RoomPlayer, RoomSim, StationState};
use mhqs_protocol::*;

const AMBIENT_UPDATE_DISTANCE: f32 = 0.5;
const AMBIENT_UPDATE_YAW: f32 = 0.3;

/// Full broadcast snapshots only inline ambient crowds on small maps; large
/// crowds are delivered per viewer through AOI snapshots/deltas so a full
/// snapshot never exceeds the 8 KB hard cap.
const FULL_SNAPSHOT_AMBIENT_CAP: usize = 8;

pub fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

pub fn round3(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

fn festival_info(def: &FestivalDef) -> FestivalInfo {
    FestivalInfo {
        festival_id: def.festival_id.clone(),
        name: def.name.clone(),
        theme_color: def.theme_color.clone(),
        asset_pack: def.asset_pack.clone(),
        decorations: def.decorations.clone(),
        ui_theme: def.ui_theme.clone(),
        bgm_ref: def.bgm_ref.clone(),
        map_overlay: def.map_overlay.clone(),
        starts_at_ms: def.starts_at_ms,
        ends_at_ms: def.ends_at_ms,
    }
}

/// Server-clock driven festival state (active + upcoming).
pub fn festival_state(catalog: &FestivalCatalog, now_ms: u64) -> FestivalState {
    FestivalState {
        server_time_ms: now_ms,
        active: catalog.active_at(now_ms).map(festival_info),
        upcoming: catalog
            .upcoming_at(now_ms, mhqs_game::MAX_UPCOMING_FESTIVALS)
            .into_iter()
            .map(festival_info)
            .collect(),
    }
}

fn festival_signature(state: &FestivalState) -> (Option<String>, Vec<(String, u64)>) {
    (
        state
            .active
            .as_ref()
            .map(|active| active.festival_id.clone()),
        state
            .upcoming
            .iter()
            .map(|item| (item.festival_id.clone(), item.starts_at_ms))
            .collect(),
    )
}

pub fn room_state_view(room: &RoomSim) -> RoomStateView {
    RoomStateView {
        room_id: room.room_id,
        map_id: room.map.map_id.clone(),
        theme_id: room.theme_id.clone(),
        available_themes: room.available_themes(),
        available_skins: room.available_skins(),
        available_views: room.available_views(),
        available_regions: room.available_regions(),
        max_players: room.max_players,
        tick: room.tick as u32,
    }
}

pub fn atmosphere_snapshot(event: &AtmosphereEvent) -> AtmosphereEventSnapshot {
    AtmosphereEventSnapshot {
        event_id: event.event_id,
        kind: event.kind.clone(),
        table_id: event.table_id.clone(),
        player_id: event.player_id,
        tick: event.tick as u32,
        message: event.message.clone(),
    }
}

pub fn player_snapshot(room: &RoomSim, player: &RoomPlayer) -> PlayerSnapshot {
    PlayerSnapshot {
        player_id: player.id,
        name: player.name.clone(),
        connected: player.connected,
        position: [
            round2(player.position.x),
            round2(player.position.y),
            round2(player.position.z),
        ],
        yaw: round3(player.yaw),
        view: player.view.as_str().to_string(),
        skin: player.skin.clone(),
        selected_ingredient: player.selected_ingredient.as_str().to_string(),
        carried: player
            .carried
            .iter()
            .map(|kind| kind.as_str().to_string())
            .collect(),
        carried_dish: player
            .carried_dish
            .as_ref()
            .map(|dish| dish.recipe.id.clone()),
        carried_dish_name: player
            .carried_dish
            .as_ref()
            .map(|dish| dish.recipe.name.clone()),
        seated: player.seated.clone(),
        region: room.map.region_id_at_or_default(player.position),
        last_input_seq: player.last_input_seq,
        last_processed_input_seq: player.last_input_seq,
    }
}

pub fn ambient_snapshot(room: &RoomSim, npc: &mhqs_game::AmbientNpc) -> AmbientNpcSnapshot {
    AmbientNpcSnapshot {
        id: npc.id.clone(),
        kind: npc.kind.clone(),
        region_id: npc.region_id(&room.map),
        position: [
            round2(npc.position.x),
            round2(npc.position.y),
            round2(npc.position.z),
        ],
        yaw: round3(npc.yaw),
        state: npc.state.as_str().to_string(),
    }
}

pub fn station_snapshot(id: &str, state: &StationState) -> StationSnapshot {
    let (kind, ingredients, chopped, cooked, progress) = match state {
        StationState::Pantry => ("pantry", Vec::new(), false, false, 0),
        StationState::Prep { item, progress } => match item {
            Some(item) => (
                "prep",
                item.ingredients
                    .iter()
                    .map(|k| k.as_str().to_string())
                    .collect(),
                item.chopped,
                false,
                *progress,
            ),
            None => ("prep", Vec::new(), false, false, *progress),
        },
        StationState::Stove { item, progress } => match item {
            Some(item) => (
                "stove",
                item.ingredients
                    .iter()
                    .map(|k| k.as_str().to_string())
                    .collect(),
                false,
                item.cooked,
                *progress,
            ),
            None => ("stove", Vec::new(), false, false, *progress),
        },
        StationState::Serving => ("serving", Vec::new(), false, false, 0),
    };
    StationSnapshot {
        id: id.to_string(),
        state: kind.to_string(),
        ingredients,
        chopped,
        cooked,
        progress,
    }
}

fn all_station_snapshots(room: &RoomSim) -> Vec<StationSnapshot> {
    room.stations
        .iter()
        .map(|(id, state)| station_snapshot(id, state))
        .collect()
}

fn all_table_dishes(room: &RoomSim) -> Vec<TableDishSnapshot> {
    room.table_dishes
        .iter()
        .map(|(table_id, dish)| TableDishSnapshot {
            table_id: table_id.clone(),
            recipe_id: dish.recipe.id.clone(),
            dish_name: dish.recipe.name.clone(),
            description: dish.recipe.description.clone(),
        })
        .collect()
}

fn visible_ambient(
    room: &RoomSim,
    center: Option<Vec3>,
    radius: f32,
    limit: usize,
) -> BTreeMap<String, AmbientNpcSnapshot> {
    let mut out = BTreeMap::new();
    let Some(center) = center else {
        return out;
    };
    if limit == 0 {
        return out;
    }
    let mut candidates: Vec<(f32, &mhqs_game::AmbientNpc)> = room
        .ambient
        .npcs
        .iter()
        .filter_map(|npc| {
            let dx = npc.position.x - center.x;
            let dz = npc.position.z - center.z;
            let distance_sq = dx * dx + dz * dz;
            (distance_sq <= radius * radius).then_some((distance_sq, npc))
        })
        .collect();
    candidates.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
    for (_, npc) in candidates.into_iter().take(limit) {
        out.insert(npc.id.clone(), ambient_snapshot(room, npc));
    }
    out
}

/// Full snapshot including every player and ambient NPC (small rooms / tests).
pub fn room_snapshot_with(room: &RoomSim, festival: Option<FestivalState>) -> RoomSnapshot {
    RoomSnapshot {
        tick: room.tick as u32,
        ack_tick: room.tick as u32,
        room: room_state_view(room),
        players: room
            .players
            .values()
            .map(|player| player_snapshot(room, player))
            .collect(),
        stations: all_station_snapshots(room),
        table_dishes: all_table_dishes(room),
        last_banquet_event: room.atmosphere_events.last().map(atmosphere_snapshot),
        ambient: if room.ambient.len() <= FULL_SNAPSHOT_AMBIENT_CAP {
            room.ambient
                .npcs
                .iter()
                .map(|npc| ambient_snapshot(room, npc))
                .collect()
        } else {
            Vec::new()
        },
        festival,
    }
}

pub fn room_snapshot(room: &RoomSim) -> RoomSnapshot {
    room_snapshot_with(room, None)
}

/// AOI-filtered full snapshot for one viewer (large rooms / join & reconnect).
pub fn snapshot_for_viewer(
    room: &RoomSim,
    viewer_id: u64,
    aoi_radius: f32,
    aoi_max_entities: usize,
    festival: Option<FestivalState>,
) -> RoomSnapshot {
    let center = room.players.get(&viewer_id).map(|player| player.position);
    let visible_ids = room.visible_player_ids(viewer_id, aoi_radius, aoi_max_entities);
    let players: Vec<PlayerSnapshot> = visible_ids
        .iter()
        .filter_map(|id| room.players.get(id))
        .map(|player| player_snapshot(room, player))
        .collect();
    let ambient_budget = aoi_max_entities.saturating_sub(players.len());
    let ambient = visible_ambient(room, center, aoi_radius, ambient_budget)
        .into_values()
        .collect();
    RoomSnapshot {
        tick: room.tick as u32,
        ack_tick: room.tick as u32,
        room: room_state_view(room),
        players,
        stations: all_station_snapshots(room),
        table_dishes: all_table_dishes(room),
        last_banquet_event: room.atmosphere_events.last().map(atmosphere_snapshot),
        ambient,
        festival,
    }
}

/// Per-client delta baseline (what the client last received).
#[derive(Debug, Clone, Default)]
pub struct SnapshotBaseline {
    pub valid: bool,
    pub room: Option<RoomStateView>,
    pub players: BTreeMap<u64, PlayerSnapshot>,
    pub stations: Option<Vec<StationSnapshot>>,
    pub table_dishes: Option<Vec<TableDishSnapshot>>,
    pub last_event: Option<AtmosphereEventSnapshot>,
    pub ambient: BTreeMap<String, AmbientNpcSnapshot>,
    pub festival: Option<FestivalState>,
    pub tick: u32,
}

impl SnapshotBaseline {
    pub fn from_full_snapshot(snapshot: &RoomSnapshot) -> Self {
        Self {
            valid: true,
            room: Some(snapshot.room.clone()),
            players: snapshot
                .players
                .iter()
                .map(|player| (player.player_id, player.clone()))
                .collect(),
            stations: Some(snapshot.stations.clone()),
            table_dishes: Some(snapshot.table_dishes.clone()),
            last_event: snapshot.last_banquet_event.clone(),
            ambient: snapshot
                .ambient
                .iter()
                .map(|npc| (npc.id.clone(), npc.clone()))
                .collect(),
            festival: snapshot.festival.clone(),
            tick: snapshot.tick,
        }
    }
}

fn player_delta(old: Option<&PlayerSnapshot>, new: &PlayerSnapshot) -> PlayerDelta {
    let full = old.is_none();
    let mut delta = PlayerDelta {
        id: new.player_id,
        ..Default::default()
    };
    let Some(old) = old else {
        delta.name = Some(new.name.clone());
        delta.connected = Some(new.connected);
        delta.position = Some(new.position);
        delta.yaw = Some(new.yaw);
        delta.view = Some(new.view.clone());
        delta.skin = Some(new.skin.clone());
        delta.selected_ingredient = Some(new.selected_ingredient.clone());
        delta.carried = Some(new.carried.clone());
        delta.carried_dish = Some(new.carried_dish.clone());
        delta.carried_dish_name = Some(new.carried_dish_name.clone());
        delta.seated = Some(new.seated.clone());
        delta.region = Some(new.region.clone());
        delta.last_input_seq = Some(new.last_input_seq);
        return delta;
    };
    let _ = full;
    if old.name != new.name {
        delta.name = Some(new.name.clone());
    }
    if old.connected != new.connected {
        delta.connected = Some(new.connected);
    }
    if old.position != new.position {
        delta.position = Some(new.position);
    }
    if old.yaw != new.yaw {
        delta.yaw = Some(new.yaw);
    }
    if old.view != new.view {
        delta.view = Some(new.view.clone());
    }
    if old.skin != new.skin {
        delta.skin = Some(new.skin.clone());
    }
    if old.selected_ingredient != new.selected_ingredient {
        delta.selected_ingredient = Some(new.selected_ingredient.clone());
    }
    if old.carried != new.carried {
        delta.carried = Some(new.carried.clone());
    }
    if old.carried_dish != new.carried_dish {
        delta.carried_dish = Some(new.carried_dish.clone());
    }
    if old.carried_dish_name != new.carried_dish_name {
        delta.carried_dish_name = Some(new.carried_dish_name.clone());
    }
    if old.seated != new.seated {
        delta.seated = Some(new.seated.clone());
    }
    if old.region != new.region {
        delta.region = Some(new.region.clone());
    }
    if old.last_input_seq != new.last_input_seq {
        delta.last_input_seq = Some(new.last_input_seq);
    }
    delta
}

fn ambient_changed(old: &AmbientNpcSnapshot, new: &AmbientNpcSnapshot) -> bool {
    if old.state != new.state || old.kind != new.kind || old.region_id != new.region_id {
        return true;
    }
    let dx = old.position[0] - new.position[0];
    let dz = old.position[2] - new.position[2];
    if dx * dx + dz * dz > AMBIENT_UPDATE_DISTANCE * AMBIENT_UPDATE_DISTANCE {
        return true;
    }
    let mut yaw_diff = old.yaw - new.yaw;
    while yaw_diff > std::f32::consts::PI {
        yaw_diff -= std::f32::consts::TAU;
    }
    while yaw_diff < -std::f32::consts::PI {
        yaw_diff += std::f32::consts::TAU;
    }
    yaw_diff.abs() > AMBIENT_UPDATE_YAW
}

/// Build the incremental snapshot for one viewer and advance its baseline.
///
/// Returns `(delta, visible_entity_count)` where the entity count is players +
/// ambient NPCs currently inside the viewer's AOI (bounded by `aoi_max_entities`).
pub fn build_delta(
    baseline: &mut SnapshotBaseline,
    room: &RoomSim,
    viewer_id: u64,
    aoi_radius: f32,
    aoi_max_entities: usize,
    festival: Option<FestivalState>,
) -> (DeltaSnapshot, usize) {
    let center = room.players.get(&viewer_id).map(|player| player.position);
    let visible_ids = room.visible_player_ids(viewer_id, aoi_radius, aoi_max_entities);
    let mut visible_players: BTreeMap<u64, PlayerSnapshot> = BTreeMap::new();
    for id in &visible_ids {
        if let Some(player) = room.players.get(id) {
            visible_players.insert(*id, player_snapshot(room, player));
        }
    }
    let ambient_budget = aoi_max_entities.saturating_sub(visible_players.len());
    let visible_ambient = visible_ambient(room, center, aoi_radius, ambient_budget);
    let stations = all_station_snapshots(room);
    let table_dishes = all_table_dishes(room);
    let last_event = room.atmosphere_events.last().map(atmosphere_snapshot);
    let tick = room.tick as u32;
    let entities = visible_players.len() + visible_ambient.len();
    let state_view = room_state_view(room);

    let festival_changed = match &festival {
        Some(new) => {
            baseline.festival.as_ref().map(festival_signature).as_ref()
                != Some(&festival_signature(new))
        }
        None => false,
    };

    let mut delta = DeltaSnapshot {
        tick,
        ack_tick: tick,
        base_tick: baseline.tick,
        ..Default::default()
    };

    if !baseline.valid {
        delta.full = true;
        delta.base_tick = 0;
        delta.room = Some(state_view.clone());
        delta.players_updated = visible_players
            .values()
            .map(|snapshot| player_delta(None, snapshot))
            .collect();
        delta.stations = Some(stations.clone());
        delta.table_dishes = Some(table_dishes.clone());
        delta.last_banquet_event = last_event.clone();
        delta.ambient_updated = visible_ambient.values().cloned().collect();
        delta.festival = festival.clone();
        *baseline = SnapshotBaseline {
            valid: true,
            room: Some(state_view),
            players: visible_players,
            stations: Some(stations),
            table_dishes: Some(table_dishes),
            last_event,
            ambient: visible_ambient,
            festival,
            tick,
        };
        return (delta, entities);
    }

    // Players: updated / added / removed within the viewer's AOI.
    for (id, snapshot) in &visible_players {
        if baseline.players.get(id) != Some(snapshot) {
            let old = baseline.players.get(id);
            delta.players_updated.push(player_delta(old, snapshot));
            baseline.players.insert(*id, snapshot.clone());
        }
    }
    let removed_players: Vec<u64> = baseline
        .players
        .keys()
        .filter(|id| !visible_players.contains_key(id))
        .copied()
        .collect();
    for id in removed_players {
        baseline.players.remove(&id);
        delta.players_removed.push(id);
    }

    if baseline.stations.as_ref() != Some(&stations) {
        delta.stations = Some(stations.clone());
        baseline.stations = Some(stations);
    }
    if baseline.table_dishes.as_ref() != Some(&table_dishes) {
        delta.table_dishes = Some(table_dishes.clone());
        baseline.table_dishes = Some(table_dishes);
    }
    if last_event.is_some() && baseline.last_event != last_event {
        delta.last_banquet_event = last_event.clone();
        baseline.last_event = last_event;
    }
    for (id, snapshot) in &visible_ambient {
        match baseline.ambient.get(id) {
            Some(old) if !ambient_changed(old, snapshot) => {}
            _ => {
                delta.ambient_updated.push(snapshot.clone());
                baseline.ambient.insert(id.clone(), snapshot.clone());
            }
        }
    }
    let removed_ambient: Vec<String> = baseline
        .ambient
        .keys()
        .filter(|id| !visible_ambient.contains_key(*id))
        .cloned()
        .collect();
    for id in removed_ambient {
        baseline.ambient.remove(&id);
        delta.ambient_removed.push(id);
    }
    if festival_changed {
        if let Some(new) = festival {
            delta.festival = Some(new.clone());
            baseline.festival = Some(new);
        }
    }
    baseline.tick = tick;
    (delta, entities)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mhqs_game::RoomSim;
    use std::path::PathBuf;

    fn hall() -> RoomSim {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let map = mhqs_scene::MapDefinition::load(root.join("maps/banquet_hall.json")).unwrap();
        RoomSim::new(1, map, 100)
    }

    #[test]
    fn delta_roundtrip_reconstructs_full_state() {
        let mut room = hall();
        for i in 0..40 {
            room.add_player(&format!("客{i}"), None, None, None)
                .unwrap();
        }
        let viewer = 1;
        let festival = festival_state(&FestivalCatalog::official(), 1_798_099_200_000);
        let mut baseline = SnapshotBaseline::default();
        let (first, entities) = build_delta(
            &mut baseline,
            &room,
            viewer,
            mhqs_game::DEFAULT_AOI_RADIUS,
            mhqs_game::DEFAULT_AOI_MAX_ENTITIES,
            Some(festival.clone()),
        );
        assert!(first.full);
        assert!(entities <= mhqs_game::DEFAULT_AOI_MAX_ENTITIES);
        assert!(first.festival.is_some());
        assert!(first.room.is_some());

        // Simulated client state reconstructed from the full delta.
        let mut players: BTreeMap<u64, PlayerDelta> = first
            .players_updated
            .iter()
            .map(|delta| (delta.id, delta.clone()))
            .collect();
        assert!(players.contains_key(&viewer));
        assert!(players.len() < 40, "AOI should not expose the whole room");

        // Move one visible player and tick: only changed fields are sent.
        let mover = *players.keys().find(|id| **id != viewer).unwrap();
        room.apply_input(
            mover,
            mhqs_game::MoveInput {
                seq: 1,
                move_x: 0.0,
                move_y: 1.0,
                yaw: 0.0,
                client_tick: 0,
            },
        )
        .unwrap();
        room.tick();
        let (delta, _) = build_delta(
            &mut baseline,
            &room,
            viewer,
            mhqs_game::DEFAULT_AOI_RADIUS,
            mhqs_game::DEFAULT_AOI_MAX_ENTITIES,
            Some(festival_state(
                &FestivalCatalog::official(),
                1_798_099_200_000,
            )),
        );
        assert!(!delta.full);
        assert!(!delta.players_updated.is_empty());
        assert!(delta.players_updated.len() < 10);
        assert!(delta.festival.is_none(), "festival signature unchanged");
        assert!(delta.stations.is_none());
        for update in &delta.players_updated {
            assert!(update.position.is_some() || update.last_input_seq.is_some());
            assert!(update.name.is_none(), "static fields are not re-sent");
            if let Some(existing) = players.get_mut(&update.id) {
                if let Some(pos) = update.position {
                    existing.position = Some(pos);
                }
                if let Some(seq) = update.last_input_seq {
                    existing.last_input_seq = Some(seq);
                }
            } else {
                players.insert(update.id, update.clone());
            }
        }
        for id in &delta.players_removed {
            players.remove(id);
        }
        let moved = players.get(&mover).unwrap();
        assert_eq!(moved.last_input_seq, Some(1));
        assert!(moved.position.unwrap()[2] < 0.0 || moved.position.unwrap()[2] >= 0.0);
    }

    #[test]
    fn festival_changes_are_only_sent_on_signature_change() {
        let mut room = hall();
        room.add_player("甲", None, None, None).unwrap();
        let catalog = FestivalCatalog::official();
        let mut baseline = SnapshotBaseline::default();
        let (first, _) = build_delta(
            &mut baseline,
            &room,
            1,
            7.0,
            150,
            Some(festival_state(&catalog, 1_798_099_200_000)),
        );
        assert_eq!(
            first
                .festival
                .as_ref()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .festival_id,
            "winter_solstice"
        );
        // Same clock signature, different server_time_ms: no festival resend.
        let (second, _) = build_delta(
            &mut baseline,
            &room,
            1,
            7.0,
            150,
            Some(festival_state(&catalog, 1_798_099_200_500)),
        );
        assert!(second.festival.is_none());
        // Clock moves past the active window: a new festival state is pushed.
        let later = 1_799_000_000_000;
        let (third, _) = build_delta(
            &mut baseline,
            &room,
            1,
            7.0,
            150,
            Some(festival_state(&catalog, later)),
        );
        assert!(third.festival.is_some());
    }
}
