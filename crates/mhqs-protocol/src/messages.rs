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
    // M4: UGC upload/review, reports, quality advice, festivals and collection.
    pub const ASSET_UPLOAD: &str = "asset_upload";
    pub const ASSET_QUERY: &str = "asset_query";
    pub const ASSET_FETCH: &str = "asset_fetch";
    pub const ASSET_MANIFEST: &str = "asset_manifest";
    pub const REPORT_SUBMIT: &str = "report_submit";
    pub const QUALITY_REPORT: &str = "quality_report";
    pub const FESTIVAL_QUERY: &str = "festival_query";
    pub const COLLECTION_QUERY: &str = "collection_query";
    // Server -> client
    pub const JOIN_OK: &str = "join_ok";
    pub const SESSION_RESUMED: &str = "session_resumed";
    pub const SNAPSHOT: &str = "snapshot";
    pub const DELTA_SNAPSHOT: &str = "delta_snapshot";
    pub const INTERACT_RESULT: &str = "interact_result";
    pub const VIEW_MODE_STATE: &str = "view_mode_state";
    pub const SKIN_STATE: &str = "skin_state";
    pub const MAP_THEME_STATE: &str = "map_theme_state";
    pub const REGION_STATE: &str = "region_state";
    pub const BANQUET_EVENT_BROADCAST: &str = "banquet_event_broadcast";
    pub const ASSET_UPLOAD_STATUS: &str = "asset_upload_status";
    pub const ASSET_REVIEW_STATUS: &str = "asset_review_status";
    pub const ASSET_FETCH_RESULT: &str = "asset_fetch_result";
    pub const REPORT_RECEIPT: &str = "report_receipt";
    pub const QUALITY_ADVICE: &str = "quality_advice";
    pub const FESTIVAL_STATE: &str = "festival_state";
    pub const COLLECTION_STATE: &str = "collection_state";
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
    /// M4: zone ids of the current (possibly zoned) map.
    #[serde(default)]
    pub available_regions: Vec<String>,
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
    /// M4: authoritative zone id derived from the player's position.
    #[serde(default)]
    pub region: String,
    pub last_input_seq: u64,
    pub last_processed_input_seq: u64,
}

/// Ambient passer-by (pure presentation; never carries a score or reward).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AmbientNpcSnapshot {
    pub id: String,
    pub kind: String,
    pub region_id: String,
    pub position: [f32; 3],
    pub yaw: f32,
    pub state: String,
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
    /// M4: ambient passers-by near this viewer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambient: Vec<AmbientNpcSnapshot>,
    /// M4: server-clock driven festival overlay (visual only, no bonuses).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub festival: Option<FestivalState>,
}

/// Sparse per-player delta used by large rooms (100-player mode).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PlayerDelta {
    pub id: u64,
    #[serde(rename = "n", default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "c", default, skip_serializing_if = "Option::is_none")]
    pub connected: Option<bool>,
    #[serde(rename = "p", default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    #[serde(rename = "y", default, skip_serializing_if = "Option::is_none")]
    pub yaw: Option<f32>,
    #[serde(rename = "v", default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(rename = "s", default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<String>,
    #[serde(rename = "i", default, skip_serializing_if = "Option::is_none")]
    pub selected_ingredient: Option<String>,
    #[serde(rename = "ca", default, skip_serializing_if = "Option::is_none")]
    pub carried: Option<Vec<String>>,
    #[serde(
        rename = "d",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub carried_dish: Option<Option<String>>,
    #[serde(
        rename = "dn",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub carried_dish_name: Option<Option<String>>,
    #[serde(
        rename = "se",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub seated: Option<Option<String>>,
    #[serde(rename = "r", default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(rename = "q", default, skip_serializing_if = "Option::is_none")]
    pub last_input_seq: Option<u64>,
}

