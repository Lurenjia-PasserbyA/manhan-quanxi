// SPDX-License-Identifier: Apache-2.0
//! 100-player stress demo: `cargo run -p mhqs-server --release --example scale_100`.
//!
//! Spawns a 100-player zoned banquet room, connects 100 bots that take turns
//! walking around, and prints tick/snapshot/AOI/bandwidth metrics measured on
//! the server. Exits non-zero if any ARCHITECTURE §5 budget is exceeded.

use std::path::PathBuf;
use std::time::Duration;

use mhqs_net::{NetClient, NetError};
use mhqs_protocol::*;
use mhqs_scene::MapDefinition;
use mhqs_server::{
    spawn_server, ServerConfig, AOI_ENTITY_CAP, SNAPSHOT_HARD_MAX_BYTES, SNAPSHOT_P95_BUDGET_BYTES,
    TICK_P95_BUDGET_MS,
};
use tokio::time::Instant;

const CLIENTS: usize = 100;
const WARMUP: Duration = Duration::from_millis(450);
const STEADY: Duration = Duration::from_millis(3200);

struct BotReport {
    avg_kbps: f64,
    peak_kbps: f64,
    deltas: u32,
    full_deltas: u32,
    errors: Vec<String>,
}

async fn run_bot(mut client: NetClient, index: usize) -> BotReport {
    let mut report = BotReport {
        avg_kbps: 0.0,
        peak_kbps: 0.0,
        deltas: 0,
        full_deltas: 0,
        errors: Vec::new(),
    };
    let warmup_end = Instant::now() + WARMUP;
    while Instant::now() < warmup_end {
        match client.recv_timeout(Duration::from_millis(20)).await {
            Ok(_) | Err(NetError::Timeout) => {}
            Err(err) => {
                report.errors.push(err.to_string());
                return report;
            }
        }
    }
    client.reset_bytes_received();
    let steady_start = Instant::now();
    let deadline = steady_start + STEADY;
    let offset = (index % 16) as f32 * 0.1;
    let mut seq = 0u64;
    let mut next_send = Instant::now() + Duration::from_millis((offset * 100.0) as u64 % 400);
    let mut last_bytes = 0u64;
    let mut window_start = Instant::now();
    let mut window_bytes = 0u64;
    let mut peak_kbps = 0.0f64;
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let elapsed = steady_start.elapsed().as_secs_f32();
        let phase = (elapsed + offset) % 1.7;
        if phase < 0.6 && now >= next_send {
            seq += 1;
            let frame = InputFrame {
                seq,
                move_x: 0.0,
                move_y: 1.0,
                yaw: std::f32::consts::PI,
                client_tick: seq,
            };
            if client
                .send(msg_kind::INPUT, serde_json::to_value(frame).unwrap())
                .await
                .is_err()
            {
                report.errors.push("send failed".into());
                break;
            }
            next_send = now + Duration::from_millis(33);
        }
        match client.recv_timeout(Duration::from_millis(25)).await {
            Ok(env) => {
                if env.kind == msg_kind::DELTA_SNAPSHOT {
                    if let Ok(delta) = serde_json::from_value::<DeltaSnapshot>(env.payload) {
                        report.deltas += 1;
                        if delta.full {
                            report.full_deltas += 1;
                        }
                    }
                }
            }
            Err(NetError::Timeout) => {}
            Err(err) => {
                report.errors.push(err.to_string());
                break;
            }
        }
        let total = client.bytes_received();
        let delta_bytes = total.saturating_sub(last_bytes);
        last_bytes = total;
        if delta_bytes > 0 {
            window_bytes += delta_bytes;
            let now = Instant::now();
            let window_elapsed = now.duration_since(window_start);
            if window_elapsed >= Duration::from_millis(250) {
                let kbps = window_bytes as f64 * 8.0 / window_elapsed.as_secs_f64() / 1000.0;
                peak_kbps = peak_kbps.max(kbps);
                window_start = now;
                window_bytes = 0;
            }
        }
    }
    let elapsed = steady_start.elapsed();
    report.avg_kbps = client.bytes_received() as f64 * 8.0 / elapsed.as_secs_f64() / 1000.0;
    report.peak_kbps = peak_kbps.max(report.peak_kbps);
    report
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let root = std::env::var("MHQS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    let map = MapDefinition::load(root.join("maps/banquet_hall.json"))
        .expect("load maps/banquet_hall.json");
    let mut config = ServerConfig::new(map);
    config.addr = "127.0.0.1:0".into();
    config.max_players = CLIENTS;
    config.large_room_snapshot_hz = 15;
    let server = spawn_server(config).await.expect("spawn server");
    let addr = server.addr.to_string();
    println!("room listening on {addr} (max {CLIENTS} players, banquet_hall)");

    let mut clients = Vec::with_capacity(CLIENTS);
    let join_started = Instant::now();
    for index in 0..CLIENTS {
        let mut client = NetClient::connect(&addr).await.expect("connect");
        client.hello("scale-100").await.expect("hello");
        client
            .send(
                msg_kind::JOIN,
                serde_json::to_value(JoinRequest {
                    room_id: 1,
                    player_name: format!("食客{}", index + 1),
                    view: None,
                    skin: None,
                    theme: None,
                })
                .unwrap(),
            )
            .await
            .unwrap();
        let reply = client
            .recv_until(Duration::from_secs(5), |env| {
                env.kind == msg_kind::JOIN_OK || env.kind == msg_kind::ERROR
            })
            .await
            .expect("join reply");
        assert_eq!(reply.kind, msg_kind::JOIN_OK, "{:?}", reply.payload);
        clients.push(client);
    }
    let join_elapsed = join_started.elapsed();

    let mut extra = NetClient::connect(&addr).await.expect("connect extra");
    extra.hello("scale-100").await.expect("hello");
    extra
        .send(
            msg_kind::JOIN,
            serde_json::to_value(JoinRequest {
                room_id: 1,
                player_name: "第101人".into(),
                view: None,
                skin: None,
                theme: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let overflow = extra
        .recv_until(Duration::from_secs(3), |env| env.kind == msg_kind::ERROR)
        .await
        .expect("room-full reply")
        .decode_error()
        .expect("decode error");
    println!(
        "101st client rejected: {} ({})",
        overflow.code.label(),
        overflow.message
    );

    let mut handles = Vec::with_capacity(CLIENTS);
    for (index, client) in clients.into_iter().enumerate() {
        handles.push(tokio::spawn(run_bot(client, index)));
    }
    let mut reports = Vec::with_capacity(CLIENTS);
    for handle in handles {
        reports.push(handle.await.expect("bot task"));
    }
    let summary = server.metrics_summary();
    server.shutdown().await;

    let max_avg = reports.iter().map(|r| r.avg_kbps).fold(0.0, f64::max);
    let max_peak = reports.iter().map(|r| r.peak_kbps).fold(0.0, f64::max);
    let min_deltas = reports.iter().map(|r| r.deltas).min().unwrap_or(0);
    let max_deltas = reports.iter().map(|r| r.deltas).max().unwrap_or(0);
    let steady_secs = STEADY.as_secs_f64();
    let errors: Vec<&str> = reports
        .iter()
        .flat_map(|r| r.errors.iter().map(String::as_str))
        .collect();

    println!("\n=== 100-player scale report ===");
    println!("join_elapsed_ms       : {}", join_elapsed.as_millis());
    println!(
        "tick                  : {} ticks, p95 {:.3} ms (budget ≤ {TICK_P95_BUDGET_MS} ms), max {:.3} ms",
        summary.ticks, summary.tick_p95_ms, summary.tick_max_ms
    );
    println!(
        "snapshot              : p95 {} B (budget ≤ {SNAPSHOT_P95_BUDGET_BYTES} B), max {} B (hard ≤ {SNAPSHOT_HARD_MAX_BYTES} B)",
        summary.snapshot_p95_bytes, summary.snapshot_max_bytes
    );
    println!(
        "snapshots sent        : {} total ({} large-mode delta, {} dropped)",
        summary.snapshots, summary.large_mode_snapshots, summary.dropped_snapshots
    );
    println!(
        "AOI visible entities  : max {} (cap ≤ {AOI_ENTITY_CAP})",
        summary.max_visible_entities
    );
    println!(
        "delta snapshots/client: {min_deltas}..={max_deltas} (±{:.1}..{:.1} Hz, target 15 Hz)",
        min_deltas as f64 / (steady_secs + 0.2),
        max_deltas as f64 / (steady_secs - 0.1)
    );
    println!("bandwidth/client      : avg max {max_avg:.2} kbps (≤ 48), peak max {max_peak:.2} kbps (≤ 128)");
    println!("client errors         : {}", errors.len());

    let ok = errors.is_empty()
        && summary.tick_p95_ms <= TICK_P95_BUDGET_MS
        && summary.snapshot_p95_bytes <= SNAPSHOT_P95_BUDGET_BYTES
        && summary.snapshot_max_bytes <= SNAPSHOT_HARD_MAX_BYTES
        && summary.max_visible_entities <= AOI_ENTITY_CAP
        && summary.large_mode_snapshots > 0
        && max_avg <= 48.0
        && max_peak <= 128.0;
    println!("\nresult: {}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        std::process::exit(1);
    }
}
