// SPDX-License-Identifier: Apache-2.0
//! 100-player scale acceptance test (M4 / ARCHITECTURE §5):
//!
//! * 100 concurrent clients join a zoned room, 101st is rejected `RoomFull`;
//! * server tick p95 ≤ 12 ms;
//! * per-client snapshot p95 ≤ 3 KB, hard max ≤ 8 KB;
//! * AOI visible entities per player ≤ 150;
//! * steady-state client bandwidth avg ≤ 48 kbps, peak (250 ms) ≤ 128 kbps;
//! * large rooms downgrade snapshots from 20 Hz to 15 Hz using delta snapshots.

use std::time::Duration;

use mhqs_net::{NetClient, NetError};
use mhqs_protocol::*;
use mhqs_scene::MapDefinition;
use mhqs_server::{
    spawn_server, MetricsSummary, ServerConfig, AOI_ENTITY_CAP, SNAPSHOT_HARD_MAX_BYTES,
    SNAPSHOT_P95_BUDGET_BYTES, TICK_P95_BUDGET_MS,
};
use serde_json::json;
use tokio::time::Instant;

use std::path::PathBuf;

const CLIENTS: usize = 100;
const WARMUP: Duration = Duration::from_millis(450);
const STEADY: Duration = Duration::from_millis(3200);

fn hall() -> MapDefinition {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    MapDefinition::load(root.join("maps/banquet_hall.json")).unwrap()
}

#[derive(Debug, Default)]
struct BotReport {
    player_id: u64,
    avg_kbps: f64,
    peak_kbps: f64,
    deltas: u32,
    full_deltas: u32,
    max_full_players: usize,
    elapsed_ms: u128,
    errors: Vec<String>,
}

