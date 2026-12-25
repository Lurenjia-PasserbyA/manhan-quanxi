// SPDX-License-Identifier: Apache-2.0
//! M4 feature demo: `cargo run -p mhqs-server --example m4_demo`.
//!
//! Walks through UGC review gate, server-clock festival, banquet zones +
//! ambient crowd, collection unlocks, quality advice and large-room deltas.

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
const WINTER_NOW_MS: u64 = 1_798_099_200_000;
const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
];

async fn join(addr: &str, name: &str) -> (NetClient, JoinResponse) {
    let mut client = NetClient::connect(addr).await.expect("connect");
    client.hello("m4-demo").await.expect("hello");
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
    let env = client
        .recv_until(TIMEOUT, |env| {
            env.kind == msg_kind::JOIN_OK || env.kind == msg_kind::ERROR
        })
        .await
        .expect("join reply");
    assert_eq!(env.kind, msg_kind::JOIN_OK, "{:?}", env.payload);
    let joined: JoinResponse = serde_json::from_value(env.payload).unwrap();
    (client, joined)
}

async fn recv_kind(client: &mut NetClient, kind: &str) -> Envelope {
    client
        .recv_until(TIMEOUT, |env| env.kind == kind)
        .await
        .unwrap_or_else(|err| panic!("waiting for {kind}: {err}"))
}

