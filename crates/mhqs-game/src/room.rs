// SPDX-License-Identifier: Apache-2.0
//! Authoritative multi-chef room simulation for M3.
//!
//! The server owns every player's position, carried items, view/skin/theme
//! selection and shared kitchen stations. All validation (speed, input order,
//! interaction range, seat ownership, banquet cooldowns, reconnect window) is
//! performed here on pure simulation logic with no I/O and no scores.

use std::collections::{BTreeMap, BTreeSet};

use glam::{Vec2, Vec3};
use mhqs_physics::{move_and_slide_xz, Aabb, PlayerBody};
use mhqs_scene::{InteractionPointDef, MapDefinition};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::ambient::AmbientSim;
use crate::ingredient::IngredientKind;
use crate::kitchen::{
    ActionError, GameEvent, PlatedDish, PrepItem, StationState, WokItem, CHOP_TICKS, COOK_TICKS,
    MAX_CARRIED, PLAYER_SPEED, TOAST_COOLDOWN_TICKS,
};
use crate::layout::build_colliders;
use crate::nav::NavGrid;
use crate::recipe::{generate_recipe, Recipe};

/// Fixed simulation step (30 Hz).
pub const FIXED_DT: f32 = 1.0 / 30.0;
pub const DEFAULT_MAX_PLAYERS: usize = 8;
pub const MAX_ROOM_PLAYERS: usize = 100;
/// Default AOI radius (metres) used by large-room snapshots. 100-player rooms
/// intentionally shrink the AOI to stay inside the 48 kbps client budget.
pub const DEFAULT_AOI_RADIUS: f32 = 4.0;
/// Hard cap on entities per player snapshot.
pub const DEFAULT_AOI_MAX_ENTITIES: usize = 150;
pub const MAX_PLAYER_NAME_CHARS: usize = 24;
/// 120 s reconnect window at 30 Hz.
pub const DEFAULT_RECONNECT_TICKS: u64 = 30 * 120;
/// Per-player banquet/atmosphere intent cooldown (3 s at 30 Hz).
pub const BANQUET_PLAYER_COOLDOWN_TICKS: u64 = 90;
/// Whole-room banquet/atmosphere intent throttle (1 s at 30 Hz).
pub const BANQUET_ROOM_COOLDOWN_TICKS: u64 = 30;
/// Banquet/atmosphere request kinds. Descriptive intents only.
pub const BANQUET_KINDS: [&str; 4] = ["open", "together", "close", "celebrate"];
pub const MAX_ATMOSPHERE_HISTORY: usize = 32;
const DEFAULT_TOKEN_SALT: u64 = 0x9E37_79B9_7F4A_7C15;

/// Client camera view echoed in room snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomView {
    FirstPerson,
    ThirdPerson,
    TopDown,
}

impl RoomView {
    pub const ALL: [RoomView; 3] = [
        RoomView::FirstPerson,
        RoomView::ThirdPerson,
        RoomView::TopDown,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "first_person" | "first" | "fp" => Some(RoomView::FirstPerson),
            "third_person" | "third" | "tp" => Some(RoomView::ThirdPerson),
            "top_down" | "topdown" | "iso" | "isometric" => Some(RoomView::TopDown),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RoomView::FirstPerson => "first_person",
            RoomView::ThirdPerson => "third_person",
            RoomView::TopDown => "top_down",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RoomView::FirstPerson => "第一人称",
            RoomView::ThirdPerson => "第三人称",
            RoomView::TopDown => "俯视等距",
        }
    }
}

/// Descriptive outfit skin (color only; no rarity or unlock value).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinDef {
    pub id: &'static str,
    pub label: &'static str,
    pub tint: [f32; 3],
}

pub const SKINS: &[SkinDef] = &[
    SkinDef {
        id: "chef_white",
        label: "素白厨师服",
        tint: [0.86, 0.84, 0.78],
    },
    SkinDef {
        id: "chef_red",
        label: "朱红宴服",
        tint: [0.72, 0.16, 0.12],
    },
    SkinDef {
        id: "chef_jade",
        label: "青玉厨衣",
        tint: [0.25, 0.52, 0.42],
    },
    SkinDef {
        id: "chef_gold",
        label: "金线礼袍",
        tint: [0.82, 0.58, 0.20],
    },
];

pub fn skin_def(id: &str) -> Option<&'static SkinDef> {
    SKINS.iter().find(|skin| skin.id == id)
}

/// Descriptive map theme (ambient tint only; no score or bonus).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeDef {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub ambient_tint: [f32; 3],
}

pub const THEMES: &[ThemeDef] = &[
    ThemeDef {
        id: "default",
        label: "基础暖阁",
        description: "木色与灯火相映的家常厨房。",
        ambient_tint: [1.0, 0.96, 0.88],
    },
    ThemeDef {
        id: "farm_banquet",
        label: "农家宴",
        description: "竹帘土灶，院中飘来稻香。",
        ambient_tint: [1.0, 0.92, 0.80],
    },
    ThemeDef {
        id: "tang_banquet",
        label: "满唐宴",
        description: "朱漆金灯，长案铺陈。",
        ambient_tint: [1.0, 0.86, 0.74],
    },
    ThemeDef {
        id: "night_market",
        label: "市井夜宴",
        description: "街巷灯影，热气腾腾。",
        ambient_tint: [0.82, 0.86, 1.0],
    },
];

pub fn theme_def(id: &str) -> Option<&'static ThemeDef> {
    THEMES.iter().find(|theme| theme.id == id)
}

/// Banquet/atmosphere intent echoed to every client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtmosphereEvent {
    pub event_id: u64,
    pub kind: String,
    pub table_id: Option<String>,
    pub player_id: u64,
    pub tick: u64,
    pub message: String,
}

/// A member of the room.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomPlayer {
    pub id: u64,
    pub name: String,
    pub position: Vec3,
    pub yaw: f32,
    pub carried: Vec<IngredientKind>,
    pub carried_dish: Option<PlatedDish>,
    /// `"<table_id>/<seat_id>"` while seated.
    pub seated: Option<String>,
    pre_seat_position: Option<Vec3>,
    pub selected_ingredient: IngredientKind,
    pub view: RoomView,
    pub skin: String,
    pub connected: bool,
    pub session_token: String,
    pub last_input_seq: u64,
    pub last_seen_tick: u64,
    pub disconnect_tick: Option<u64>,
    pub toast_cooldown: u32,
    pub last_banquet_tick: Option<u64>,
}

/// Result of a successful join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinedPlayer {
    pub player_id: u64,
    pub session_token: String,
    pub view: RoomView,
    pub skin: String,
    pub theme_id: String,
}

/// Result of a successful reconnect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconnectedPlayer {
    pub player_id: u64,
    pub session_token: String,
    pub last_ack_tick: u64,
}

/// Client movement input (validated server-side).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveInput {
    pub seq: u64,
    pub move_x: f32,
    pub move_y: f32,
    pub yaw: f32,
    pub client_tick: u64,
}

