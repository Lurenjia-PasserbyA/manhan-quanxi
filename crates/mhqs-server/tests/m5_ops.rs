// SPDX-License-Identifier: Apache-2.0
//! M5 operations tests: admin health/metrics endpoint, redacted structured
//! logs and backup/verify/restore-drill/restore CLI flows.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use mhqs_data::UgcService;
use mhqs_game::CollectionEntry;
use mhqs_net::NetClient;
use mhqs_protocol::*;
use mhqs_scene::MapDefinition;
use mhqs_server::{spawn_server, ServerConfig};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TIMEOUT: Duration = Duration::from_secs(3);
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

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mhqs-m5-{tag}-{}-{}",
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
    client.hello("m5-test").await.expect("hello");
    client
}

async fn join(addr: &str, name: &str, room_id: u64) -> (NetClient, Envelope) {
    let mut client = connect(addr).await;
    client
        .send(
            msg_kind::JOIN,
            serde_json::to_value(JoinRequest {
                room_id,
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
    (client, reply)
}

async fn http_request(addr: SocketAddr, request: &str) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n").expect("http response");
    let status: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    (status, json)
}

async fn http_get(addr: SocketAddr, path: &str) -> (u16, Value) {
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    http_request(addr, &request).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admin_health_metrics_and_redacted_logs() {
    let dir = temp_dir("admin");
    let log_dir = dir.join("logs");
    let ugc = Arc::new(UgcService::open_in_memory(dir.join("data")).unwrap());
    let mut config = ServerConfig::new(kitchen());
    config.addr = "127.0.0.1:0".into();
    config.admin_addr = Some("127.0.0.1:0".into());
    config.log_dir = Some(log_dir.clone());
    config.log_max_bytes = 8 * 1024;
    config.max_players = 8;
    config.ugc = Some(ugc);
    let server = spawn_server(config).await.expect("spawn server");
    let addr = server.addr.to_string();
    let admin = server.admin_addr.expect("admin listener bound");

    let (client, reply) = join(&addr, "阿福", 1).await;
    assert_eq!(reply.kind, msg_kind::JOIN_OK);
    let joined: JoinResponse = serde_json::from_value(reply.payload).unwrap();
    let secret_token = joined.session_token.clone();

    // A rejected join is logged at error level.
    let (_bad, bad_reply) = join(&addr, "迷路", 99).await;
    assert_eq!(bad_reply.kind, msg_kind::ERROR);

    tokio::time::sleep(Duration::from_millis(120)).await;

    let (status, health) = http_get(admin, "/healthz").await;
    assert_eq!(status, 200);
    assert_eq!(health["status"], "ok");
    assert_eq!(health["room_id"], 1);
    assert_eq!(health["players"], 1);
    assert_eq!(health["connected"], 1);
    assert_eq!(health["max_players"], 8);
    assert_eq!(health["ugc_enabled"], true);
    assert_eq!(health["log_enabled"], true);
    assert_eq!(health["degraded"], false);
    assert!(health["metrics"]["ticks"].as_u64().unwrap() >= 1);
    assert_eq!(health["budgets"]["tick_p95_ms"], 12.0);
    assert_eq!(health["budgets"]["aoi_entity_cap"], 150);

    let (status, metrics) = http_get(admin, "/metrics").await;
    assert_eq!(status, 200);
    assert_eq!(metrics["status"], "ok");
    assert!(metrics["metrics"]["snapshots"].as_u64().unwrap() >= 1);
    assert!(
        metrics["budgets"]["snapshot_hard_max_bytes"]
            .as_u64()
            .unwrap()
            == 8192
    );

    let (status, missing) = http_get(admin, "/nope").await;
    assert_eq!(status, 404);
    assert_eq!(missing["error"], "not_found");
    let (status, _) = http_request(
        admin,
        "POST /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(status, 405);

    let log_text = std::fs::read_to_string(log_dir.join("server.log")).expect("server.log");
    assert!(
        log_text.contains("\"event\":\"server_start\""),
        "{log_text}"
    );
    assert!(log_text.contains("\"event\":\"join\""), "{log_text}");
    assert!(
        log_text.contains("\"event\":\"join_rejected\""),
        "{log_text}"
    );
    assert!(!log_text.contains(&secret_token), "session token leaked");
    for line in log_text.lines() {
        let value: Value = serde_json::from_str(line).expect("json log line");
        assert!(value["ts_ms"].is_u64());
        assert!(value["level"].is_string());
        assert!(value["event"].is_string());
    }

    drop(client);
    server.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

fn run_server_cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mhqs-server"))
        .args(args)
        .output()
        .expect("run mhqs-server cli")
}

#[test]
fn backup_verify_drill_and_restore_cli_roundtrip() {
    let dir = temp_dir("cli-backup");
    let data_dir = dir.join("data");
    let db = data_dir.join("ugc.sqlite3");
    {
        let service = UgcService::open(&data_dir, &db).unwrap();
        let outcome = service
            .submit_and_scan(3, "dish.png", "image/png", PNG, "self-authored", 100)
            .unwrap();
        service
            .review(&outcome.asset.asset_id, true, "mod", "ok", 200)
            .unwrap();
        service
            .unlock_collection(
                3,
                &CollectionEntry {
                    collection_type: "recipe".into(),
                    target_id: "recipe:cabbage".into(),
                    label: "清炒白菜".into(),
                    source_ref: "interact:plated".into(),
                    unlocked_at_ms: 300,
                },
            )
            .unwrap();
    }
    let backups = dir.join("backups");
    let data_str = data_dir.to_str().unwrap();
    let backups_str = backups.to_str().unwrap();

    let out = run_server_cli(&["--backup-now", backups_str, "--ugc-dir", data_str]);
    assert!(
        out.status.success(),
        "backup failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let record: Value = serde_json::from_slice(&out.stdout).expect("backup json");
    assert_eq!(record["scope"], "full");
    assert_eq!(record["sha256"].as_str().unwrap().len(), 64);
    let file = dir.join(record["storage_key"].as_str().unwrap());
    assert!(file.is_file());
    let file_str = file.to_str().unwrap();

    let out = run_server_cli(&["--backup-verify", file_str]);
    assert!(out.status.success());
    let verification: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(verification["ok"], true);
    assert_eq!(verification["assets"], 1);
    assert_eq!(verification["collection_records"], 1);
    assert_eq!(verification["schema_version"], 4);

    let out = run_server_cli(&["--restore-drill", file_str]);
    assert!(
        out.status.success(),
        "drill failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let drill: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(drill["ok"], true);
    assert_eq!(drill["assets"], 1);
    assert_eq!(drill["collection_records"], 1);

    // Mutate the live database, then require explicit confirmation to restore.
    {
        let service = UgcService::open(&data_dir, &db).unwrap();
        service
            .unlock_collection(
                4,
                &CollectionEntry {
                    collection_type: "skin".into(),
                    target_id: "chef_jade".into(),
                    label: "青玉厨衣".into(),
                    source_ref: "banquet:open".into(),
                    unlocked_at_ms: 400,
                },
            )
            .unwrap();
    }
    let refused = run_server_cli(&["--restore", file_str, "--ugc-dir", data_str]);
    assert!(!refused.status.success(), "restore must require --yes");

    let out = run_server_cli(&["--restore", file_str, "--ugc-dir", data_str, "--yes"]);
    assert!(
        out.status.success(),
        "restore failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let restored: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(restored["ok"], true);
    assert_eq!(restored["assets"], 1);
    assert_eq!(restored["collection_records"], 1);

    let service = UgcService::open(&data_dir, &db).unwrap();
    assert_eq!(service.list_collection(3).unwrap().len(), 1);
    assert!(service.list_collection(4).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