/// `Option<Option<T>>` helper: missing = `None`, explicit `null` = `Some(None)`.
fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Incremental snapshot for large rooms. Short wire keys keep per-client
/// traffic inside the 100-player network budget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DeltaSnapshot {
    #[serde(rename = "t")]
    pub tick: u32,
    #[serde(rename = "a")]
    pub ack_tick: u32,
    #[serde(rename = "b", default)]
    pub base_tick: u32,
    /// `true` when this delta also carries the full visible state.
    #[serde(rename = "f", default)]
    pub full: bool,
    #[serde(rename = "rm", default, skip_serializing_if = "Option::is_none")]
    pub room: Option<RoomStateView>,
    #[serde(rename = "u", default, skip_serializing_if = "Vec::is_empty")]
    pub players_updated: Vec<PlayerDelta>,
    #[serde(rename = "x", default, skip_serializing_if = "Vec::is_empty")]
    pub players_removed: Vec<u64>,
    #[serde(rename = "s", default, skip_serializing_if = "Option::is_none")]
    pub stations: Option<Vec<StationSnapshot>>,
    #[serde(rename = "d", default, skip_serializing_if = "Option::is_none")]
    pub table_dishes: Option<Vec<TableDishSnapshot>>,
    #[serde(rename = "e", default, skip_serializing_if = "Option::is_none")]
    pub last_banquet_event: Option<AtmosphereEventSnapshot>,
    #[serde(rename = "am", default, skip_serializing_if = "Vec::is_empty")]
    pub ambient_updated: Vec<AmbientNpcSnapshot>,
    #[serde(rename = "ax", default, skip_serializing_if = "Vec::is_empty")]
    pub ambient_removed: Vec<String>,
    #[serde(rename = "fe", default, skip_serializing_if = "Option::is_none")]
    pub festival: Option<FestivalState>,
}

/// M4: authoritative zone change for a player (derived from position).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionState {
    pub player_id: u64,
    pub region_id: String,
    pub tick: u32,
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

// ---------------------------------------------------------------------------
// M4: UGC upload / review / manifest / fetch, reports, quality, festivals and
// collection. All payloads are descriptive; there is no score or ranking.
// ---------------------------------------------------------------------------