/// Outcome of one authoritative interaction.
#[derive(Debug, Clone, PartialEq)]
pub struct InteractOutcome {
    pub event: GameEvent,
    /// Present for events that are broadcast as atmosphere (e.g. toast).
    pub atmosphere: Option<AtmosphereEvent>,
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum RoomError {
    #[error("房间已满（上限 {max} 人）")]
    RoomFull { max: usize },
    #[error("房间号不匹配")]
    WrongRoom,
    #[error("玩家名需为 1–{max} 个字符")]
    InvalidName { max: usize },
    #[error("玩家 {0} 不存在")]
    PlayerNotFound(u64),
    #[error("玩家 {player_id} 已断线，等待重连")]
    PlayerDisconnected { player_id: u64 },
    #[error("重连失败：{0}")]
    ReconnectFailed(String),
    #[error("输入无效：{0}")]
    InvalidInput(String),
    #[error("未知皮肤「{0}」")]
    UnknownSkin(String),
    #[error("未知地图主题「{0}」")]
    UnknownTheme(String),
    #[error("当前地图不允许视角「{0}」")]
    ViewNotAllowed(String),
    #[error("未知氛围事件「{0}」")]
    UnknownBanquetEvent(String),
    #[error("氛围事件冷却中，稍候再试")]
    BanquetCooldown,
    #[error("{0}")]
    Action(#[from] ActionError),
}

/// Multi-player authoritative kitchen room.
pub struct RoomSim {
    pub room_id: u64,
    pub map: MapDefinition,
    pub max_players: usize,
    pub reconnect_ticks: u64,
    pub tick: u64,
    pub players: BTreeMap<u64, RoomPlayer>,
    pub stations: BTreeMap<String, StationState>,
    pub table_dishes: Vec<(String, PlatedDish)>,
    pub theme_id: String,
    pub atmosphere_events: Vec<AtmosphereEvent>,
    pub last_recipe: Option<Recipe>,
    pub log: Vec<String>,
    /// Ambient passers-by (presentation only, never part of adjudication).
    pub ambient: AmbientSim,
    player_regions: BTreeMap<u64, String>,
    pending_region_changes: Vec<(u64, String)>,
    next_player_id: u64,
    next_event_id: u64,
    last_banquet_tick: Option<u64>,
    token_salt: u64,
    colliders: Vec<Aabb>,
    nav: NavGrid,
}

impl RoomSim {
    pub fn new(room_id: u64, map: MapDefinition, max_players: usize) -> Self {
        Self::with_salt(room_id, map, max_players, DEFAULT_TOKEN_SALT)
    }

    pub fn with_salt(
        room_id: u64,
        map: MapDefinition,
        max_players: usize,
        token_salt: u64,
    ) -> Self {
        let mut stations = BTreeMap::new();
        for station in &map.workstations {
            let state = match station.kind.as_str() {
                "pantry" => StationState::Pantry,
                "prep_table" => StationState::Prep {
                    item: None,
                    progress: 0,
                },
                "stove" => StationState::Stove {
                    item: None,
                    progress: 0,
                },
                "serving_counter" => StationState::Serving,
                _ => continue,
            };
            stations.insert(station.id.clone(), state);
        }
        let colliders = build_colliders(&map);
        let nav = NavGrid::with_colliders(&map, colliders.clone(), 0.35, PlayerBody::default());
        let ambient = AmbientSim::from_map(&map);
        let theme_id = map.theme_id.clone();
        Self {
            room_id,
            map,
            max_players: max_players.clamp(1, MAX_ROOM_PLAYERS),
            reconnect_ticks: DEFAULT_RECONNECT_TICKS,
            tick: 0,
            players: BTreeMap::new(),
            stations,
            table_dishes: Vec::new(),
            theme_id,
            atmosphere_events: Vec::new(),
            last_recipe: None,
            log: Vec::new(),
            ambient,
            player_regions: BTreeMap::new(),
            pending_region_changes: Vec::new(),
            next_player_id: 1,
            next_event_id: 1,
            last_banquet_tick: None,
            token_salt,
            colliders,
            nav,
        }
    }

    pub fn nav(&self) -> &NavGrid {
        &self.nav
    }

    pub fn colliders(&self) -> &[Aabb] {
        &self.colliders
    }

    pub fn available_themes(&self) -> Vec<String> {
        self.map.available_themes()
    }

    pub fn available_regions(&self) -> Vec<String> {
        self.map.region_ids()
    }

    pub fn available_skins(&self) -> Vec<String> {
        SKINS.iter().map(|skin| skin.id.to_string()).collect()
    }

    pub fn available_views(&self) -> Vec<String> {
        self.map.allowed_views.clone()
    }

    pub fn allowed_view(&self, view: RoomView) -> bool {
        self.map.allowed_views.iter().any(|v| v == view.as_str())
    }

    /// Authoritative zone id for a player derived from its current position.
    pub fn player_region(&self, player_id: u64) -> String {
        self.players
            .get(&player_id)
            .map(|player| self.map.region_id_at_or_default(player.position))
            .unwrap_or_else(|| "default".to_string())
    }

    /// Drain zone transitions detected by [`Self::tick`].
    pub fn take_region_changes(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.pending_region_changes)
    }

    /// Toggle festival visuals on ambient passers-by (no gameplay effect).
    pub fn set_festival_active(&mut self, active: bool) {
        self.ambient.set_festival_active(active);
    }

    /// AOI selection for large rooms: the viewer itself plus the nearest
    /// players within `radius`, capped at `max_entities`.
    pub fn visible_player_ids(&self, viewer_id: u64, radius: f32, max_entities: usize) -> Vec<u64> {
        let Some(viewer) = self.players.get(&viewer_id) else {
            return Vec::new();
        };
        if max_entities == 0 {
            return Vec::new();
        }
        let mut visible: Vec<u64> = vec![viewer_id];
        let mut others: Vec<(f32, u64)> = self
            .players
            .values()
            .filter(|player| player.id != viewer_id)
            .filter_map(|player| {
                let dx = player.position.x - viewer.position.x;
                let dz = player.position.z - viewer.position.z;
                let distance_sq = dx * dx + dz * dz;
                (distance_sq <= radius * radius).then_some((distance_sq, player.id))
            })
            .collect();
        others.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        for (_, id) in others {
            if visible.len() >= max_entities {
                break;
            }
            visible.push(id);
        }
        visible
    }

    fn make_token(&self, player_id: u64, name: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(
            format!(
                "{}:{}:{}:{}:{}",
                self.token_salt, self.room_id, player_id, self.tick, name
            )
            .as_bytes(),
        );
        format!("{:x}", hasher.finalize())
    }

    /// Add a new member. Capacity counts connected members plus members still
    /// inside their reconnect window.
    pub fn add_player(
        &mut self,
        name: &str,
        requested_view: Option<RoomView>,
        requested_skin: Option<&str>,
        requested_theme: Option<&str>,
    ) -> Result<JoinedPlayer, RoomError> {
        let name = name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_PLAYER_NAME_CHARS {
            return Err(RoomError::InvalidName {
                max: MAX_PLAYER_NAME_CHARS,
            });
        }
        self.prune_expired();
        if self.players.len() >= self.max_players {
            return Err(RoomError::RoomFull {
                max: self.max_players,
            });
        }
        let view = match requested_view {
            Some(view) => view,
            None => RoomView::parse(&self.map.default_view).unwrap_or(RoomView::ThirdPerson),
        };
        if !self.allowed_view(view) {
            return Err(RoomError::ViewNotAllowed(view.as_str().to_string()));
        }
        let skin = requested_skin.unwrap_or("chef_white").to_string();
        if skin_def(&skin).is_none() {
            return Err(RoomError::UnknownSkin(skin));
        }
        if let Some(theme) = requested_theme {
            if !self.map.allows_theme(theme) {
                return Err(RoomError::UnknownTheme(theme.to_string()));
            }
            self.theme_id = theme.to_string();
        }
        let player_id = self.next_player_id;
        self.next_player_id += 1;
        let session_token = self.make_token(player_id, &name);
        let spawn = &self.map.spawn_points[(player_id as usize - 1) % self.map.spawn_points.len()];
        let player = RoomPlayer {
            id: player_id,
            name,
            position: Vec3::from_array(spawn.position),
            yaw: spawn.yaw_deg.to_radians(),
            carried: Vec::new(),
            carried_dish: None,
            seated: None,
            pre_seat_position: None,
            selected_ingredient: IngredientKind::Cabbage,
            view,
            skin: skin.clone(),
            connected: true,
            session_token: session_token.clone(),
            last_input_seq: 0,
            last_seen_tick: self.tick,
            disconnect_tick: None,
            toast_cooldown: 0,
            last_banquet_tick: None,
        };
        self.players.insert(player_id, player);
        let region = self.player_region(player_id);
        self.player_regions.insert(player_id, region);
        Ok(JoinedPlayer {
            player_id,
            session_token,
            view,
            skin,
            theme_id: self.theme_id.clone(),
        })
    }

    /// Reattach to an existing member using its session token and reconnect window.
    pub fn reconnect(
        &mut self,
        player_id: u64,
        token: &str,
        last_ack_tick: u64,
    ) -> Result<ReconnectedPlayer, RoomError> {
        let Some(player) = self.players.get(&player_id) else {
            return Err(RoomError::ReconnectFailed("unknown player".into()));
        };
        if player.session_token != token {
            return Err(RoomError::ReconnectFailed("invalid session token".into()));
        }
        if player.connected {
            return Err(RoomError::ReconnectFailed(
                "player is already connected".into(),
            ));
        }
        if let Some(disconnect_tick) = player.disconnect_tick {
            if self.tick.saturating_sub(disconnect_tick) > self.reconnect_ticks {
                self.players.remove(&player_id);
                return Err(RoomError::ReconnectFailed(
                    "reconnect window expired".into(),
                ));
            }
        }
        let player = self.players.get_mut(&player_id).expect("checked above");
        player.connected = true;
        player.disconnect_tick = None;
        player.last_seen_tick = self.tick;
        Ok(ReconnectedPlayer {
            player_id,
            session_token: player.session_token.clone(),
            last_ack_tick,
        })
    }

    /// Mark a player disconnected but keep its state for the reconnect window.
    pub fn disconnect(&mut self, player_id: u64) -> bool {
        let Some(player) = self.players.get_mut(&player_id) else {
            return false;
        };
        player.connected = false;
        player.disconnect_tick = Some(self.tick);
        player.last_seen_tick = self.tick;
        true
    }

    /// Remove disconnected players whose reconnect window has elapsed.
    pub fn prune_expired(&mut self) -> Vec<u64> {
        let expired: Vec<u64> = self
            .players
            .iter()
            .filter(|(_, player)| {
                !player.connected
                    && player
                        .disconnect_tick
                        .map(|tick| self.tick.saturating_sub(tick) > self.reconnect_ticks)
                        .unwrap_or(false)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &expired {
            self.players.remove(id);
            self.player_regions.remove(id);
        }
        expired
    }

    fn connected_player_mut(&mut self, player_id: u64) -> Result<&mut RoomPlayer, RoomError> {
        let Some(player) = self.players.get_mut(&player_id) else {
            return Err(RoomError::PlayerNotFound(player_id));
        };
        if !player.connected {
            return Err(RoomError::PlayerDisconnected { player_id });
        }
        Ok(player)
    }

    fn player_view(&self, player_id: u64) -> Result<(Vec3, Option<String>), RoomError> {
        let Some(player) = self.players.get(&player_id) else {
            return Err(RoomError::PlayerNotFound(player_id));
        };
        if !player.connected {
            return Err(RoomError::PlayerDisconnected { player_id });
        }
        Ok((player.position, player.seated.clone()))
    }

    fn stand_up_player(player: &mut RoomPlayer) {
        if player.seated.take().is_some() {
            if let Some(pos) = player.pre_seat_position.take() {
                player.position = pos;
            }
        }
    }

    /// Apply one validated movement input for a fixed 30 Hz step.
    pub fn apply_input(&mut self, player_id: u64, input: MoveInput) -> Result<(), RoomError> {
        if input.seq == 0 {
            return Err(RoomError::InvalidInput("input seq must start at 1".into()));
        }
        if !input.move_x.is_finite() || !input.move_y.is_finite() || !input.yaw.is_finite() {
            return Err(RoomError::InvalidInput(
                "movement input contains non-finite numbers".into(),
            ));
        }
        let raw = Vec2::new(input.move_x, input.move_y);
        if raw.length() > 1.5 {
            return Err(RoomError::InvalidInput(format!(
                "movement input magnitude {:.3} exceeds 1.0",
                raw.length()
            )));
        }
        let now = self.tick;
        let colliders = &self.colliders;
        let Some(player) = self.players.get_mut(&player_id) else {
            return Err(RoomError::PlayerNotFound(player_id));
        };
        if !player.connected {
            return Err(RoomError::PlayerDisconnected { player_id });
        }
        if input.seq <= player.last_input_seq {
            return Err(RoomError::InvalidInput(format!(
                "stale input seq {} (last processed {})",
                input.seq, player.last_input_seq
            )));
        }
        let clamped = raw.clamp_length_max(1.0);
        player.yaw = input.yaw;
        if clamped.length_squared() >= 1e-4 {
            if player.seated.is_some() {
                Self::stand_up_player(player);
            }
            let forward = Vec3::new(-player.yaw.sin(), 0.0, -player.yaw.cos());
            let right = Vec3::new(player.yaw.cos(), 0.0, -player.yaw.sin());
            let delta = (forward * clamped.y + right * clamped.x) * PLAYER_SPEED * FIXED_DT;
            let result =
                move_and_slide_xz(player.position, delta, &PlayerBody::default(), colliders);
            player.position = result.position;
        }
        player.last_input_seq = input.seq;
        player.last_seen_tick = now;
        Ok(())
    }

    pub fn select_ingredient(
        &mut self,
        player_id: u64,
        kind: IngredientKind,
    ) -> Result<(), RoomError> {
        let player = self.connected_player_mut(player_id)?;
        player.selected_ingredient = kind;
        Ok(())
    }

    pub fn set_view(&mut self, player_id: u64, view: RoomView) -> Result<(), RoomError> {
        if !self.allowed_view(view) {
            return Err(RoomError::ViewNotAllowed(view.as_str().to_string()));
        }
        let player = self.connected_player_mut(player_id)?;
        player.view = view;
        Ok(())
    }

    pub fn select_skin(&mut self, player_id: u64, skin: &str) -> Result<(), RoomError> {
        if skin_def(skin).is_none() {
            return Err(RoomError::UnknownSkin(skin.to_string()));
        }
        let player = self.connected_player_mut(player_id)?;
        player.skin = skin.to_string();
        Ok(())
    }

    pub fn select_theme(&mut self, player_id: u64, theme: &str) -> Result<(), RoomError> {
        if !self.map.allows_theme(theme) {
            return Err(RoomError::UnknownTheme(theme.to_string()));
        }
        self.connected_player_mut(player_id)?;
        self.theme_id = theme.to_string();
        Ok(())
    }

    fn nearest_interaction_point(&self, position: Vec3) -> Option<&InteractionPointDef> {
        self.map
            .interaction_points
            .iter()
            .filter(|point| point_in_range(position, point))
            .min_by(|a, b| {
                point_distance(position, a)
                    .partial_cmp(&point_distance(position, b))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.id.cmp(&b.id))
            })
    }

    fn station_target<'a>(
        &'a self,
        point: &'a InteractionPointDef,
    ) -> Result<&'a str, ActionError> {
        point
            .target_id
            .as_deref()
            .filter(|id| self.stations.contains_key(*id))
            .ok_or(ActionError::MissingTarget)
    }

