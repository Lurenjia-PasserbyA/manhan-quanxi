// SPDX-License-Identifier: Apache-2.0
//! End-to-end M4 feature tests: UGC review gate (`raw → scanning →
//! pending_review → approved`, unreviewed never served), reports, server-clock
//! festivals, zoned banquet map + ambient NPCs, collection unlocks, quality
//! advice and large-room delta snapshots.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mhqs_data::UgcService;
use mhqs_net::NetClient;
use mhqs_protocol::*;
use mhqs_scene::MapDefinition;
use mhqs_server::{spawn_server, ServerConfig};
use serde_json::json;

const TIMEOUT: Duration = Duration::from_secs(3);
/// 2026-12-25T00:00:00+08:00 — inside the 冬至 festival window.
const WINTER_NOW_MS: u64 = 1_798_099_200_000;

const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
];

fn root_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn kitchen() -> MapDefinition {
    MapDefinition::load(root_path().join("maps/basic_kitchen.json")).unwrap()
}

fn banquets_hall() -> MapDefinition {
    MapDefinition::load(root_path().join("maps/banquet_hall.json")).unwrap()
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mhqs-server-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn connect(addr: &str) -> NetClient {
    let mut client = NetClient::connect(addr).await.expect("connect");
    let hello = client.hello("m4-test").await.expect("hello");
    assert_eq!(hello.protocol, PROTOCOL_VERSION);
    client
}

async fn join(addr: &str, name: &str) -> (NetClient, JoinResponse) {
    let mut client = connect(addr).await;
    client
        .send(
            msg_kind::JOIN,
            serde_json::to_value(JoinRequest {
                room_id: 1,
                player_name: name.to_string(),
                view: None,
                skin: None,
                theme: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let reply = client
        .recv_until(TIMEOUT, |env| {
            env.kind == msg_kind::JOIN_OK || env.kind == msg_kind::ERROR
        })
        .await
        .expect("join reply");
    assert_eq!(reply.kind, msg_kind::JOIN_OK, "{:?}", reply.payload);
    let joined: JoinResponse = serde_json::from_value(reply.payload).unwrap();
    (client, joined)
}

async fn recv_error(client: &mut NetClient) -> ServerError {
    let env = client
        .recv_until(TIMEOUT, |env| env.kind == msg_kind::ERROR)
        .await
        .expect("error reply");
    env.decode_error().expect("decode error")
}

async fn recv_kind(client: &mut NetClient, kind: &str) -> Envelope {
    client
        .recv_until(TIMEOUT, |env| env.kind == kind)
        .await
        .unwrap_or_else(|err| panic!("waiting for {kind}: {err}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ugc_review_gate_reports_and_takedown() {
    let dir = temp_dir("ugc");
    let ugc = Arc::new(UgcService::open_in_memory(&dir).unwrap());
    let mut config = ServerConfig::new(kitchen());
    config.addr = "127.0.0.1:0".into();
    config.max_players = 8;
    config.ugc = Some(ugc.clone());
    config.clock_override_ms = Some(WINTER_NOW_MS);
    let server = spawn_server(config).await.expect("spawn server");
    let addr = server.addr.to_string();

    let (mut artist, _joined) = join(&addr, "画师").await;
    // Manifest starts empty.
    artist
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut artist, msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    assert!(manifest.assets.is_empty());

    // Upload a valid PNG: raw → scan → pending_review (not served yet).
    artist
        .send(
            msg_kind::ASSET_UPLOAD,
            serde_json::to_value(AssetUploadRequest {
                file_name: "banner.png".into(),
                mime: "image/png".into(),
                license_statement: "CC0-1.0 original work".into(),
                data_hex: hex::encode(PNG),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let status: AssetUploadStatus = serde_json::from_value(
        recv_kind(&mut artist, msg_kind::ASSET_UPLOAD_STATUS)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(status.status, "pending_review");
    assert_eq!(status.size_bytes, PNG.len());
    assert_eq!(status.sha256.len(), 64);
    assert!(status.review_note.is_none());
    let asset_id = status.asset_id.clone();

    // Unreviewed content must never appear in the manifest or be fetchable.
    artist
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut artist, msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    assert!(manifest.assets.is_empty());
    artist
        .send(
            msg_kind::ASSET_FETCH,
            serde_json::to_value(AssetFetchRequest {
                asset_id: asset_id.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut artist).await;
    assert_eq!(err.code, ErrorCode::AssetNotApproved);
    artist
        .send(
            msg_kind::ASSET_QUERY,
            serde_json::to_value(AssetQueryRequest {
                asset_id: asset_id.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let review: AssetReviewStatus = serde_json::from_value(
        recv_kind(&mut artist, msg_kind::ASSET_REVIEW_STATUS)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(review.asset.status, "pending_review");
    assert_eq!(review.asset.license_statement, "CC0-1.0 original work");
    assert_eq!(review.asset.owner_id, 1);

    // Moderator approves out-of-band (same shared store the server holds).
    let approved = ugc
        .review(
            &asset_id,
            true,
            "moderator",
            "clean asset",
            WINTER_NOW_MS + 10,
        )
        .unwrap();
    assert_eq!(approved.status, mhqs_data::AssetStatus::Approved);

    // Approved asset is advertised and fetchable with an intact hash.
    artist
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut artist, msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(manifest.assets.len(), 1);
    assert_eq!(manifest.assets[0].asset_id, asset_id);
    assert_eq!(manifest.assets[0].mime, "image/png");
    artist
        .send(
            msg_kind::ASSET_FETCH,
            serde_json::to_value(AssetFetchRequest {
                asset_id: asset_id.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let fetched: AssetFetchResult = serde_json::from_value(
        recv_kind(&mut artist, msg_kind::ASSET_FETCH_RESULT)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(hex::decode(fetched.data_hex).unwrap(), PNG);
    assert_eq!(fetched.sha256, status.sha256);

    // Second client: risky payload is auto-quarantined, duplicates conflict,
    // formats outside the whitelist are rejected, and the 4th upload is rate
    // limited (3 per 10 minutes).
    let (mut uploader, _) = join(&addr, "上传者").await;
    let mut risky = PNG.to_vec();
    risky.extend_from_slice(b"<script>alert(1)</script>");
    uploader
        .send(
            msg_kind::ASSET_UPLOAD,
            serde_json::to_value(AssetUploadRequest {
                file_name: "risky.png".into(),
                mime: "image/png".into(),
                license_statement: "CC0-1.0".into(),
                data_hex: hex::encode(&risky),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let risky_status: AssetUploadStatus = serde_json::from_value(
        recv_kind(&mut uploader, msg_kind::ASSET_UPLOAD_STATUS)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(risky_status.status, "rejected");
    assert!(risky_status
        .review_note
        .as_deref()
        .unwrap()
        .contains("embedded_script"));

    uploader
        .send(
            msg_kind::ASSET_UPLOAD,
            serde_json::to_value(AssetUploadRequest {
                file_name: "dup.png".into(),
                mime: "image/png".into(),
                license_statement: "CC0-1.0".into(),
                data_hex: hex::encode(PNG),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut uploader).await;
    assert_eq!(err.code, ErrorCode::UploadHashConflict);

    uploader
        .send(
            msg_kind::ASSET_UPLOAD,
            serde_json::to_value(AssetUploadRequest {
                file_name: "x.svg".into(),
                mime: "image/svg+xml".into(),
                license_statement: "CC0-1.0".into(),
                data_hex: hex::encode(b"<svg/>"),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut uploader).await;
    assert_eq!(err.code, ErrorCode::UploadUnsupportedFormat);

    uploader
        .send(
            msg_kind::ASSET_UPLOAD,
            serde_json::to_value(AssetUploadRequest {
                file_name: "late.png".into(),
                mime: "image/png".into(),
                license_statement: "CC0-1.0".into(),
                data_hex: hex::encode(PNG),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut uploader).await;
    assert_eq!(err.code, ErrorCode::UploadRateLimited);

    // Manifest still only contains the single approved asset.
    uploader
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut uploader, msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(manifest.assets.len(), 1);
    assert_eq!(manifest.assets[0].asset_id, asset_id);

    // Report submission is stored; takedown removes the asset from delivery.
    uploader
        .send(
            msg_kind::REPORT_SUBMIT,
            serde_json::to_value(ReportSubmit {
                request_id: 77,
                target_type: "asset".into(),
                target_id: asset_id.clone(),
                reason: "copyright".into(),
                details: "claimed by original author".into(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let receipt: ReportReceipt = serde_json::from_value(
        recv_kind(&mut uploader, msg_kind::REPORT_RECEIPT)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(receipt.request_id, 77);
    assert_eq!(receipt.status, "open");
    assert_eq!(ugc.reports().unwrap().len(), 1);
    assert_eq!(ugc.reports().unwrap()[0].target_id, asset_id);

    ugc.takedown(&asset_id, "copyright claim upheld", WINTER_NOW_MS + 20)
        .unwrap();
    uploader
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut uploader, msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    assert!(manifest.assets.is_empty());
    uploader
        .send(
            msg_kind::ASSET_FETCH,
            serde_json::to_value(AssetFetchRequest {
                asset_id: asset_id.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut uploader).await;
    assert_eq!(err.code, ErrorCode::AssetTakenDown);

    // Unknown asset queries are explicit errors.
    uploader
        .send(
            msg_kind::ASSET_QUERY,
            serde_json::to_value(AssetQueryRequest {
                asset_id: "asset:missing".into(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut uploader).await;
    assert_eq!(err.code, ErrorCode::AssetNotFound);

    // Metadata + audit trail persisted in SQLite (not just memory).
    let tasks = ugc.review_tasks().unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks
        .iter()
        .any(|task| task.decision.as_deref() == Some("approved")));
    assert!(tasks
        .iter()
        .any(|task| task.risk_flags.contains(&"embedded_script".to_string())));

    server.shutdown().await;
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn festival_quality_zones_ambient_collection_and_large_room_delta() {
    let dir = temp_dir("features");
    let ugc = Arc::new(UgcService::open_in_memory(&dir).unwrap());
    let mut config = ServerConfig::new(banquets_hall());
    config.addr = "127.0.0.1:0".into();
    config.max_players = 100;
    // Small threshold so four players exercise AOI + delta snapshots.
    config.delta_snapshot_threshold = 3;
    config.aoi_radius = 9.0;
    config.ugc = Some(ugc);
    config.clock_override_ms = Some(WINTER_NOW_MS);
    let server = spawn_server(config).await.expect("spawn server");
    let addr = server.addr.to_string();

    // First three clients use full snapshots (small room path).
    let mut clients = Vec::new();
    for i in 0..3 {
        let (client, _joined) = join(&addr, &format!("食客{}", i + 1)).await;
        clients.push(client);
    }
    let (fourth, fourth_join) = join(&addr, "食客4").await;
    assert_eq!(fourth_join.state.available_regions.len(), 8);
    assert_eq!(fourth_join.state.map_id, "banquet_hall");
    assert_eq!(fourth_join.snapshot.players.len(), 4);
    assert_eq!(fourth_join.snapshot.players[0].region, "market");
    assert!(
        !fourth_join.snapshot.ambient.is_empty(),
        "zoned banquet hall must carry ambient passers-by"
    );
    let festival = fourth_join
        .snapshot
        .festival
        .as_ref()
        .expect("festival in snapshot");
    assert_eq!(
        festival.active.as_ref().unwrap().festival_id,
        "winter_solstice"
    );
    clients.push(fourth);

    // Festival query honours the server clock (client cannot spoof time).
    clients[0]
        .send(msg_kind::FESTIVAL_QUERY, json!({}))
        .await
        .unwrap();
    let state: FestivalState = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::FESTIVAL_STATE)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(state.server_time_ms, WINTER_NOW_MS);
    let active = state.active.as_ref().unwrap();
    assert_eq!(active.festival_id, "winter_solstice");
    assert_eq!(active.theme_color, "#2f6f8f");
    assert!(active.decorations.contains(&"dumpling_steam".to_string()));
    assert_eq!(state.upcoming.len(), 3);
    assert_eq!(state.upcoming[0].festival_id, "laba");
    // No numeric bonus fields anywhere in the festival payload.
    let text = serde_json::to_string(&state).unwrap().to_lowercase();
    for banned in ["bonus", "score", "rating", "gacha"] {
        assert!(!text.contains(banned));
    }

    // Quality advice degrades for large rooms and wasm/WebGL.
    clients[0]
        .send(
            msg_kind::QUALITY_REPORT,
            json!({"level": "high", "platform": "native"}),
        )
        .await
        .unwrap();
    let advice: QualityAdvice = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::QUALITY_ADVICE)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(advice.level, "medium");
    assert_eq!(advice.snapshot_hz, 15);
    assert_eq!(advice.max_visible_players, 150);
    assert_eq!(advice.shadow_resolution, 2048);

    clients[1]
        .send(
            msg_kind::QUALITY_REPORT,
            json!({"level": "high", "platform": "wasm", "renderer": "webgl2"}),
        )
        .await
        .unwrap();
    let wasm_advice: QualityAdvice = serde_json::from_value(
        recv_kind(&mut clients[1], msg_kind::QUALITY_ADVICE)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(wasm_advice.level, "medium");
    assert!(wasm_advice.disable_motion_blur);
    assert!(wasm_advice.disable_msaa);

    clients[0]
        .send(
            msg_kind::QUALITY_REPORT,
            json!({"level": "cinematic", "platform": "native"}),
        )
        .await
        .unwrap();
    let err = recv_error(&mut clients[0]).await;
    assert_eq!(err.code, ErrorCode::InvalidInput);

    // In large-room mode clients receive AOI delta snapshots. Clients that
    // joined before the room became large receive a full delta first.
    let first_delta = recv_delta(&mut clients[2], |delta| delta.full).await;
    assert!(first_delta.room.is_some(), "full delta carries room state");
    assert!(first_delta.festival.is_some());
    assert!(first_delta
        .ambient_updated
        .iter()
        .any(|npc| npc.state == "wandering"));
    // Incremental deltas arrive at the degraded large-room rate.
    let steady = recv_delta(&mut clients[2], |delta| !delta.full).await;
    assert!(steady.room.is_none(), "incremental delta omits room state");

    // Opening the banquet triggers ambient reactions in subsequent deltas.
    clients[0]
        .send(
            msg_kind::BANQUET_EVENT,
            json!({"kind": "open", "table_id": "main_1"}),
        )
        .await
        .unwrap();
    for client in &mut clients {
        let env = recv_kind(client, msg_kind::BANQUET_EVENT_BROADCAST).await;
        let event: AtmosphereEventSnapshot = serde_json::from_value(env.payload).unwrap();
        assert_eq!(event.kind, "open");
    }
    // (Ambient reactions to banquet events are asserted in the game crate's
    // unit tests; over the wire we verify the broadcast + collection effects.)

    // Collection unlocks are participation-based: map, festival, banquet skin.
    clients[0]
        .send(msg_kind::COLLECTION_QUERY, json!({}))
        .await
        .unwrap();
    let collection: CollectionState = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::COLLECTION_STATE)
            .await
            .payload,
    )
    .unwrap();
    assert_eq!(collection.player_id, 1);
    assert!(collection
        .entries
        .iter()
        .any(|e| { e.collection_type == "map" && e.target_id == "banquet_hall" }));
    assert!(collection
        .entries
        .iter()
        .any(|e| { e.collection_type == "festival" && e.target_id == "winter_solstice" }));
    assert!(collection.entries.iter().any(|e| {
        e.collection_type == "skin" && e.target_id == "chef_jade" && e.source_ref == "banquet:open"
    }));
    let text = serde_json::to_string(&collection).unwrap().to_lowercase();
    for banned in ["percent", "completion", "score", "rank", "achievement"] {
        assert!(!text.contains(banned), "collection leaked {banned}");
    }

    server.shutdown().await;
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_room_reconnect_resumes_with_aoi_snapshot_and_deltas() {
    let mut config = ServerConfig::new(banquets_hall());
    config.addr = "127.0.0.1:0".into();
    config.max_players = 100;
    config.delta_snapshot_threshold = 3;
    config.aoi_radius = 9.0;
    config.clock_override_ms = Some(WINTER_NOW_MS);
    let server = spawn_server(config).await.expect("spawn server");
    let addr = server.addr.to_string();

    let (mut first, joined_first) = join(&addr, "重连者").await;
    let mut others = Vec::new();
    for i in 0..3 {
        let (client, _joined) = join(&addr, &format!("在座{}", i + 1)).await;
        others.push(client);
    }
    let token = joined_first.session_token.clone();
    first.shutdown().await;
    drop(first);
    tokio::time::sleep(Duration::from_millis(120)).await;

    let mut resumed_client = connect(&addr).await;
    resumed_client
        .send(
            msg_kind::RECONNECT,
            serde_json::to_value(ReconnectRequest {
                player_id: joined_first.player_id,
                session_token: token,
                last_ack_tick: 0,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let env = resumed_client
        .recv_until(TIMEOUT, |env| {
            env.kind == msg_kind::SESSION_RESUMED || env.kind == msg_kind::ERROR
        })
        .await
        .expect("reconnect reply");
    assert_eq!(env.kind, msg_kind::SESSION_RESUMED, "{:?}", env.payload);
    let resumed: SessionResumed = serde_json::from_value(env.payload).unwrap();
    assert_eq!(resumed.player_id, joined_first.player_id);
    assert_eq!(resumed.state.available_regions.len(), 8);
    assert_eq!(resumed.snapshot.room.map_id, "banquet_hall");
    assert!(
        resumed.snapshot.players.len() <= 150,
        "reconnect snapshot must stay inside AOI cap"
    );
    assert!(resumed
        .snapshot
        .players
        .iter()
        .any(|player| player.player_id == joined_first.player_id));
    assert_eq!(
        resumed
            .snapshot
            .festival
            .as_ref()
            .and_then(|state| state.active.as_ref())
            .map(|festival| festival.festival_id.as_str()),
        Some("winter_solstice")
    );

    // The reconnected client is registered for large-room deltas again.
    let delta = recv_delta(&mut resumed_client, |delta| delta.tick > 0).await;
    assert!(delta.tick >= resumed.snapshot.tick);

    server.shutdown().await;
}

async fn recv_delta<F>(client: &mut NetClient, mut predicate: F) -> DeltaSnapshot
where
    F: FnMut(&DeltaSnapshot) -> bool,
{
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "delta snapshot timeout");
        let env = client
            .recv_timeout(remaining)
            .await
            .expect("delta snapshot");
        if env.kind != msg_kind::DELTA_SNAPSHOT {
            continue;
        }
        let Ok(delta) = serde_json::from_value::<DeltaSnapshot>(env.payload) else {
            continue;
        };
        if predicate(&delta) {
            return delta;
        }
    }
}