async fn recv_error(client: &mut NetClient) -> ServerError {
    recv_kind(client, msg_kind::ERROR)
        .await
        .decode_error()
        .expect("decode error")
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let root = std::env::var("MHQS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    let map = MapDefinition::load(root.join("maps/banquet_hall.json")).unwrap();
    let temp = std::env::temp_dir().join(format!("mhqs-m4-demo-{}", std::process::id()));
    let ugc = Arc::new(UgcService::open_in_memory(&temp).unwrap());

    let mut config = ServerConfig::new(map);
    config.addr = "127.0.0.1:0".into();
    config.max_players = 100;
    config.delta_snapshot_threshold = 3;
    config.aoi_radius = 9.0;
    config.ugc = Some(ugc.clone());
    config.clock_override_ms = Some(WINTER_NOW_MS);
    let server = spawn_server(config).await.expect("spawn server");
    let addr = server.addr.to_string();
    println!("mhqs-server (M4) listening on {addr}\n");

    println!("== 1. 宴会地图分区 + 路人氛围 + 节日 ==");
    let mut clients = Vec::new();
    for name in ["阿福", "小翠", "老周"] {
        let (client, _joined) = join(&addr, name).await;
        clients.push(client);
    }
    let (fourth, fourth_join) = join(&addr, "阿满").await;
    clients.push(fourth);
    println!(
        "map={} regions={:?}",
        fourth_join.state.map_id, fourth_join.state.available_regions
    );
    println!(
        "player#{} spawn region={} | ambient near viewer={} (first: {:?})",
        fourth_join.player_id,
        fourth_join.snapshot.players[0].region,
        fourth_join.snapshot.ambient.len(),
        fourth_join
            .snapshot
            .ambient
            .first()
            .map(|npc| format!("{}:{}:{}", npc.id, npc.kind, npc.state))
    );
    let festival = fourth_join.snapshot.festival.as_ref().unwrap();
    let active = festival.active.as_ref().unwrap();
    println!(
        "festival(server clock) active={} ({}) color={} decorations={:?} upcoming={:?}",
        active.festival_id,
        active.name,
        active.theme_color,
        active.decorations,
        festival
            .upcoming
            .iter()
            .map(|f| f.festival_id.as_str())
            .collect::<Vec<_>>()
    );

    println!("\n== 2. 画质建议（100 人默认中/低档，wasm 关闭模糊/MSAA）==");
    for (platform, level) in [("native", "high"), ("wasm", "high")] {
        clients[0]
            .send(
                msg_kind::QUALITY_REPORT,
                json!({"level": level, "platform": platform}),
            )
            .await
            .unwrap();
        let advice: QualityAdvice = serde_json::from_value(
            recv_kind(&mut clients[0], msg_kind::QUALITY_ADVICE)
                .await
                .payload,
        )
        .unwrap();
        println!(
            "{platform}/{level} -> level={} snapshot_hz={} max_visible={} blur_off={} msaa_off={} shadow={} notes={:?}",
            advice.level,
            advice.snapshot_hz,
            advice.max_visible_players,
            advice.disable_motion_blur,
            advice.disable_msaa,
            advice.shadow_resolution,
            advice.notes
        );
    }

    println!("\n== 3. 开席联动路人 + 收集册（参与型解锁，无完成度/分数）==");
    clients[0]
        .send(
            msg_kind::BANQUET_EVENT,
            json!({"kind": "open", "table_id": "main_1"}),
        )
        .await
        .unwrap();
    let event = recv_kind(&mut clients[0], msg_kind::BANQUET_EVENT_BROADCAST).await;
    let event: AtmosphereEventSnapshot = serde_json::from_value(event.payload).unwrap();
    println!("banquet broadcast: {} — {}", event.kind, event.message);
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
    for entry in &collection.entries {
        println!(
            "  unlocked [{}] {} ({}) via {}",
            entry.collection_type, entry.label, entry.target_id, entry.source_ref
        );
    }

    println!("\n== 4. 大房增量快照（AOI + DeltaSnapshot）==");
    let mut delta: Option<DeltaSnapshot> = None;
    for _ in 0..40 {
        let env = clients[0]
            .recv_timeout(Duration::from_millis(500))
            .await
            .expect("delta snapshot");
        if env.kind == msg_kind::DELTA_SNAPSHOT {
            delta = serde_json::from_value(env.payload).ok();
            break;
        }
    }
    let delta = delta.expect("large-room delta snapshot");
    println!(
        "delta full={} tick={} players_updated={} ambient_updated={} stations={} festival={} payload≈{}B",
        delta.full,
        delta.tick,
        delta.players_updated.len(),
        delta.ambient_updated.len(),
        delta.stations.as_ref().map(Vec::len).unwrap_or(0),
        delta.festival.is_some(),
        serde_json::to_string(&delta).unwrap().len()
    );

    println!("\n== 5. UGC 上传→扫描→人工审核→清单下发→举报→下架 ==");
    clients[0]
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    println!("manifest before upload: {} approved", manifest.assets.len());

    let mut risky = PNG.to_vec();
    risky.extend_from_slice(b"<script>evil()</script>");
    clients[0]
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
        recv_kind(&mut clients[0], msg_kind::ASSET_UPLOAD_STATUS)
            .await
            .payload,
    )
    .unwrap();
    println!(
        "risky upload -> status={} note={:?}",
        risky_status.status, risky_status.review_note
    );

    clients[0]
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
        recv_kind(&mut clients[0], msg_kind::ASSET_UPLOAD_STATUS)
            .await
            .payload,
    )
    .unwrap();
    let asset_id = status.asset_id.clone();
    println!(
        "clean upload -> asset={} status={} size={} sha256={}...",
        asset_id,
        status.status,
        status.size_bytes,
        &status.sha256[..12]
    );

    clients[0]
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    println!(
        "manifest before review: {} approved (未审核不下发)",
        manifest.assets.len()
    );
    clients[0]
        .send(
            msg_kind::ASSET_FETCH,
            serde_json::to_value(AssetFetchRequest {
                asset_id: asset_id.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let denied = recv_error(&mut clients[0]).await;
    println!("fetch before approval rejected: {}", denied.code.label());

    let approved = ugc
        .review(
            &asset_id,
            true,
            "moderator",
            "clean asset",
            WINTER_NOW_MS + 10,
        )
        .unwrap();
    println!(
        "moderator approved -> status={} storage_key={}",
        approved.status.as_str(),
        approved.storage_key
    );

    clients[0]
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    println!(
        "manifest after approval: {} asset(s) -> {}",
        manifest.assets.len(),
        manifest.assets[0].asset_id
    );
    clients[0]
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
        recv_kind(&mut clients[0], msg_kind::ASSET_FETCH_RESULT)
            .await
            .payload,
    )
    .unwrap();
    println!(
        "approved fetch ok: {} bytes, hash intact={}",
        fetched.size_bytes,
        hex::decode(&fetched.data_hex).unwrap() == PNG
    );

    clients[0]
        .send(
            msg_kind::REPORT_SUBMIT,
            serde_json::to_value(ReportSubmit {
                request_id: 1,
                target_type: "asset".into(),
                target_id: asset_id.clone(),
                reason: "copyright".into(),
                details: "demo claim".into(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let receipt: ReportReceipt = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::REPORT_RECEIPT)
            .await
            .payload,
    )
    .unwrap();
    println!(
        "report stored: {} status={}",
        receipt.report_id, receipt.status
    );
    ugc.takedown(&asset_id, "demo takedown", WINTER_NOW_MS + 20)
        .unwrap();
    clients[0]
        .send(msg_kind::ASSET_MANIFEST, json!({}))
        .await
        .unwrap();
    let manifest: AssetManifest = serde_json::from_value(
        recv_kind(&mut clients[0], msg_kind::ASSET_MANIFEST)
            .await
            .payload,
    )
    .unwrap();
    clients[0]
        .send(
            msg_kind::ASSET_FETCH,
            serde_json::to_value(AssetFetchRequest {
                asset_id: asset_id.clone(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let taken = recv_error(&mut clients[0]).await;
    println!(
        "after takedown: manifest={} fetch={}",
        manifest.assets.len(),
        taken.code.label()
    );

    server.shutdown().await;
    std::fs::remove_dir_all(temp).ok();
    println!("\nM4 DEMO: PASS");
}