    fn prep_chopped_id(&self) -> Option<String> {
        self.stations.iter().find_map(|(id, state)| match state {
            StationState::Prep {
                item: Some(item), ..
            } if item.chopped => Some(id.clone()),
            _ => None,
        })
    }

    fn stove_id(&self) -> Option<String> {
        self.stations.iter().find_map(|(id, state)| match state {
            StationState::Stove { .. } => Some(id.clone()),
            _ => None,
        })
    }

    /// Perform the contextual interaction for `player_id`, optionally naming an
    /// explicit interaction point. The server validates the real distance from
    /// the player's authoritative position.
    pub fn apply_interact(
        &mut self,
        player_id: u64,
        point_id: Option<&str>,
        expected_distance: Option<f32>,
    ) -> Result<InteractOutcome, RoomError> {
        if let Some(expected) = expected_distance {
            if !expected.is_finite() || expected < 0.0 {
                return Err(RoomError::InvalidInput(
                    "expected_distance must be a finite non-negative number".into(),
                ));
            }
        }
        let (position, seated) = self.player_view(player_id)?;
        let point = match point_id {
            Some(id) => {
                let point = self.map.interaction_point(id).cloned().ok_or_else(|| {
                    RoomError::InvalidInput(format!("unknown interaction point `{id}`"))
                })?;
                if !point_in_range(position, &point) {
                    return Err(ActionError::NoInteractableInRange {
                        position: position.to_array(),
                    }
                    .into());
                }
                point
            }
            None => self.nearest_interaction_point(position).cloned().ok_or(
                ActionError::NoInteractableInRange {
                    position: position.to_array(),
                },
            )?,
        };

        if seated.is_some() {
            return match point.kind.as_str() {
                "toast" => self.do_toast(player_id),
                "sit" => {
                    let player = self.connected_player_mut(player_id)?;
                    Self::stand_up_player(player);
                    Ok(InteractOutcome {
                        event: GameEvent::StoodUp,
                        atmosphere: None,
                    })
                }
                _ => Err(ActionError::NotAtTable.into()),
            };
        }

        let event = match point.kind.as_str() {
            "pick" => self.do_pick(player_id, &point)?,
            "chop" => self.do_chop(player_id, &point)?,
            "cook" => self.do_cook(player_id, &point)?,
            "plate" => self.do_plate(player_id, &point)?,
            "serve" => self.do_serve(player_id, &point)?,
            "sit" => self.do_sit(player_id, &point)?,
            "toast" => return Err(ActionError::NotSeated.into()),
            other => {
                return Err(ActionError::UnsupportedInteraction(other.to_string()).into());
            }
        };
        self.record(&event);
        Ok(InteractOutcome {
            event,
            atmosphere: None,
        })
    }