/// Decoded byte cap for one UGC asset (small decorative assets in the MVP).
pub const MAX_UPLOAD_BYTES: usize = 16 * 1024;
/// Format whitelist for UGC payloads.
pub const UPLOAD_MIMES: [&str; 3] = ["image/png", "image/jpeg", "image/ktx2"];
/// Report reasons accepted by the server.
pub const REPORT_REASONS: [&str; 4] = ["offensive", "copyright", "spam", "other"];
/// Report target kinds accepted by the server.
pub const REPORT_TARGET_TYPES: [&str; 3] = ["asset", "player", "recipe"];
pub const MAX_REPORT_TEXT_CHARS: usize = 512;
/// Quality levels understood by `QualityReport` / `QualityAdvice`.
pub const QUALITY_LEVELS: [&str; 3] = ["low", "medium", "high"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetUploadRequest {
    pub file_name: String,
    pub mime: String,
    pub license_statement: String,
    /// Hex-encoded bytes; decoded length must not exceed [`MAX_UPLOAD_BYTES`].
    pub data_hex: String,
}

/// Authoritative metadata of one reviewed/uploaded asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetInfo {
    pub asset_id: String,
    pub owner_id: u64,
    pub file_name: String,
    pub mime: String,
    pub size_bytes: usize,
    pub sha256: String,
    /// `pending`, `scanning`, `pending_review`, `approved`, `rejected` or `takedown`.
    pub status: String,
    pub license_statement: String,
    pub version: u32,
    pub review_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetUploadStatus {
    pub asset_id: String,
    pub task_id: String,
    pub status: String,
    pub sha256: String,
    pub size_bytes: usize,
    pub review_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetQueryRequest {
    pub asset_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetReviewStatus {
    pub asset: AssetInfo,
}

/// One approved asset advertised by the manifest. Unreviewed assets never
/// appear here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedAsset {
    pub asset_id: String,
    pub owner_id: u64,
    pub file_name: String,
    pub mime: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AssetManifestRequest {
    #[serde(default)]
    pub since_version: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetManifest {
    pub manifest_version: u32,
    pub server_time_ms: u64,
    pub assets: Vec<ApprovedAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetFetchRequest {
    pub asset_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetFetchResult {
    pub asset_id: String,
    pub mime: String,
    pub sha256: String,
    pub size_bytes: usize,
    pub data_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportSubmit {
    pub request_id: u64,
    pub target_type: String,
    pub target_id: String,
    pub reason: String,
    #[serde(default)]
    pub details: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportReceipt {
    pub request_id: u64,
    pub report_id: String,
    pub status: String,
    pub tick: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualityReport {
    pub level: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub renderer: Option<String>,
    #[serde(default)]
    pub fps: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityAdvice {
    /// Recommended quality tier (`low`, `medium` or `high`).
    pub level: String,
    pub snapshot_hz: u32,
    pub max_visible_players: u32,
    pub disable_motion_blur: bool,
    pub disable_msaa: bool,
    pub shadow_resolution: u32,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct FestivalQuery {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FestivalInfo {
    pub festival_id: String,
    pub name: String,
    pub theme_color: String,
    pub asset_pack: String,
    pub decorations: Vec<String>,
    pub ui_theme: String,
    pub bgm_ref: String,
    pub map_overlay: String,
    pub starts_at_ms: u64,
    pub ends_at_ms: u64,
}

/// Server-clock driven festival state. Purely visual: no buffs or bonuses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FestivalState {
    pub server_time_ms: u64,
    pub active: Option<FestivalInfo>,
    pub upcoming: Vec<FestivalInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CollectionQuery {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionEntrySnapshot {
    pub collection_type: String,
    pub target_id: String,
    pub label: String,
    pub source_ref: String,
    pub unlocked_at_ms: u64,
}

/// Unlocked collection entries only — no completion percentage or ranking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionState {
    pub player_id: u64,
    pub entries: Vec<CollectionEntrySnapshot>,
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
            available_regions: vec!["kitchen".into(), "dining".into()],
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
            region: "kitchen".into(),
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
            ambient: Vec::new(),
            festival: None,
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
            msg_kind::ASSET_UPLOAD,
            msg_kind::ASSET_QUERY,
            msg_kind::ASSET_FETCH,
            msg_kind::ASSET_MANIFEST,
            msg_kind::REPORT_SUBMIT,
            msg_kind::QUALITY_REPORT,
            msg_kind::FESTIVAL_QUERY,
            msg_kind::COLLECTION_QUERY,
            msg_kind::JOIN_OK,
            msg_kind::SESSION_RESUMED,
            msg_kind::SNAPSHOT,
            msg_kind::DELTA_SNAPSHOT,
            msg_kind::INTERACT_RESULT,
            msg_kind::VIEW_MODE_STATE,
            msg_kind::SKIN_STATE,
            msg_kind::MAP_THEME_STATE,
            msg_kind::REGION_STATE,
            msg_kind::BANQUET_EVENT_BROADCAST,
            msg_kind::ASSET_UPLOAD_STATUS,
            msg_kind::ASSET_REVIEW_STATUS,
            msg_kind::ASSET_FETCH_RESULT,
            msg_kind::REPORT_RECEIPT,
            msg_kind::QUALITY_ADVICE,
            msg_kind::FESTIVAL_STATE,
            msg_kind::COLLECTION_STATE,
            msg_kind::PONG,
            msg_kind::ERROR,
        ];
        let unique: HashSet<&str> = kinds.into_iter().collect();
        assert_eq!(unique.len(), 38);
    }

    #[test]
    fn m4_messages_and_delta_snapshot_roundtrip() {
        let festival = FestivalState {
            server_time_ms: 1_800_000_000_000,
            active: Some(FestivalInfo {
                festival_id: "winter_solstice".into(),
                name: "冬至".into(),
                theme_color: "#2f6f8f".into(),
                asset_pack: "pack.festival.winter_solstice".into(),
                decorations: vec!["lantern".into(), "dumpling_steam".into()],
                ui_theme: "ui.festival.winter".into(),
                bgm_ref: "bgm.winter".into(),
                map_overlay: "overlay.snow".into(),
                starts_at_ms: 1_799_000_000_000,
                ends_at_ms: 1_801_000_000_000,
            }),
            upcoming: Vec::new(),
        };
        let asset = AssetInfo {
            asset_id: "asset:0123".into(),
            owner_id: 7,
            file_name: "banner.png".into(),
            mime: "image/png".into(),
            size_bytes: 120,
            sha256: "abc".into(),
            status: "pending_review".into(),
            license_statement: "CC0-1.0".into(),
            version: 1,
            review_note: None,
        };
        roundtrip(
            msg_kind::ASSET_UPLOAD,
            &AssetUploadRequest {
                file_name: "banner.png".into(),
                mime: "image/png".into(),
                license_statement: "CC0-1.0".into(),
                data_hex: "89504e47".into(),
            },
        );
        roundtrip(
            msg_kind::ASSET_UPLOAD_STATUS,
            &AssetUploadStatus {
                asset_id: "asset:0123".into(),
                task_id: "task:1".into(),
                status: "pending_review".into(),
                sha256: "abc".into(),
                size_bytes: 120,
                review_note: None,
            },
        );
        roundtrip(
            msg_kind::ASSET_QUERY,
            &AssetQueryRequest {
                asset_id: "asset:0123".into(),
            },
        );
        roundtrip(msg_kind::ASSET_REVIEW_STATUS, &AssetReviewStatus { asset });
        roundtrip(
            msg_kind::ASSET_MANIFEST,
            &AssetManifest {
                manifest_version: 1,
                server_time_ms: 123,
                assets: vec![ApprovedAsset {
                    asset_id: "asset:0123".into(),
                    owner_id: 7,
                    file_name: "banner.png".into(),
                    mime: "image/png".into(),
                    size_bytes: 120,
                    sha256: "abc".into(),
                    version: 1,
                }],
            },
        );
        roundtrip(
            msg_kind::ASSET_FETCH,
            &AssetFetchRequest {
                asset_id: "asset:0123".into(),
            },
        );
        roundtrip(
            msg_kind::ASSET_FETCH_RESULT,
            &AssetFetchResult {
                asset_id: "asset:0123".into(),
                mime: "image/png".into(),
                sha256: "abc".into(),
                size_bytes: 120,
                data_hex: "89504e47".into(),
            },
        );
        roundtrip(
            msg_kind::REPORT_SUBMIT,
            &ReportSubmit {
                request_id: 9,
                target_type: "asset".into(),
                target_id: "asset:0123".into(),
                reason: "copyright".into(),
                details: "spoofed original".into(),
            },
        );
        roundtrip(
            msg_kind::REPORT_RECEIPT,
            &ReportReceipt {
                request_id: 9,
                report_id: "report:1".into(),
                status: "open".into(),
                tick: 5,
            },
        );
        roundtrip(
            msg_kind::QUALITY_REPORT,
            &QualityReport {
                level: "medium".into(),
                platform: "wasm".into(),
                renderer: Some("webgl2".into()),
                fps: Some(58.5),
            },
        );
        roundtrip(
            msg_kind::QUALITY_ADVICE,
            &QualityAdvice {
                level: "low".into(),
                snapshot_hz: 15,
                max_visible_players: 150,
                disable_motion_blur: true,
                disable_msaa: true,
                shadow_resolution: 1024,
                notes: vec!["large room".into()],
            },
        );
        roundtrip(msg_kind::FESTIVAL_QUERY, &FestivalQuery {});
        roundtrip(msg_kind::FESTIVAL_STATE, &festival);
        roundtrip(msg_kind::COLLECTION_QUERY, &CollectionQuery {});
        roundtrip(
            msg_kind::COLLECTION_STATE,
            &CollectionState {
                player_id: 1,
                entries: vec![CollectionEntrySnapshot {
                    collection_type: "map".into(),
                    target_id: "banquet_hall".into(),
                    label: "长街宴宴会厅".into(),
                    source_ref: "join:banquet_hall".into(),
                    unlocked_at_ms: 123,
                }],
            },
        );
        roundtrip(
            msg_kind::REGION_STATE,
            &RegionState {
                player_id: 1,
                region_id: "courtyard".into(),
                tick: 7,
            },
        );

        // Delta snapshot carries sparse player fields and explicit cleared values.
        let delta = DeltaSnapshot {
            tick: 120,
            ack_tick: 120,
            base_tick: 119,
            full: false,
            room: None,
            players_updated: vec![
                PlayerDelta {
                    id: 3,
                    position: Some([1.25, 0.0, -4.5]),
                    yaw: Some(0.5),
                    last_input_seq: Some(9),
                    ..Default::default()
                },
                PlayerDelta {
                    id: 4,
                    carried_dish: Some(None),
                    seated: Some(Some("table_1/east".into())),
                    ..Default::default()
                },
            ],
            players_removed: vec![8],
            stations: None,
            table_dishes: None,
            last_banquet_event: None,
            ambient_updated: vec![AmbientNpcSnapshot {
                id: "npc_1".into(),
                kind: "guest".into(),
                region_id: "dining_main".into(),
                position: [0.5, 0.0, 2.0],
                yaw: 1.0,
                state: "seated".into(),
            }],
            ambient_removed: vec!["npc_9".into()],
            festival: Some(festival.clone()),
        };
        roundtrip(msg_kind::DELTA_SNAPSHOT, &delta);
        let value = serde_json::to_value(&delta).unwrap();
        assert!(value.get("u").is_some());
        assert_eq!(value["u"][1]["d"], serde_json::Value::Null);
        let restored: DeltaSnapshot = serde_json::from_value(value).unwrap();
        assert_eq!(restored.players_updated[1].carried_dish, Some(None));
        assert_eq!(
            restored.players_updated[1].seated,
            Some(Some("table_1/east".into()))
        );
        assert!(restored.players_updated[0].name.is_none());
    }
}
