// SPDX-License-Identifier: Apache-2.0
//! Read-only HTTP health and metrics endpoint (M5).
//!
//! The admin listener is separate from the game port and exposes only
//! `/healthz` and `/metrics` as JSON. It never accepts game input and never
//! exposes session tokens or raw player data.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::metrics::{
    AOI_ENTITY_CAP, SNAPSHOT_HARD_MAX_BYTES, SNAPSHOT_P95_BUDGET_BYTES, TICK_P95_BUDGET_MS,
};
use crate::ServerContext;

/// Spawn the admin HTTP listener loop.
pub(crate) fn spawn_admin_task(
    listener: TcpListener,
    ctx: Arc<ServerContext>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                result = listener.accept() => match result {
                    Ok((stream, _peer)) => {
                        let ctx = ctx.clone();
                        tokio::spawn(async move {
                            handle_admin_connection(stream, ctx).await;
                        });
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    })
}

async fn handle_admin_connection(mut stream: TcpStream, ctx: Arc<ServerContext>) {
    let mut buf = [0u8; 1024];
    let read = match tokio::time::timeout(Duration::from_millis(500), stream.read(&mut buf)).await {
        Ok(Ok(read)) => read,
        _ => return,
    };
    if read == 0 {
        return;
    }
    let request = String::from_utf8_lossy(&buf[..read]);
    let mut parts = request.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or(raw_path);
    let (status, body) = if method != "GET" {
        (
            "405 Method Not Allowed",
            json!({"error": "method_not_allowed"}),
        )
    } else {
        match path {
            "/healthz" => ("200 OK", health_json(&ctx).await),
            "/metrics" => ("200 OK", metrics_json(&ctx).await),
            _ => ("404 Not Found", json!({"error": "not_found"})),
        }
    };
    let text = serde_json::to_string(&body).unwrap_or_else(|_| "{}".into());
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.flush().await;
}

fn budgets_json() -> Value {
    json!({
        "tick_p95_ms": TICK_P95_BUDGET_MS,
        "snapshot_p95_bytes": SNAPSHOT_P95_BUDGET_BYTES,
        "snapshot_hard_max_bytes": SNAPSHOT_HARD_MAX_BYTES,
        "aoi_entity_cap": AOI_ENTITY_CAP,
    })
}

async fn room_counts(ctx: &ServerContext) -> (usize, usize) {
    let room = ctx.room.lock().await;
    let players = room.players.len();
    let connected = room.players.values().filter(|p| p.connected).count();
    (players, connected)
}

async fn metrics_json(ctx: &ServerContext) -> Value {
    let summary = ctx.metrics.snapshot();
    let degraded = summary.tick_p95_ms > TICK_P95_BUDGET_MS
        || summary.snapshot_p95_bytes > SNAPSHOT_P95_BUDGET_BYTES
        || summary.snapshot_max_bytes > SNAPSHOT_HARD_MAX_BYTES
        || summary.max_visible_entities > AOI_ENTITY_CAP;
    json!({
        "status": "ok",
        "room_id": ctx.room_id,
        "tick": ctx.tick_counter.load(Ordering::Relaxed),
        "degraded": degraded,
        "metrics": summary,
        "budgets": budgets_json(),
    })
}

async fn health_json(ctx: &ServerContext) -> Value {
    let (players, connected) = room_counts(ctx).await;
    let summary = ctx.metrics.snapshot();
    let degraded = summary.tick_p95_ms > TICK_P95_BUDGET_MS
        || summary.snapshot_p95_bytes > SNAPSHOT_P95_BUDGET_BYTES
        || summary.snapshot_max_bytes > SNAPSHOT_HARD_MAX_BYTES
        || summary.max_visible_entities > AOI_ENTITY_CAP;
    json!({
        "status": "ok",
        "room_id": ctx.room_id,
        "map_id": ctx.map_id,
        "tick": ctx.tick_counter.load(Ordering::Relaxed),
        "tick_hz": ctx.tick_hz,
        "snapshot_hz": ctx.snapshot_hz,
        "players": players,
        "connected": connected,
        "clients": ctx.clients.lock().map(|c| c.len()).unwrap_or(0),
        "max_players": ctx.max_players,
        "ugc_enabled": ctx.ugc.is_some(),
        "log_enabled": ctx.log.is_some(),
        "degraded": degraded,
        "metrics": summary,
        "budgets": budgets_json(),
    })
}