    fn record(&mut self, event: &GameEvent) {
        self.log.push(event.message());
        if self.log.len() > 12 {
            let overflow = self.log.len() - 12;
            self.log.drain(0..overflow);
        }
    }

    fn do_pick(
        &mut self,
        player_id: u64,
        point: &InteractionPointDef,
    ) -> Result<GameEvent, ActionError> {
        let station_id = self.station_target(point)?;
        if !matches!(self.stations.get(station_id), Some(StationState::Pantry)) {
            return Err(ActionError::MissingTarget);
        }
        let player = self
            .connected_player_mut(player_id)
            .map_err(|_| ActionError::MissingTarget)?;
        if player.carried_dish.is_some() {
            return Err(ActionError::HandsBusy);
        }
        if player.carried.len() >= MAX_CARRIED {
            return Err(ActionError::CarriedFull);
        }
        let kind = player.selected_ingredient;
        player.carried.push(kind);
        Ok(GameEvent::IngredientPicked { kind })
    }

    fn do_chop(
        &mut self,
        player_id: u64,
        point: &InteractionPointDef,
    ) -> Result<GameEvent, ActionError> {
        let station_id = self.station_target(point)?.to_string();
        match self.stations.get(&station_id) {
            Some(StationState::Prep { item: None, .. }) => {}
            Some(StationState::Prep {
                item: Some(item), ..
            }) => {
                return Err(if item.chopped {
                    ActionError::AlreadyChopped
                } else {
                    ActionError::ChoppingInProgress
                });
            }
            _ => return Err(ActionError::MissingTarget),
        }
        let player = self
            .connected_player_mut(player_id)
            .map_err(|_| ActionError::MissingTarget)?;
        if player.carried_dish.is_some() {
            return Err(ActionError::HandsBusy);
        }
        if player.carried.is_empty() {
            return Err(ActionError::NothingToPlace);
        }
        let ingredients = std::mem::take(&mut player.carried);
        self.stations.insert(
            station_id,
            StationState::Prep {
                item: Some(PrepItem {
                    ingredients: ingredients.clone(),
                    chopped: false,
                }),
                progress: 0,
            },
        );
        Ok(GameEvent::IngredientsPlaced { ingredients })
    }

    fn do_cook(
        &mut self,
        player_id: u64,
        point: &InteractionPointDef,
    ) -> Result<GameEvent, ActionError> {
        let station_id = self.station_target(point)?.to_string();
        match self.stations.get(&station_id) {
            Some(StationState::Stove { item: None, .. }) => {}
            Some(StationState::Stove {
                item: Some(item), ..
            }) => {
                return Err(if item.cooked {
                    ActionError::StoveHasCookedDish
                } else {
                    ActionError::CookingInProgress
                });
            }
            _ => return Err(ActionError::MissingTarget),
        }
        self.connected_player_mut(player_id)
            .map_err(|_| ActionError::MissingTarget)?;
        let Some(prep_id) = self.prep_chopped_id() else {
            return Err(ActionError::NeedChoppedIngredients);
        };
        let ingredients = match self.stations.get_mut(&prep_id) {
            Some(StationState::Prep { item, progress }) => {
                let taken = item.take().expect("prep item exists");
                *progress = 0;
                taken.ingredients
            }
            _ => return Err(ActionError::NeedChoppedIngredients),
        };
        self.stations.insert(
            station_id,
            StationState::Stove {
                item: Some(WokItem {
                    ingredients: ingredients.clone(),
                    cooked: false,
                }),
                progress: 0,
            },
        );
        Ok(GameEvent::CookingStarted { ingredients })
    }

    fn do_plate(
        &mut self,
        player_id: u64,
        point: &InteractionPointDef,
    ) -> Result<GameEvent, ActionError> {
        let station_id = self.station_target(point)?.to_string();
        if !matches!(self.stations.get(&station_id), Some(StationState::Serving)) {
            return Err(ActionError::MissingTarget);
        }
        {
            let player = self
                .connected_player_mut(player_id)
                .map_err(|_| ActionError::MissingTarget)?;
            if player.carried_dish.is_some() {
                return Err(ActionError::HandsBusy);
            }
        }
        let Some(stove_id) = self.stove_id() else {
            return Err(ActionError::NothingToCook);
        };
        let ingredients = match self.stations.get(&stove_id) {
            Some(StationState::Stove {
                item: Some(item), ..
            }) => {
                if !item.cooked {
                    return Err(ActionError::NotCookedYet);
                }
                item.ingredients.clone()
            }
            _ => return Err(ActionError::NothingToCook),
        };
        let recipe =
            generate_recipe(&ingredients).map_err(|err| ActionError::Recipe(err.to_string()))?;
        let name = recipe.name.clone();
        self.last_recipe = Some(recipe.clone());
        self.connected_player_mut(player_id)
            .map_err(|_| ActionError::MissingTarget)?
            .carried_dish = Some(PlatedDish {
            recipe,
            plated_tick: self.tick,
        });
        self.stations.insert(
            stove_id,
            StationState::Stove {
                item: None,
                progress: 0,
            },
        );
        Ok(GameEvent::DishPlated { name })
    }

