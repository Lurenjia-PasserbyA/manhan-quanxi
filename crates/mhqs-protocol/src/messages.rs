// SPDX-License-Identifier: Apache-2.0
//! M3 room protocol payloads: join/reconnect, inputs, interactions, view/skin/
//! map-theme state, banquet/atmosphere events and authoritative snapshots.
//! Every payload is descriptive only; nothing carries a score or ranking.

use serde::{Deserialize, Serialize};

use crate::ErrorCode;

/// Wire message kinds (envelope `kind` strings).
pub mod msg_kind {
    // Client -> server
    pub const HELLO: &str = "hello";
    pub const JOIN: &str = "join";
    pub const RECONNECT: &str = "reconnect";
    pub const INPUT: &str = "input";
    pub const SELECT_INGREDIENT: &str = "select_ingredient";
    pub const INTERACT: &str = "interact";
    pub const VIEW_SET: &str = "view_set";
    pub const SKIN_SELECT: &str = "skin_select";
    pub const MAP_THEME_SELECT: &str = "map_theme_select";
    pub const BANQUET_EVENT: &str = "banquet_event";
    pub const PING: &str = "ping";
    // Server -> client
    pub const JOIN_OK: &str = "join_ok";
    pub const SESSION_RESUMED: &str = "session_resumed";
    pub const SNAPSHOT: &str = "snapshot";
    pub const INTERACT_RESULT: &str = "interact_result";
    pub const VIEW_MODE_STATE: &str = "view_mode_state";
    pub const SKIN_STATE: &str = "skin_state";
    pub const MAP_THEME_STATE: &str = "map_theme_state";
    pub const BANQUET_EVENT_BROADCAST: &str = "banquet_event_broadcast";
    pub const PONG: &str = "pong";
    pub const ERROR: &str = "error";
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinRequest {
    pub room_id: u64,
    pub player_name: String,
    #[serde(default)]
    pub view: Option<String>,
    #[serde(default)]
    pub skin: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomStateView {
    pub room_id: u64,
    pub map_id: String,
    pub theme_id: String,
    pub available_themes: Vec<String>,
    pub available_skins: Vec<String>,
    pub available_views: Vec<String>,
    pub max_players: usize,
    pub tick: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub player_id: u64,
    pub name: String,
    pub connected: bool,
    pub position: [f32; 3],
    pub yaw: f32,
    pub view: String,
    pub skin: String,
    pub selected_ingredient: String,
    pub carried: Vec<String>,
    pub carried_dish: Option<String>,
    pub carried_dish_name: Option<String>,
    pub seated: Option<String>,
    pub last_input_seq: u64,
    pub last_processed_input_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StationSnapshot {
    pub id: String,
    /// `pantry`, `prep`, `stove` or `serving`.
    pub state: String,
    pub ingredients: Vec<String>,
    pub chopped: bool,
    pub cooked: bool,
    pub progress: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDishSnapshot {
    pub table_id: String,
    pub recipe_id: String,
    pub dish_name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtmosphereEventSnapshot {
    pub event_id: u64,
    pub kind: String,
    pub table_id: Option<String>,
    pub player_id: u64,
    pub tick: u32,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomSnapshot {
    pub tick: u32,
    pub ack_tick: u32,
    pub room: RoomStateView,
    pub players: Vec<PlayerSnapshot>,
    pub stations: Vec<StationSnapshot>,
    pub table_dishes: Vec<TableDishSnapshot>,
    pub last_banquet_event: Option<AtmosphereEventSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinResponse {
    pub player_id: u64,
    pub session_token: String,
    pub room_id: u64,
    pub state: RoomStateView,
    pub snapshot: RoomSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionResumed {
    pub player_id: u64,
    pub session_token: String,
    pub last_ack_tick: u64,
    pub state: RoomStateView,
    pub snapshot: RoomSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputFrame {
    pub seq: u64,
    /// Strafe input (-1..=1).
    pub move_x: f32,
    /// Forward input (-1..=1).
    pub move_y: f32,
    /// Facing yaw in radians.
    pub yaw: f32,
    pub client_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectIngredient {
    pub ingredient: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractRequest {
    pub request_id: u64,
    #[serde(default)]
    pub point_id: Option<String>,
    #[serde(default)]
    pub expected_distance: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewModeSet {
    pub view: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkinSelect {
    pub skin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapThemeSelect {
    pub theme: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BanquetEventRequest {
    /// One of `open`, `together`, `close`, `celebrate`.
    pub kind: String,
    #[serde(default)]
    pub table_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconnectRequest {
    pub player_id: u64,
    pub session_token: String,
    pub last_ack_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ping {
    pub client_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pong {
    pub client_time_ms: u64,
    pub server_tick: u32,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractResult {
    pub request_id: u64,
    pub player_id: u64,
    pub ok: bool,
    pub event_kind: Option<String>,
    pub message: Option<String>,
    pub error_code: Option<ErrorCode>,
    pub error_message: Option<String>,
    pub tick: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewModeState {
    pub player_id: u64,
    pub view: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinState {
    pub player_id: u64,
    pub skin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapThemeState {
    pub theme_id: String,
    pub player_id: u64,
    pub tick: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Envelope;
    use std::collections::HashSet;

    fn roundtrip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(
        kind: &str,
        value: &T,
    ) {
        let payload = serde_json::to_value(value).unwrap();
        let envelope = Envelope::new(7, kind, payload);
        let text = envelope.to_json().unwrap();
        let decoded = Envelope::from_json(&text).unwrap();
        assert_eq!(decoded.kind, kind);
        let restored: T = serde_json::from_value(decoded.payload).unwrap();
        assert_eq!(&restored, value);
    }

    #[test]
    fn all_m3_messages_roundtrip_through_envelope() {
        let state = RoomStateView {
            room_id: 1,
            map_id: "basic_kitchen".into(),
            theme_id: "farm_banquet".into(),
            available_themes: vec!["default".into(), "farm_banquet".into()],
            available_skins: vec!["chef_white".into()],
            available_views: vec!["third_person".into()],
            max_players: 8,
            tick: 42,
        };
        let player = PlayerSnapshot {
            player_id: 1,
            name: "阿福".into(),
            connected: true,
            position: [0.0, 0.0, 1.5],
            yaw: 0.0,
            view: "third_person".into(),
            skin: "chef_white".into(),
            selected_ingredient: "cabbage".into(),
            carried: vec!["cabbage".into()],
            carried_dish: None,
            carried_dish_name: None,
            seated: None,
            last_input_seq: 3,
            last_processed_input_seq: 3,
        };
        let snapshot = RoomSnapshot {
            tick: 42,
            ack_tick: 42,
            room: state.clone(),
            players: vec![player],
            stations: vec![StationSnapshot {
                id: "pantry".into(),
                state: "pantry".into(),
                ingredients: Vec::new(),
                chopped: false,
                cooked: false,
                progress: 0,
            }],
            table_dishes: vec![TableDishSnapshot {
                table_id: "table_1".into(),
                recipe_id: "recipe:cabbage+chicken".into(),
                dish_name: "白菜鸡肉清炖".into(),
                description: "清甜鲜嫩。".into(),
            }],
            last_banquet_event: None,
        };
        roundtrip(
            msg_kind::JOIN,
            &JoinRequest {
                room_id: 1,
                player_name: "阿福".into(),
                view: Some("third_person".into()),
                skin: Some("chef_white".into()),
                theme: None,
            },
        );
        roundtrip(
            msg_kind::JOIN_OK,
            &JoinResponse {
                player_id: 1,
                session_token: "tok".into(),
                room_id: 1,
                state: state.clone(),
                snapshot: snapshot.clone(),
            },
        );
        roundtrip(
            msg_kind::SESSION_RESUMED,
            &SessionResumed {
                player_id: 1,
                session_token: "tok".into(),
                last_ack_tick: 40,
                state: state.clone(),
                snapshot: snapshot.clone(),
            },
        );
        roundtrip(
            msg_kind::INPUT,
            &InputFrame {
                seq: 2,
                move_x: 0.25,
                move_y: 1.0,
                yaw: 0.5,
                client_tick: 41,
            },
        );
        roundtrip(
            msg_kind::SELECT_INGREDIENT,
            &SelectIngredient {
                ingredient: "chicken".into(),
            },
        );
        roundtrip(
            msg_kind::INTERACT,
            &InteractRequest {
                request_id: 5,
                point_id: Some("pick_pantry".into()),
                expected_distance: Some(1.2),
            },
        );
        roundtrip(
            msg_kind::VIEW_SET,
            &ViewModeSet {
                view: "top_down".into(),
            },
        );
        roundtrip(
            msg_kind::SKIN_SELECT,
            &SkinSelect {
                skin: "chef_jade".into(),
            },
        );
        roundtrip(
            msg_kind::MAP_THEME_SELECT,
            &MapThemeSelect {
                theme: "tang_banquet".into(),
            },
        );
        roundtrip(
            msg_kind::BANQUET_EVENT,
            &BanquetEventRequest {
                kind: "open".into(),
                table_id: Some("table_1".into()),
            },
        );
        roundtrip(
            msg_kind::RECONNECT,
            &ReconnectRequest {
                player_id: 1,
                session_token: "tok".into(),
                last_ack_tick: 41,
            },
        );
        roundtrip(
            msg_kind::PING,
            &Ping {
                client_time_ms: 1234,
            },
        );
        roundtrip(
            msg_kind::PONG,
            &Pong {
                client_time_ms: 1234,
                server_tick: 42,
                server_time_ms: 5678,
            },
        );
        roundtrip(
            msg_kind::INTERACT_RESULT,
            &InteractResult {
                request_id: 5,
                player_id: 1,
                ok: false,
                event_kind: None,
                message: None,
                error_code: Some(ErrorCode::OutOfRange),
                error_message: Some("too far".into()),
                tick: 42,
            },
        );
        roundtrip(
            msg_kind::VIEW_MODE_STATE,
            &ViewModeState {
                player_id: 1,
                view: "top_down".into(),
            },
        );
        roundtrip(
            msg_kind::SKIN_STATE,
            &SkinState {
                player_id: 1,
                skin: "chef_jade".into(),
            },
        );
        roundtrip(
            msg_kind::MAP_THEME_STATE,
            &MapThemeState {
                theme_id: "tang_banquet".into(),
                player_id: 1,
                tick: 42,
            },
        );
        roundtrip(
            msg_kind::BANQUET_EVENT_BROADCAST,
            &AtmosphereEventSnapshot {
                event_id: 1,
                kind: "open".into(),
                table_id: Some("table_1".into()),
                player_id: 1,
                tick: 42,
                message: "开席。".into(),
            },
        );
        roundtrip(msg_kind::SNAPSHOT, &snapshot);
    }

    #[test]
    fn message_kinds_are_unique() {
        let kinds = [
            msg_kind::HELLO,
            msg_kind::JOIN,
            msg_kind::RECONNECT,
            msg_kind::INPUT,
            msg_kind::SELECT_INGREDIENT,
            msg_kind::INTERACT,
            msg_kind::VIEW_SET,
            msg_kind::SKIN_SELECT,
            msg_kind::MAP_THEME_SELECT,
            msg_kind::BANQUET_EVENT,
            msg_kind::PING,
            msg_kind::JOIN_OK,
            msg_kind::SESSION_RESUMED,
            msg_kind::SNAPSHOT,
            msg_kind::INTERACT_RESULT,
            msg_kind::VIEW_MODE_STATE,
            msg_kind::SKIN_STATE,
            msg_kind::MAP_THEME_STATE,
            msg_kind::BANQUET_EVENT_BROADCAST,
            msg_kind::PONG,
            msg_kind::ERROR,
        ];
        let unique: HashSet<&str> = kinds.into_iter().collect();
        assert_eq!(unique.len(), 21);
    }
}