async fn recv_join(client: &mut NetClient, player_name: &str) -> Result<JoinResponse, ServerError> {
    client
        .send(
            msg_kind::JOIN,
            serde_json::to_value(JoinRequest {
                room_id: 1,
                player_name: player_name.to_string(),
                view: None,
                skin: None,
                theme: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let env = client
        .recv_until(Duration::from_secs(5), |env| {
            env.kind == msg_kind::JOIN_OK || env.kind == msg_kind::ERROR
        })
        .await
        .expect("join reply");
    if env.kind == msg_kind::ERROR {
        return Err(env.decode_error().expect("decode error"));
    }
    Ok(serde_json::from_value(env.payload).unwrap())
}

async fn run_bot(mut client: NetClient, player_id: u64, index: usize) -> BotReport {
    let mut report = BotReport {
        player_id,
        ..Default::default()
    };
    // Warmup: drain initial full snapshots so steady-state measurement starts
    // from a synchronized baseline.
    let warmup_end = Instant::now() + WARMUP;
    while Instant::now() < warmup_end {
        match client.recv_timeout(Duration::from_millis(20)).await {
            Ok(_) => {}
            Err(NetError::Timeout) => {}
            Err(err) => {
                report.errors.push(format!("warmup: {err}"));
                return report;
            }
        }
    }
    client.reset_bytes_received();
    let steady_start = Instant::now();
    let deadline = steady_start + STEADY;
    // Phase-offset each bot so movement is staggered (still ~44% duty cycle).
    let offset = (index % 16) as f32 * 0.1;
    let mut seq: u64 = 0;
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
        let moving = phase < 0.6;
        if moving && now >= next_send {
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
                report.errors.push("send input failed".into());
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
                            report.max_full_players =
                                report.max_full_players.max(delta.players_updated.len());
                        }
                    } else {
                        report.errors.push("undecodable delta snapshot".into());
                    }
                }
            }
            Err(NetError::Timeout) => {}
            Err(err) => {
                report.errors.push(format!("recv: {err}"));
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
    if window_bytes > 0 {
        let window_elapsed = Instant::now().duration_since(window_start).as_secs_f64();
        if window_elapsed > 0.0 {
            let kbps = window_bytes as f64 * 8.0 / window_elapsed / 1000.0;
            peak_kbps = peak_kbps.max(kbps);
        }
    }
    let elapsed = steady_start.elapsed();
    report.elapsed_ms = elapsed.as_millis();
    let total_bytes = client.bytes_received();
    report.avg_kbps = total_bytes as f64 * 8.0 / elapsed.as_secs_f64() / 1000.0;
    report.peak_kbps = peak_kbps;
    report
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hundred_clients_meet_tick_snapshot_aoi_and_bandwidth_budgets() {
    let mut config = ServerConfig::new(hall());
    config.addr = "127.0.0.1:0".into();
    config.max_players = CLIENTS;
    config.delta_snapshot_threshold = 12;
    config.large_room_snapshot_hz = 15;
    config.aoi_radius = 4.0;
    let server = spawn_server(config).await.expect("spawn server");
    let addr = server.addr.to_string();

    // Join 100 clients (large-room mode engages after the 13th).
    let mut clients = Vec::with_capacity(CLIENTS);
    let join_started = Instant::now();
    for index in 0..CLIENTS {
        let mut client = NetClient::connect(&addr).await.expect("connect");
        let hello = client.hello("scale-100").await.expect("hello");
        assert_eq!(hello.protocol, PROTOCOL_VERSION);
        let joined = recv_join(&mut client, &format!("食客{}", index + 1))
            .await
            .unwrap_or_else(|err| panic!("client {index} join failed: {err:?}"));
        assert_eq!(joined.player_id as usize, index + 1);
        if index >= 12 {
            assert!(
                joined.snapshot.players.len() <= 150,
                "AOI join snapshot too large: {}",
                joined.snapshot.players.len()
            );
        }
        clients.push((client, joined.player_id));
    }
    let join_elapsed = join_started.elapsed();

    // 101st client is rejected with RoomFull and does not disturb the room.
    let mut extra = NetClient::connect(&addr).await.expect("connect extra");
    extra.hello("scale-100").await.expect("hello extra");
    let err = recv_join(&mut extra, "第101人").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::RoomFull);
    drop(extra);

    // Run all 100 bots concurrently: staggered movement, delta accounting.
    let mut handles = Vec::with_capacity(CLIENTS);
    for (index, (client, player_id)) in clients.into_iter().enumerate() {
        handles.push(tokio::spawn(run_bot(client, player_id, index)));
    }
    let mut reports = Vec::with_capacity(CLIENTS);
    for handle in handles {
        reports.push(handle.await.expect("bot task"));
    }
    let summary: MetricsSummary = server.metrics_summary();
    server.shutdown().await;

    let errors: Vec<String> = reports
        .iter()
        .flat_map(|report| {
            report
                .errors
                .iter()
                .map(move |e| format!("p{}: {e}", report.player_id))
        })
        .collect();
    assert!(errors.is_empty(), "bot errors: {errors:?}");

    let max_avg_kbps = reports.iter().map(|r| r.avg_kbps).fold(0.0, f64::max);
    let max_peak_kbps = reports.iter().map(|r| r.peak_kbps).fold(0.0, f64::max);
    let min_deltas = reports.iter().map(|r| r.deltas).min().unwrap_or(0);
    let max_deltas = reports.iter().map(|r| r.deltas).max().unwrap_or(0);
    let max_full_players = reports
        .iter()
        .map(|r| r.max_full_players)
        .max()
        .unwrap_or(0);
    let avg_rate_lo = min_deltas as f64 / (STEADY.as_secs_f64() + 0.2);
    let avg_rate_hi = max_deltas as f64 / (STEADY.as_secs_f64() - 0.1);
    let max_full_deltas = reports.iter().map(|r| r.full_deltas).max().unwrap_or(0);

    println!("=== 100-player scale report ===");
    println!("join_elapsed_ms={}", join_elapsed.as_millis());
    println!(
        "tick_p95_ms={:.3} tick_max_ms={:.3}",
        summary.tick_p95_ms, summary.tick_max_ms
    );
    println!(
        "snapshot_p95_bytes={} snapshot_max_bytes={} snapshots={} large_mode={} dropped={}",
        summary.snapshot_p95_bytes,
        summary.snapshot_max_bytes,
        summary.snapshots,
        summary.large_mode_snapshots,
        summary.dropped_snapshots
    );
    println!("max_visible_entities={}", summary.max_visible_entities);
    println!(
        "deltas_per_client={min_deltas}..={max_deltas} (rate {:.1}..={:.1} Hz)",
        avg_rate_lo, avg_rate_hi
    );
    println!("max_full_deltas_in_steady={max_full_deltas} max_full_players={max_full_players}");
    println!("max_avg_kbps={max_avg_kbps:.2} max_peak_kbps={max_peak_kbps:.2}");

    // Budget assertions (docs/ARCHITECTURE.md §5).
    assert!(summary.ticks >= 30, "server ticked: {}", summary.ticks);
    assert!(
        summary.tick_p95_ms <= TICK_P95_BUDGET_MS,
        "tick p95 {:.3} ms exceeds {TICK_P95_BUDGET_MS} ms",
        summary.tick_p95_ms
    );
    assert!(
        summary.snapshot_p95_bytes <= SNAPSHOT_P95_BUDGET_BYTES,
        "snapshot p95 {} bytes exceeds {SNAPSHOT_P95_BUDGET_BYTES}",
        summary.snapshot_p95_bytes
    );
    assert!(
        summary.snapshot_max_bytes <= SNAPSHOT_HARD_MAX_BYTES,
        "snapshot max {} bytes exceeds {SNAPSHOT_HARD_MAX_BYTES}",
        summary.snapshot_max_bytes
    );
    assert!(
        summary.max_visible_entities <= AOI_ENTITY_CAP,
        "AOI entities {} exceed {AOI_ENTITY_CAP}",
        summary.max_visible_entities
    );
    assert!(summary.large_mode_snapshots > 0, "large-room mode was used");
    assert!(
        max_avg_kbps <= 48.0,
        "avg bandwidth {max_avg_kbps:.2} kbps exceeds 48 kbps"
    );
    assert!(
        max_peak_kbps <= 128.0,
        "peak bandwidth {max_peak_kbps:.2} kbps exceeds 128 kbps"
    );
    assert!(min_deltas > 0, "every client must receive deltas");
    assert!(
        avg_rate_hi <= 18.0,
        "large room must downgrade snapshot rate to 15 Hz (upper bound {avg_rate_hi:.1} Hz)"
    );
    assert!(
        avg_rate_lo >= 5.0,
        "snapshot rate too low: {avg_rate_lo:.1} Hz"
    );
    assert!(
        max_full_deltas <= 1,
        "steady state should not resend full deltas"
    );
    assert!(
        max_full_players <= 150,
        "full delta exceeded AOI cap: {max_full_players}"
    );
    let _ = json!({});
}