    fn do_serve(
        &mut self,
        player_id: u64,
        point: &InteractionPointDef,
    ) -> Result<GameEvent, ActionError> {
        let table_id = point.target_id.clone().ok_or(ActionError::MissingTarget)?;
        let dish = {
            let player = self
                .connected_player_mut(player_id)
                .map_err(|_| ActionError::MissingTarget)?;
            player
                .carried_dish
                .take()
                .ok_or(ActionError::DishNotCarried)?
        };
        let name = dish.recipe.name.clone();
        self.table_dishes.push((table_id.clone(), dish));
        Ok(GameEvent::DishServed { name, table_id })
    }

    fn do_sit(
        &mut self,
        player_id: u64,
        point: &InteractionPointDef,
    ) -> Result<GameEvent, ActionError> {
        let table_id = point.target_id.clone().ok_or(ActionError::MissingTarget)?;
        let table = self
            .map
            .table(&table_id)
            .ok_or(ActionError::MissingTarget)?
            .clone();
        let (position, _) = self
            .player_view(player_id)
            .map_err(|_| ActionError::MissingTarget)?;
        let occupied: BTreeSet<String> = self
            .players
            .values()
            .filter(|player| player.id != player_id)
            .filter_map(|player| player.seated.clone())
            .collect();
        let mut seats: Vec<_> = table.seats.iter().collect();
        seats.sort_by(|a, b| {
            let da = Vec3::from_array(a.position).distance(position);
            let db = Vec3::from_array(b.position).distance(position);
            da.partial_cmp(&db)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.id.cmp(&b.id))
        });
        let Some(seat) = seats
            .into_iter()
            .find(|seat| !occupied.contains(&format!("{table_id}/{}", seat.id)))
            .cloned()
        else {
            return Err(ActionError::SeatTaken);
        };
        let player = self
            .connected_player_mut(player_id)
            .map_err(|_| ActionError::MissingTarget)?;
        player.pre_seat_position = Some(player.position);
        player.position = Vec3::from_array(seat.position);
        player.yaw = seat.yaw_deg.to_radians();
        let seat_id = format!("{table_id}/{}", seat.id);
        player.seated = Some(seat_id.clone());
        Ok(GameEvent::Seated { seat_id })
    }

    fn do_toast(&mut self, player_id: u64) -> Result<InteractOutcome, RoomError> {
        let table_id = {
            let player = self.connected_player_mut(player_id)?;
            let Some(seated) = player.seated.as_ref() else {
                return Err(ActionError::NotSeated.into());
            };
            if player.toast_cooldown > 0 {
                return Err(ActionError::ToastCooldown.into());
            }
            player.toast_cooldown = TOAST_COOLDOWN_TICKS;
            seated.split('/').next().unwrap_or_default().to_string()
        };
        let event = GameEvent::Toast {
            table_id: table_id.clone(),
        };
        let atmosphere =
            self.push_atmosphere("toast", Some(table_id), player_id, "举杯相邀，满堂生辉");
        self.record(&event);
        Ok(InteractOutcome {
            event,
            atmosphere: Some(atmosphere),
        })
    }

    fn push_atmosphere(
        &mut self,
        kind: &str,
        table_id: Option<String>,
        player_id: u64,
        message: &str,
    ) -> AtmosphereEvent {
        let event = AtmosphereEvent {
            event_id: self.next_event_id,
            kind: kind.to_string(),
            table_id,
            player_id,
            tick: self.tick,
            message: message.to_string(),
        };
        self.next_event_id += 1;
        self.atmosphere_events.push(event.clone());
        if self.atmosphere_events.len() > MAX_ATMOSPHERE_HISTORY {
            let overflow = self.atmosphere_events.len() - MAX_ATMOSPHERE_HISTORY;
            self.atmosphere_events.drain(0..overflow);
        }
        self.ambient.on_atmosphere(kind);
        event
    }

    /// Request a banquet/atmosphere intent (开席/共食/散席/庆祝) with per-player
    /// and per-room throttling. Intents are descriptive only — no completion
    /// threshold, score or reward is computed.
    pub fn request_banquet(
        &mut self,
        player_id: u64,
        kind: &str,
        table_id: Option<&str>,
    ) -> Result<AtmosphereEvent, RoomError> {
        if !BANQUET_KINDS.contains(&kind) {
            return Err(RoomError::UnknownBanquetEvent(kind.to_string()));
        }
        let table_id = match table_id {
            Some(id) => {
                if self.map.table(id).is_none() {
                    return Err(RoomError::InvalidInput(format!("unknown table `{id}`")));
                }
                id.to_string()
            }
            None => self
                .map
                .banquet_tables
                .first()
                .map(|table| table.id.clone())
                .unwrap_or_default(),
        };
        let now = self.tick;
        {
            let player = self.connected_player_mut(player_id)?;
            if let Some(last) = player.last_banquet_tick {
                if now < last.saturating_add(BANQUET_PLAYER_COOLDOWN_TICKS) {
                    return Err(RoomError::BanquetCooldown);
                }
            }
        }
        if let Some(last) = self.last_banquet_tick {
            if now < last.saturating_add(BANQUET_ROOM_COOLDOWN_TICKS) {
                return Err(RoomError::BanquetCooldown);
            }
        }
        let message = match kind {
            "open" => "开席：众人入座，堂内灯火渐暖。",
            "together" => "共食：一桌佳肴，众人同享。",
            "close" => "散席：茶余饭后，余味悠长。",
            "celebrate" => "庆祝：满堂欢声，举杯同贺。",
            _ => return Err(RoomError::UnknownBanquetEvent(kind.to_string())),
        };
        self.last_banquet_tick = Some(now);
        self.connected_player_mut(player_id)?.last_banquet_tick = Some(now);
        Ok(self.push_atmosphere(kind, Some(table_id), player_id, message))
    }

    /// Advance one fixed tick: cooldowns, station progress and expiry pruning.
    pub fn tick(&mut self) -> Vec<GameEvent> {
        self.tick += 1;
        self.prune_expired();
        let mut events = Vec::new();
        for player in self.players.values_mut() {
            if player.toast_cooldown > 0 {
                player.toast_cooldown -= 1;
            }
            if player.connected {
                player.last_seen_tick = self.tick;
            }
        }
        for state in self.stations.values_mut() {
            match state {
                StationState::Prep {
                    item: Some(item),
                    progress,
                } if !item.chopped => {
                    *progress += 1;
                    if *progress >= CHOP_TICKS {
                        item.chopped = true;
                        events.push(GameEvent::Chopped {
                            ingredients: item.ingredients.clone(),
                        });
                    }
                }
                StationState::Stove {
                    item: Some(item),
                    progress,
                } if !item.cooked => {
                    *progress += 1;
                    if *progress >= COOK_TICKS {
                        item.cooked = true;
                        events.push(GameEvent::Cooked {
                            ingredients: item.ingredients.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        for event in &events {
            self.record(event);
        }
        // Zone transitions (position-derived, server authoritative).
        let transitions: Vec<(u64, String)> = self
            .players
            .values()
            .filter(|player| player.connected)
            .filter_map(|player| {
                let region = self.map.region_id_at_or_default(player.position);
                let changed = self
                    .player_regions
                    .get(&player.id)
                    .map(|current| current != &region)
                    .unwrap_or(true);
                changed.then_some((player.id, region))
            })
            .collect();
        for (player_id, region) in transitions {
            self.player_regions.insert(player_id, region.clone());
            self.pending_region_changes.push((player_id, region));
        }
        // Ambient passers-by animate independently of authoritative state.
        self.ambient.tick(&self.map);
        events
    }

    /// Canonical textual state for deterministic replay hashing.
    pub fn state_canonical(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "room={};tick={};theme={};",
            self.room_id, self.tick, self.theme_id
        ));
        for player in self.players.values() {
            out.push_str(&format!(
                "p{}={}({:.6},{:.6},{:.6}) yaw={:.6} view={} skin={} conn={} carried={:?} dish={} seat={:?} seq={};",
                player.id,
                player.name,
                player.position.x,
                player.position.y,
                player.position.z,
                player.yaw,
                player.view.as_str(),
                player.skin,
                player.connected,
                player.carried,
                player
                    .carried_dish
                    .as_ref()
                    .map(|d| d.recipe.id.as_str())
                    .unwrap_or("-"),
                player.seated,
                player.last_input_seq,
            ));
        }
        for (id, state) in &self.stations {
            out.push_str(&format!("station:{id}={state:?};"));
        }
        for (table, dish) in &self.table_dishes {
            out.push_str(&format!("dish:{table}={};", dish.recipe.id));
        }
        for event in &self.atmosphere_events {
            out.push_str(&format!(
                "atmo:{}:{}:{}:{};",
                event.event_id, event.kind, event.player_id, event.tick
            ));
        }
        for npc in &self.ambient.npcs {
            out.push_str(&format!(
                "amb:{}:{}:{:.3}:{:.3}:{:.3};",
                npc.id,
                npc.state.as_str(),
                npc.position.x,
                npc.position.z,
                npc.yaw
            ));
        }
        out
    }

    pub fn state_fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.state_canonical().as_bytes());
        hex::encode(hasher.finalize())
    }
}

fn point_distance(position: Vec3, point: &InteractionPointDef) -> f32 {
    let p = Vec3::from_array(point.position);
    let d = p - position;
    (d.x * d.x + d.z * d.z).sqrt()
}

fn point_in_range(position: Vec3, point: &InteractionPointDef) -> bool {
    point_distance(position, point) <= point.radius + 0.05
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn map() -> MapDefinition {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        MapDefinition::load(root.join("maps/basic_kitchen.json")).unwrap()
    }

    fn room_with_max(max: usize) -> RoomSim {
        RoomSim::new(1, map(), max)
    }

    fn next_seq(room: &RoomSim, player_id: u64) -> u64 {
        room.players[&player_id].last_input_seq + 1
    }

    fn walk_to(room: &mut RoomSim, player_id: u64, target: Vec3, max_ticks: usize) -> bool {
        let path = {
            let nav = room.nav();
            nav.find_path(room.players[&player_id].position, target)
        };
        let Some(waypoints) = path else {
            return false;
        };
        for waypoint in waypoints {
            for _ in 0..max_ticks {
                let delta = waypoint - room.players[&player_id].position;
                let dist = Vec2::new(delta.x, delta.z).length();
                if dist < 0.08 {
                    break;
                }
                let yaw = (-delta.x).atan2(-delta.z);
                let seq = next_seq(room, player_id);
                room.apply_input(
                    player_id,
                    MoveInput {
                        seq,
                        move_x: 0.0,
                        move_y: 1.0,
                        yaw,
                        client_tick: room.tick,
                    },
                )
                .unwrap();
                room.tick();
            }
        }
        let delta = target - room.players[&player_id].position;
        Vec2::new(delta.x, delta.z).length() < 0.35
    }

    fn walk_near(room: &mut RoomSim, player_id: u64, point_id: &str) -> Vec3 {
        let point = room.map.interaction_point(point_id).unwrap().clone();
        let target = Vec3::from_array(point.position);
        let colliders = room.colliders().to_vec();
        let body = PlayerBody::default();
        let player_position = room.players[&player_id].position;
        let mut spot: Option<Vec3> = None;
        'outer: for ring in [0.35f32, 0.55, 0.75, 0.95, 1.15] {
            for step in 0..32 {
                let angle = step as f32 / 32.0 * std::f32::consts::TAU;
                let candidate = Vec3::new(
                    target.x + angle.cos() * ring,
                    0.0,
                    target.z + angle.sin() * ring,
                );
                if candidate.distance(target) > point.radius - 0.05 {
                    continue;
                }
                let probe = body.aabb(candidate);
                if colliders.iter().any(|c| probe.intersects(c)) {
                    continue;
                }
                let mut best_point: Option<(f32, &str)> = None;
                for p in &room.map.interaction_points {
                    let pp = Vec3::from_array(p.position);
                    let d = Vec2::new(pp.x - candidate.x, pp.z - candidate.z).length();
                    if d <= p.radius + 0.05 {
                        let better = match best_point {
                            None => true,
                            Some((bd, bid)) => {
                                d < bd - 1e-6 || ((d - bd).abs() <= 1e-6 && p.id.as_str() < bid)
                            }
                        };
                        if better {
                            best_point = Some((d, p.id.as_str()));
                        }
                    }
                }
                if best_point.map(|(_, id)| id == point_id).unwrap_or(false) {
                    spot = Some(candidate);
                    break 'outer;
                }
            }
        }
        let _ = player_position;
        let spot = spot.unwrap_or_else(|| {
            assert!(
                walk_to(room, player_id, target, 800),
                "cannot walk to {point_id} at {target:?}"
            );
            target
        });
        assert!(
            walk_to(room, player_id, spot, 800),
            "cannot walk to spot for {point_id} at {spot:?}"
        );
        spot
    }

    #[test]
    fn join_capacity_validation_and_defaults() {
        let mut room = room_with_max(4);
        let names = ["阿福", "阿寿", "阿喜", "阿禄"];
        let mut tokens = BTreeSet::new();
        for (i, name) in names.iter().enumerate() {
            let joined = room.add_player(name, None, None, None).unwrap();
            assert_eq!(joined.player_id, i as u64 + 1);
            assert_eq!(joined.view, RoomView::ThirdPerson);
            assert_eq!(joined.skin, "chef_white");
            assert_eq!(joined.theme_id, "default");
            assert_eq!(joined.session_token.len(), 64);
            assert!(tokens.insert(joined.session_token));
        }
        assert_eq!(
            room.add_player("第五人", None, None, None),
            Err(RoomError::RoomFull { max: 4 })
        );
        assert!(matches!(
            room.add_player("  ", None, None, None),
            Err(RoomError::InvalidName { .. })
        ));
        assert!(matches!(
            room.add_player(&"名".repeat(MAX_PLAYER_NAME_CHARS + 1), None, None, None),
            Err(RoomError::InvalidName { .. })
        ));
        assert!(matches!(
            room.add_player("x", Some(RoomView::TopDown), None, None),
            Err(RoomError::RoomFull { max: 4 })
        ));
        let mut single = room_with_max(1);
        let joined = single
            .add_player("x", Some(RoomView::TopDown), Some("chef_red"), None)
            .unwrap();
        assert_eq!(joined.view, RoomView::TopDown);
        assert_eq!(joined.skin, "chef_red");
        // Capacity includes reconnecting members; prune frees slots later.
        assert_eq!(
            single.add_player("x2", None, None, None),
            Err(RoomError::RoomFull { max: 1 })
        );
    }

    #[test]
    fn invalid_view_skin_theme_are_rejected() {
        let mut room = room_with_max(8);
        assert_eq!(
            room.add_player(
                "a",
                Some(RoomView::TopDown),
                Some("chef_jade"),
                Some("farm_banquet")
            )
            .unwrap()
            .theme_id,
            "farm_banquet"
        );
        assert_eq!(
            room.add_player("b", None, Some("chef_neon"), None),
            Err(RoomError::UnknownSkin("chef_neon".into()))
        );
        assert_eq!(
            room.add_player("b", None, None, Some("cyber_banquet")),
            Err(RoomError::UnknownTheme("cyber_banquet".into()))
        );
        assert_eq!(room.theme_id, "farm_banquet");
        // Map validation still rejects unsupported views at config level; a
        // player request is validated against the map's allowed view list.
        let mut restricted_map = map();
        restricted_map.allowed_views = vec!["third_person".into()];
        restricted_map.default_view = "third_person".into();
        let mut restricted = RoomSim::new(2, restricted_map, 2);
        assert_eq!(
            restricted.add_player("a", Some(RoomView::FirstPerson), None, None),
            Err(RoomError::ViewNotAllowed("first_person".into()))
        );
        let joined = restricted.add_player("a", None, None, None).unwrap();
        assert_eq!(
            restricted.set_view(joined.player_id, RoomView::TopDown),
            Err(RoomError::ViewNotAllowed("top_down".into()))
        );
        assert!(restricted
            .set_view(joined.player_id, RoomView::ThirdPerson)
            .is_ok());
    }

    #[test]
    fn movement_input_is_server_authoritative() {
        let mut room = room_with_max(8);
        let player = room.add_player("阿福", None, None, None).unwrap();
        let id = player.player_id;
        let start = room.players[&id].position;

        // Forward input at yaw 0 moves along -Z for one fixed tick.
        room.apply_input(
            id,
            MoveInput {
                seq: 1,
                move_x: 0.0,
                move_y: 1.0,
                yaw: 0.0,
                client_tick: 0,
            },
        )
        .unwrap();
        let moved = start.distance(room.players[&id].position);
        let max_step = PLAYER_SPEED * FIXED_DT;
        assert!((moved - max_step).abs() < 1e-4, "moved {moved}");
        assert!(room.players[&id].position.z < start.z);

        // Oversized, non-finite, zero and stale inputs are rejected.
        for (seq, mx, my, yaw) in [
            (2, 2.0, 0.0, 0.0),
            (2, f32::NAN, 0.0, 0.0),
            (2, 0.0, 0.0, f32::INFINITY),
            (0, 0.0, 1.0, 0.0),
            (1, 0.0, 1.0, 0.0),
        ] {
            let err = room
                .apply_input(
                    id,
                    MoveInput {
                        seq,
                        move_x: mx,
                        move_y: my,
                        yaw,
                        client_tick: 0,
                    },
                )
                .unwrap_err();
            assert!(matches!(err, RoomError::InvalidInput(_)), "{err:?}");
        }
        assert_eq!(room.players[&id].last_input_seq, 1);

        // Diagonal input is clamped to unit length, never faster than walking speed.
        let before = room.players[&id].position;
        room.apply_input(
            id,
            MoveInput {
                seq: 2,
                move_x: 1.0,
                move_y: 1.0,
                yaw: 0.0,
                client_tick: 0,
            },
        )
        .unwrap();
        let step = before.distance(room.players[&id].position);
        assert!(step <= max_step + 1e-4, "diagonal step {step}");

        // Unknown player / disconnected player cannot move.
        assert!(matches!(
            room.apply_input(
                99,
                MoveInput {
                    seq: 1,
                    move_x: 0.0,
                    move_y: 1.0,
                    yaw: 0.0,
                    client_tick: 0,
                }
            ),
            Err(RoomError::PlayerNotFound(99))
        ));
        room.disconnect(id);
        assert_eq!(
            room.apply_input(
                id,
                MoveInput {
                    seq: 3,
                    move_x: 0.0,
                    move_y: 1.0,
                    yaw: 0.0,
                    client_tick: 0,
                }
            ),
            Err(RoomError::PlayerDisconnected { player_id: id })
        );
    }

    #[test]
    fn two_players_run_the_shared_loop_and_are_adjudicated() {
        let mut room = room_with_max(8);
        let a = room.add_player("阿福", None, None, None).unwrap().player_id;
        let b = room.add_player("阿寿", None, None, None).unwrap().player_id;

        // Out-of-range interactions are rejected using authoritative distance.
        let far = room
            .apply_interact(b, Some("pick_pantry"), Some(0.5))
            .unwrap_err();
        assert!(matches!(
            far,
            RoomError::Action(ActionError::NoInteractableInRange { .. })
        ));
        assert!(matches!(
            room.apply_interact(a, Some("does_not_exist"), None),
            Err(RoomError::InvalidInput(_))
        ));
        assert!(matches!(
            room.apply_interact(a, None, Some(f32::NAN)),
            Err(RoomError::InvalidInput(_))
        ));

        // A picks two ingredients.
        walk_near(&mut room, a, "pick_pantry");
        room.select_ingredient(a, IngredientKind::Cabbage).unwrap();
        let picked = room.apply_interact(a, Some("pick_pantry"), None).unwrap();
        assert_eq!(
            picked.event,
            GameEvent::IngredientPicked {
                kind: IngredientKind::Cabbage
            }
        );
        room.select_ingredient(a, IngredientKind::Chicken).unwrap();
        room.apply_interact(a, Some("pick_pantry"), None).unwrap();

        // A places them on the prep table; progress advances via room ticks.
        walk_near(&mut room, a, "chop_prep");
        assert!(matches!(
            room.apply_interact(a, Some("chop_prep"), None)
                .unwrap()
                .event,
            GameEvent::IngredientsPlaced { .. }
        ));
        assert_eq!(
            room.apply_interact(a, Some("chop_prep"), None).unwrap_err(),
            RoomError::Action(ActionError::ChoppingInProgress)
        );
        let mut chopped = false;
        for _ in 0..CHOP_TICKS + 2 {
            for event in room.tick() {
                if matches!(event, GameEvent::Chopped { .. }) {
                    chopped = true;
                }
            }
        }
        assert!(chopped);

        // A moves the chopped ingredients to the stove and cooks.
        walk_near(&mut room, a, "cook_stove");
        assert!(matches!(
            room.apply_interact(a, Some("cook_stove"), None)
                .unwrap()
                .event,
            GameEvent::CookingStarted { .. }
        ));
        let mut cooked = false;
        for _ in 0..COOK_TICKS + 2 {
            for event in room.tick() {
                if matches!(event, GameEvent::Cooked { .. }) {
                    cooked = true;
                }
            }
        }
        assert!(cooked);

        // B plates and serves the dish A cooked (shared kitchen).
        walk_near(&mut room, b, "plate_counter");
        let plated = room.apply_interact(b, Some("plate_counter"), None).unwrap();
        assert_eq!(
            plated.event,
            GameEvent::DishPlated {
                name: "白菜鸡肉清炖".into()
            }
        );
        assert_eq!(
            room.apply_interact(b, Some("plate_counter"), None)
                .unwrap_err(),
            RoomError::Action(ActionError::HandsBusy)
        );
        walk_near(&mut room, b, "serve_table_1");
        let served = room.apply_interact(b, Some("serve_table_1"), None).unwrap();
        assert!(matches!(served.event, GameEvent::DishServed { .. }));
        assert_eq!(room.table_dishes.len(), 1);
        assert_eq!(room.table_dishes[0].1.recipe.name, "白菜鸡肉清炖");

        // B sits and toasts; the toast emits an atmosphere event.
        walk_near(&mut room, b, "sit_north");
        let seated = room.apply_interact(b, Some("sit_north"), None).unwrap();
        assert!(matches!(seated.event, GameEvent::Seated { .. }));
        assert!(room.players[&b].seated.is_some());
        let toast = room.apply_interact(b, Some("toast_table_1"), None).unwrap();
        assert!(matches!(toast.event, GameEvent::Toast { .. }));
        let atmo = toast.atmosphere.expect("toast emits atmosphere");
        assert_eq!(atmo.kind, "toast");
        assert_eq!(
            room.apply_interact(b, Some("toast_table_1"), None)
                .unwrap_err(),
            RoomError::Action(ActionError::ToastCooldown)
        );

        // A sits at the same table; the occupied seat is skipped.
        walk_near(&mut room, a, "sit_south");
        let seated_a = room.apply_interact(a, Some("sit_south"), None).unwrap();
        assert!(matches!(seated_a.event, GameEvent::Seated { .. }));
        assert_ne!(room.players[&a].seated, room.players[&b].seated);

        // Banquet intents are throttled per player (3 s) and per room (1 s).
        let open = room.request_banquet(a, "open", Some("table_1")).unwrap();
        assert_eq!(open.kind, "open");
        assert_eq!(
            room.request_banquet(a, "together", None).unwrap_err(),
            RoomError::BanquetCooldown
        );
        for _ in 0..BANQUET_PLAYER_COOLDOWN_TICKS {
            room.tick();
        }
        let together = room.request_banquet(a, "together", None).unwrap();
        assert_eq!(together.kind, "together");
        assert_eq!(
            room.request_banquet(a, "invalid", None).unwrap_err(),
            RoomError::UnknownBanquetEvent("invalid".into())
        );
        assert_eq!(
            room.request_banquet(a, "mate", Some("no_table"))
                .unwrap_err(),
            RoomError::UnknownBanquetEvent("mate".into())
        );
        assert!(matches!(
            room.request_banquet(a, "close", Some("no_table")),
            Err(RoomError::InvalidInput(_))
        ));
        let kinds: Vec<&str> = room
            .atmosphere_events
            .iter()
            .map(|event| event.kind.as_str())
            .collect();
        assert!(kinds.contains(&"toast"));
        assert!(kinds.contains(&"open"));
        assert!(kinds.contains(&"together"));
    }

    #[test]
    fn state_sync_and_reconnect_preserve_authoritative_state() {
        let mut room = room_with_max(1);
        let joined = room
            .add_player("阿福", None, Some("chef_jade"), None)
            .unwrap();
        let id = joined.player_id;
        room.set_view(id, RoomView::TopDown).unwrap();
        room.apply_input(
            id,
            MoveInput {
                seq: 1,
                move_x: 0.0,
                move_y: 1.0,
                yaw: 0.0,
                client_tick: 0,
            },
        )
        .unwrap();
        room.select_skin(id, "chef_gold").unwrap();
        room.select_theme(id, "tang_banquet").unwrap();
        assert_eq!(room.players[&id].view, RoomView::TopDown);
        assert_eq!(room.players[&id].skin, "chef_gold");
        assert_eq!(room.theme_id, "tang_banquet");
        assert_eq!(
            room.select_skin(id, "missing"),
            Err(RoomError::UnknownSkin("missing".into()))
        );
        assert_eq!(
            room.select_theme(id, "missing"),
            Err(RoomError::UnknownTheme("missing".into()))
        );
        let position = room.players[&id].position;

        room.disconnect(id);
        assert!(!room.players[&id].connected);
        assert!(room.add_player("阿寿", None, None, None).is_err());
        assert!(matches!(
            room.reconnect(id, "wrong-token", 0),
            Err(RoomError::ReconnectFailed(_))
        ));
        let resumed = room.reconnect(id, &joined.session_token, 7).unwrap();
        assert_eq!(resumed.player_id, id);
        assert_eq!(resumed.last_ack_tick, 7);
        assert!(room.players[&id].connected);
        assert_eq!(room.players[&id].position, position);
        assert_eq!(room.players[&id].view, RoomView::TopDown);
        assert_eq!(room.players[&id].skin, "chef_gold");
        assert_eq!(room.theme_id, "tang_banquet");
        // Already connected cannot reconnect again.
        assert!(matches!(
            room.reconnect(id, &joined.session_token, 8),
            Err(RoomError::ReconnectFailed(_))
        ));

        // Window expiry removes the member and frees the slot.
        room.disconnect(id);
        for _ in 0..room.reconnect_ticks + 1 {
            room.tick();
        }
        assert!(matches!(
            room.reconnect(id, &joined.session_token, 9),
            Err(RoomError::ReconnectFailed(_))
        ));
        assert!(room.players.is_empty());
        assert!(room.add_player("新客", None, None, None).is_ok());
    }

    #[test]
    fn m4_banquet_hall_supports_100_players_aoi_regions_and_ambient() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let hall = MapDefinition::load(root.join("maps/banquet_hall.json")).unwrap();
        let mut room = RoomSim::new(1, hall.clone(), MAX_ROOM_PLAYERS);
        assert_eq!(room.available_regions(), hall.region_ids());
        assert!(!room.ambient.is_empty());
        for index in 0..MAX_ROOM_PLAYERS {
            let joined = room
                .add_player(&format!("食客{}", index + 1), None, None, None)
                .unwrap();
            assert_eq!(joined.player_id, index as u64 + 1);
        }
        assert!(matches!(
            room.add_player("第101人", None, None, None),
            Err(RoomError::RoomFull { max: 100 })
        ));
        // AOI keeps each viewer's entity count bounded and always includes self.
        let visible = room.visible_player_ids(1, DEFAULT_AOI_RADIUS, DEFAULT_AOI_MAX_ENTITIES);
        assert!(visible.contains(&1));
        assert!(visible.len() <= DEFAULT_AOI_MAX_ENTITIES);
        assert!(
            visible.len() < MAX_ROOM_PLAYERS,
            "AOI should cull distant players"
        );
        let ceiling = room.visible_player_ids(1, 1000.0, 10);
        assert_eq!(ceiling.len(), 10);
        assert_eq!(
            room.visible_player_ids(999, DEFAULT_AOI_RADIUS, 10),
            Vec::<u64>::new()
        );

        // Zone ids are derived from authoritative positions and emit transitions.
        let start_region = room.player_region(1);
        assert!(!start_region.is_empty());
        room.players.get_mut(&1).unwrap().position = Vec3::new(22.0, 0.0, -10.0);
        room.tick();
        let changes = room.take_region_changes();
        assert!(changes.contains(&(1, "courtyard".to_string())));
        assert_eq!(room.player_region(1), "courtyard");
        assert!(room.take_region_changes().is_empty());

        // Ambient passers-by respond visually to festival and atmosphere flags.
        room.set_festival_active(true);
        assert!(room
            .ambient
            .npcs
            .iter()
            .any(|npc| npc.state == crate::ambient::AmbientState::LionDance));
        room.request_banquet(1, "open", None).unwrap();
        assert!(room
            .ambient
            .npcs
            .iter()
            .any(|npc| npc.state == crate::ambient::AmbientState::Seated));
        room.tick();
        assert_eq!(room.state_fingerprint(), room.state_fingerprint());
    }

    #[test]
    fn deterministic_state_and_no_scoring_wording() {
        let mut a = room_with_max(8);
        let mut b = room_with_max(8);
        for room in [&mut a, &mut b] {
            let id = room.add_player("阿福", None, None, None).unwrap().player_id;
            room.apply_input(
                id,
                MoveInput {
                    seq: 1,
                    move_x: 0.0,
                    move_y: 1.0,
                    yaw: 0.0,
                    client_tick: 0,
                },
            )
            .unwrap();
            room.tick();
            room.request_banquet(id, "open", None).unwrap();
        }
        assert_eq!(a.state_fingerprint(), b.state_fingerprint());
        let canonical = a.state_canonical().to_lowercase();
        for banned in ["score", "rating", "ranking", "settlement", "winner", "star"] {
            assert!(!canonical.contains(banned), "unexpected `{banned}`");
        }
        for event in &a.atmosphere_events {
            assert!(!event.message.chars().any(|c| c.is_ascii_digit()));
            assert!(!event.message.contains("分"));
            assert!(!event.message.contains("星"));
        }
        for theme in THEMES {
            assert!(theme_def(theme.id).is_some());
            assert!(!theme.label.is_empty());
        }
        for skin in SKINS {
            assert!(skin_def(skin.id).is_some());
        }
    }
}
