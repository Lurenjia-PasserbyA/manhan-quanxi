// SPDX-License-Identifier: Apache-2.0
//! Agent MCP server (stdio, newline-delimited JSON-RPC 2.0). Exposes headless
//! scene execution, offscreen screenshots, scene assertions, deterministic
//! replay hashing and audio description (M1), plus M4/M5 observation tools:
//! festival state, deterministic room simulation, UGC review flow and backup
//! restore drill. Tools return structured JSON text and never enter the
//! runtime critical path.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use mhqs_client::{HeadlessSession, SessionConfig, ViewMode};
use mhqs_data::{create_backup, restore_backup, restore_drill, verify_backup, UgcService};
use mhqs_game::{FestivalCatalog, MoveInput, RoomSim};
use mhqs_scene::MapDefinition;
use mhqs_testkit::{read_png_rgba, ImageStats};
use serde_json::{json, Value};

const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
];

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mhqs-mcp-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

const PROTOCOL_VERSION: &str = "2024-11-05";

struct Server {
    root: String,
    map_id: String,
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut root = ".".to_string();
    let mut map_id = "map.basic_kitchen".to_string();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => {
                if let Some(v) = args.get(i + 1) {
                    root = v.clone();
                    i += 1;
                }
            }
            "--map" => {
                if let Some(v) = args.get(i + 1) {
                    map_id = v.clone();
                    i += 1;
                }
            }
            "--help" | "-h" => {
                println!(
                    "mhqs-mcp [--root <dir>] [--map <asset-id>] [--stdio] [--headless]\n\
                     Speaks newline-delimited JSON-RPC 2.0 MCP on stdin/stdout."
                );
                return;
            }
            _ => {}
        }
        i += 1;
    }
    let server = Server { root, map_id };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let response = server.handle_line(line);
        if let Some(response) = response {
            let text = serde_json::to_string(&response).unwrap_or_else(|_| "{}".into());
            if writeln!(out, "{text}").is_err() {
                break;
            }
            let _ = out.flush();
        }
    }
}

impl Server {
    fn handle_line(&self, line: &str) -> Option<Value> {
        let request: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(err) => {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {"code": -32700, "message": format!("parse error: {err}")}
                }))
            }
        };
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        // Notifications (no id) never receive a response.
        let id = id?;
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "mhqs-mcp", "version": env!("CARGO_PKG_VERSION")}
            })),
            "ping" => Ok(json!({})),
            "resources/list" => Ok(json!({"resources": []})),
            "prompts/list" => Ok(json!({"prompts": []})),
            "tools/list" => Ok(json!({"tools": tool_definitions()})),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
                match self.call_tool(name, &arguments) {
                    Ok(value) => Ok(json!({
                        "content": [{"type": "text", "text": serde_json::to_string(&value).unwrap_or_else(|_| "{}".into())}],
                        "isError": false
                    })),
                    Err((code, message)) => Err((code, message)),
                }
            }
            other => Err((-32601, format!("method not found: {other}"))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        })
    }

    fn make_session(&self, arguments: &Value) -> Result<HeadlessSession, String> {
        let map_id = arguments
            .get("map")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| self.map_id.clone());
        let view = match arguments.get("view").and_then(Value::as_str) {
            Some(name) => {
                Some(ViewMode::parse(name).ok_or_else(|| format!("unknown view `{name}`"))?)
            }
            None => None,
        };
        let quality = arguments
            .get("quality")
            .and_then(Value::as_str)
            .map(str::to_string);
        let width = arguments
            .get("width")
            .and_then(Value::as_u64)
            .unwrap_or(960) as u32;
        let height = arguments
            .get("height")
            .and_then(Value::as_u64)
            .unwrap_or(540) as u32;
        let config = SessionConfig {
            root: std::path::PathBuf::from(&self.root),
            map_id,
            width,
            height,
            shadow_resolution: arguments
                .get("shadow_resolution")
                .and_then(Value::as_u64)
                .unwrap_or(512) as u32,
            view,
            quality,
            audio_device: false,
            backends: wgpu::Backends::all(),
            exit_after_s: None,
            db_path: None,
        };
        HeadlessSession::new(config).map_err(|e| e.to_string())
    }

    fn run_script_arg(
        &self,
        session: &mut HeadlessSession,
        arguments: &Value,
    ) -> Result<Vec<Value>, String> {
        match arguments.get("script").and_then(Value::as_str) {
            Some(script) => session.run_script(script).map_err(|e| e.to_string()),
            None => Ok(Vec::new()),
        }
    }

    fn call_tool(&self, name: &str, arguments: &Value) -> Result<Value, (i64, String)> {
        let internal = |e: String| (-32000, e);
        match name {
            "scene_run" => {
                let mut session = self.make_session(arguments).map_err(internal)?;
                let outputs = self
                    .run_script_arg(&mut session, arguments)
                    .map_err(internal)?;
                session
                    .render_frame()
                    .map_err(|e| internal(e.to_string()))?;
                let summary = session.summary();
                Ok(json!({
                    "ok": true,
                    "outputs": outputs,
                    "state": {
                        "map_id": summary["map_id"],
                        "tick": summary["tick"],
                        "player": summary["player"],
                        "view": summary["view"],
                        "quality": summary["quality"],
                        "hint": summary["hint"],
                        "message": summary["message"],
                        "animation_state": summary["animation_state"],
                        "recipe": summary["recipe"],
                        "served": summary["served"],
                        "log": summary["log"],
                        "fingerprint": summary["fingerprint"],
                        "adapter": summary["adapter"],
                    },
                    "frames": session.renderer.frame_count(),
                }))
            }
            "screenshot" => {
                let path = arguments
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| internal("screenshot requires `path`".into()))?;
                let mut session = self.make_session(arguments).map_err(internal)?;
                let outputs = self
                    .run_script_arg(&mut session, arguments)
                    .map_err(internal)?;
                session
                    .render_frame()
                    .map_err(|e| internal(e.to_string()))?;
                let rgba = session
                    .renderer
                    .capture_rgba8()
                    .map_err(|e| internal(e.to_string()))?;
                let (w, h) = session.renderer.size();
                let stats = ImageStats::from_rgba8(&rgba, w, h)
                    .ok_or_else(|| internal("failed to compute screenshot stats".into()))?;
                session
                    .renderer
                    .save_png(path)
                    .map_err(|e| internal(e.to_string()))?;
                Ok(json!({
                    "ok": true,
                    "path": path,
                    "width": w,
                    "height": h,
                    "stats": stats,
                    "outputs": outputs,
                    "state": {
                        "tick": session.sim.tick,
                        "view": session.view.as_str(),
                        "quality": session.quality_name,
                        "fingerprint": session.sim.state_fingerprint(),
                    }
                }))
            }
            "assert_entity" => {
                let target = arguments
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| internal("assert_entity requires `target`".into()))?;
                let mut session = self.make_session(arguments).map_err(internal)?;
                let outputs = self
                    .run_script_arg(&mut session, arguments)
                    .map_err(internal)?;
                let summary = session.summary();
                let actual = resolve_path(&summary, target).cloned();
                let mut passed = actual.is_some();
                let mut expectations = Vec::new();
                if let Some(expected) = arguments.get("equals") {
                    let eq = actual.as_ref().map(|a| a == expected).unwrap_or(false);
                    expectations.push(json!({"equals": expected, "matched": eq}));
                    passed &= eq;
                }
                if let Some(flag) = arguments.get("non_empty").and_then(Value::as_bool) {
                    let non_empty = match &actual {
                        Some(Value::Array(items)) => {
                            if flag {
                                !items.is_empty()
                            } else {
                                items.is_empty()
                            }
                        }
                        Some(Value::String(text)) => {
                            if flag {
                                !text.is_empty()
                            } else {
                                text.is_empty()
                            }
                        }
                        Some(Value::Null) | None => !flag,
                        Some(_) => flag,
                    };
                    expectations.push(json!({"non_empty": flag, "matched": non_empty}));
                    passed &= non_empty;
                }
                if let Some(expected) = arguments.get("contains").and_then(Value::as_str) {
                    let contains = match &actual {
                        Some(Value::Array(items)) => items.iter().any(|item| item == expected),
                        Some(Value::String(text)) => text.contains(expected),
                        _ => false,
                    };
                    expectations.push(json!({"contains": expected, "matched": contains}));
                    passed &= contains;
                }
                Ok(json!({
                    "ok": true,
                    "passed": passed,
                    "target": target,
                    "actual": actual,
                    "expectations": expectations,
                    "outputs": outputs,
                    "fingerprint": summary["fingerprint"],
                }))
            }
            "assert_screen_nonblank" => {
                let min_variance = arguments
                    .get("min_variance")
                    .and_then(Value::as_f64)
                    .unwrap_or(60.0) as f32;
                let mut session = self.make_session(arguments).map_err(internal)?;
                let outputs = self
                    .run_script_arg(&mut session, arguments)
                    .map_err(internal)?;
                session
                    .render_frame()
                    .map_err(|e| internal(e.to_string()))?;
                let rgba = session
                    .renderer
                    .capture_rgba8()
                    .map_err(|e| internal(e.to_string()))?;
                let (w, h) = session.renderer.size();
                let stats = ImageStats::from_rgba8(&rgba, w, h)
                    .ok_or_else(|| internal("failed to compute frame stats".into()))?;
                let mut saved_path = None;
                if let Some(path) = arguments.get("path").and_then(Value::as_str) {
                    session
                        .renderer
                        .save_png(path)
                        .map_err(|e| internal(e.to_string()))?;
                    let (_, bw, bh) = read_png_rgba(path).map_err(internal)?;
                    if bw != w || bh != h {
                        return Err(internal(format!(
                            "saved PNG size {bw}x{bh} mismatches frame {w}x{h}"
                        )));
                    }
                    saved_path = Some(path.to_string());
                }
                let passed = stats.is_non_blank(min_variance);
                Ok(json!({
                    "ok": true,
                    "passed": passed,
                    "stats": stats,
                    "min_variance": min_variance,
                    "path": saved_path,
                    "outputs": outputs,
                }))
            }
            "replay_hash" => {
                let script = arguments
                    .get("script")
                    .and_then(Value::as_str)
                    .ok_or_else(|| internal("replay_hash requires `script`".into()))?;
                let mut first = self.make_session(arguments).map_err(internal)?;
                let outputs_a = first
                    .run_script(script)
                    .map_err(|e| internal(e.to_string()))?;
                let summary_a = first.summary();
                let mut second = self.make_session(arguments).map_err(internal)?;
                let outputs_b = second
                    .run_script(script)
                    .map_err(|e| internal(e.to_string()))?;
                let summary_b = second.summary();
                let fingerprint_a = summary_a["fingerprint"].clone();
                let fingerprint_b = summary_b["fingerprint"].clone();
                let deterministic = fingerprint_a == fingerprint_b
                    && outputs_a == outputs_b
                    && summary_a == summary_b;
                Ok(json!({
                    "ok": true,
                    "passed": deterministic,
                    "deterministic": deterministic,
                    "fingerprint": fingerprint_a,
                    "fingerprint_replay": fingerprint_b,
                    "tick": summary_a["tick"],
                    "outputs": outputs_a,
                }))
            }
            "audio_describe" => {
                let mut session = self.make_session(arguments).map_err(internal)?;
                let outputs = self
                    .run_script_arg(&mut session, arguments)
                    .map_err(internal)?;
                Ok(json!({
                    "ok": true,
                    "audio": session.audio.describe(),
                    "outputs": outputs,
                }))
            }
            "festival_describe" => {
                let now = arguments
                    .get("now_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or_else(now_ms);
                let catalog = FestivalCatalog::official();
                let active = catalog.active_at(now).map(|festival| {
                    json!({
                        "festival_id": festival.festival_id,
                        "name": festival.name,
                        "theme_color": festival.theme_color,
                        "decorations": festival.decorations,
                        "map_overlay": festival.map_overlay,
                    })
                });
                let upcoming: Vec<Value> = catalog
                    .upcoming_at(now, 3)
                    .into_iter()
                    .map(|festival| {
                        json!({
                            "festival_id": festival.festival_id,
                            "name": festival.name,
                            "starts_at_ms": festival.starts_at_ms,
                        })
                    })
                    .collect();
                Ok(json!({
                    "ok": true,
                    "now_ms": now,
                    "active": active,
                    "upcoming": upcoming,
                    "total_festivals": catalog.festivals.len(),
                    "note": "appearance-only festivals driven by server clock; no numeric bonus",
                }))
            }
            "room_simulate" => {
                let players = arguments
                    .get("players")
                    .and_then(Value::as_u64)
                    .unwrap_or(100)
                    .clamp(2, 100) as usize;
                let ticks = arguments
                    .get("ticks")
                    .and_then(Value::as_u64)
                    .unwrap_or(60)
                    .clamp(1, 300);
                let map_arg = arguments
                    .get("map")
                    .and_then(Value::as_str)
                    .unwrap_or("banquet_hall");
                let map_name = map_arg.strip_prefix("map.").unwrap_or(map_arg);
                let map_path = PathBuf::from(&self.root).join(format!("maps/{map_name}.json"));
                let map = MapDefinition::load(&map_path)
                    .map_err(|e| internal(format!("load map {}: {e}", map_path.display())))?;
                let mut room = RoomSim::new(1, map, players);
                for index in 0..players {
                    room.add_player(&format!("食客{}", index + 1), None, None, None)
                        .map_err(|e| internal(e.to_string()))?;
                }
                let player_ids: Vec<u64> = room.players.keys().copied().collect();
                for tick in 0..ticks {
                    for (index, player_id) in player_ids.iter().enumerate() {
                        let phase = index as f32 * 0.37;
                        let input = MoveInput {
                            seq: tick + 1,
                            move_x: (phase + tick as f32 * 0.05).sin() * 0.5,
                            move_y: (phase + tick as f32 * 0.05).cos() * 0.5,
                            yaw: 0.0,
                            client_tick: tick,
                        };
                        let _ = room.apply_input(*player_id, input);
                    }
                    let _ = room.tick();
                }
                let aoi_max_visible = player_ids
                    .iter()
                    .map(|id| room.visible_player_ids(*id, 4.0, 150).len())
                    .max()
                    .unwrap_or(0);
                let regions = room.available_regions();
                let ambient_total = room.map.ambient_spawns.len();
                Ok(json!({
                    "ok": true,
                    "map_id": room.map.map_id,
                    "players": players,
                    "ticks": ticks,
                    "tick": room.tick,
                    "regions": regions,
                    "ambient_spawns": ambient_total,
                    "aoi_radius": 4.0,
                    "aoi_max_entities": 150,
                    "aoi_max_visible": aoi_max_visible,
                    "fingerprint": room.state_fingerprint(),
                    "note": "deterministic authoritative simulation; observation only",
                }))
            }
            "ugc_review_flow" => {
                let dir = temp_dir("ugc");
                let data = dir.join("data");
                let db = data.join("ugc.sqlite3");
                let service = UgcService::open(&data, &db).map_err(|e| internal(e.to_string()))?;
                let mut risky = PNG.to_vec();
                risky.extend_from_slice(b"<script>evil()</script>");
                let risky_outcome = service
                    .submit_and_scan(1, "risky.png", "image/png", &risky, "self-authored", 1_000)
                    .map_err(|e| internal(e.to_string()))?;
                let clean_outcome = service
                    .submit_and_scan(1, "dish.png", "image/png", PNG, "self-authored", 1_100)
                    .map_err(|e| internal(e.to_string()))?;
                let asset_id = clean_outcome.asset.asset_id.clone();
                let manifest_before = service
                    .manifest()
                    .map_err(|e| internal(e.to_string()))?
                    .len();
                let fetch_before = match service.fetch_approved(&asset_id) {
                    Ok(_) => "ok".to_string(),
                    Err(err) => err.to_string(),
                };
                service
                    .review(&asset_id, true, "moderator", "looks good", 2_000)
                    .map_err(|e| internal(e.to_string()))?;
                let manifest_after = service
                    .manifest()
                    .map_err(|e| internal(e.to_string()))?
                    .len();
                let (_, fetched) = service
                    .fetch_approved(&asset_id)
                    .map_err(|e| internal(e.to_string()))?;
                let sha256_matches = fetched == PNG;
                service
                    .unlock_collection(
                        1,
                        &mhqs_game::CollectionEntry {
                            collection_type: "map".into(),
                            target_id: "banquet_hall".into(),
                            label: "长街宴宴会厅分区图".into(),
                            source_ref: "join:banquet_hall".into(),
                            unlocked_at_ms: 2_100,
                        },
                    )
                    .map_err(|e| internal(e.to_string()))?;
                let collection = service
                    .list_collection(1)
                    .map_err(|e| internal(e.to_string()))?
                    .len();
                let report = service
                    .report(1, "asset", &asset_id, "offensive", "demo report", 2_200)
                    .map_err(|e| internal(e.to_string()))?;
                service
                    .takedown(&asset_id, "moderator", 2_300)
                    .map_err(|e| internal(e.to_string()))?;
                let manifest_after_takedown = service
                    .manifest()
                    .map_err(|e| internal(e.to_string()))?
                    .len();
                let fetch_after_takedown = match service.fetch_approved(&asset_id) {
                    Ok(_) => "ok".to_string(),
                    Err(err) => err.to_string(),
                };
                let passed = risky_outcome.asset.status.as_str() == "rejected"
                    && clean_outcome.asset.status.as_str() == "pending_review"
                    && manifest_before == 0
                    && (fetch_before.contains("not approved")
                        || fetch_before.contains("not_approved"))
                    && manifest_after == 1
                    && sha256_matches
                    && collection == 1
                    && manifest_after_takedown == 0
                    && (fetch_after_takedown.contains("taken down")
                        || fetch_after_takedown.contains("taken_down"));
                let _ = std::fs::remove_dir_all(&dir);
                Ok(json!({
                    "ok": true,
                    "passed": passed,
                    "risky_status": risky_outcome.asset.status.as_str(),
                    "risky_note": risky_outcome.asset.review_note,
                    "clean_status": clean_outcome.asset.status.as_str(),
                    "manifest_before_review": manifest_before,
                    "fetch_before_review": fetch_before,
                    "manifest_after_approval": manifest_after,
                    "approved_fetch_sha256_matches": sha256_matches,
                    "collection_entries": collection,
                    "report_id": report.report_id,
                    "manifest_after_takedown": manifest_after_takedown,
                    "fetch_after_takedown": fetch_after_takedown,
                }))
            }
            "ops_backup_drill" => {
                let dir = temp_dir("backup");
                let data = dir.join("data");
                let db = data.join("ugc.sqlite3");
                {
                    let service =
                        UgcService::open(&data, &db).map_err(|e| internal(e.to_string()))?;
                    let outcome = service
                        .submit_and_scan(2, "dish.png", "image/png", PNG, "self-authored", 100)
                        .map_err(|e| internal(e.to_string()))?;
                    service
                        .review(&outcome.asset.asset_id, true, "mod", "ok", 200)
                        .map_err(|e| internal(e.to_string()))?;
                    service
                        .unlock_collection(
                            2,
                            &mhqs_game::CollectionEntry {
                                collection_type: "recipe".into(),
                                target_id: "recipe:cabbage".into(),
                                label: "清炒白菜".into(),
                                source_ref: "interact:plated".into(),
                                unlocked_at_ms: 300,
                            },
                        )
                        .map_err(|e| internal(e.to_string()))?;
                }
                let backup_dir = dir.join("backups");
                let record = create_backup(&db, &backup_dir, "full", 10_000)
                    .map_err(|e| internal(e.to_string()))?;
                let backup_file = dir.join(&record.storage_key);
                let verification =
                    verify_backup(&backup_file).map_err(|e| internal(e.to_string()))?;
                let drill = restore_drill(
                    &backup_file,
                    &dir.join("drill"),
                    Some(&record.backup_id),
                    11_000,
                )
                .map_err(|e| internal(e.to_string()))?;
                {
                    let service =
                        UgcService::open(&data, &db).map_err(|e| internal(e.to_string()))?;
                    service
                        .unlock_collection(
                            3,
                            &mhqs_game::CollectionEntry {
                                collection_type: "skin".into(),
                                target_id: "chef_jade".into(),
                                label: "青玉厨衣".into(),
                                source_ref: "banquet:open".into(),
                                unlocked_at_ms: 400,
                            },
                        )
                        .map_err(|e| internal(e.to_string()))?;
                }
                let restored = restore_backup(&backup_file, &db, 12_000)
                    .map_err(|e| internal(e.to_string()))?;
                let reopened = UgcService::open(&data, &db).map_err(|e| internal(e.to_string()))?;
                let restored_collection = reopened
                    .list_collection(2)
                    .map_err(|e| internal(e.to_string()))?
                    .len();
                let passed = verification.ok
                    && drill.ok
                    && restored.ok
                    && restored_collection == 1
                    && restored.assets == 1
                    && restored.collection_records == 1;
                let _ = std::fs::remove_dir_all(&dir);
                Ok(json!({
                    "ok": true,
                    "passed": passed,
                    "backup_id": record.backup_id,
                    "scope": record.scope,
                    "size_bytes": record.size_bytes,
                    "sha256": record.sha256,
                    "integrity": verification.integrity,
                    "schema_version": verification.schema_version,
                    "assets": verification.assets,
                    "collection_records": verification.collection_records,
                    "drill_ok": drill.ok,
                    "restore_ok": restored.ok,
                    "restored_collection_records": restored_collection,
                }))
            }
            other => Err((-32602, format!("unknown tool `{other}`"))),
        }
    }
}

/// Resolve a dotted path in the state summary (numeric segments index arrays).
fn resolve_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = root;
    for segment in path.split('.') {
        if let Ok(index) = segment.parse::<usize>() {
            current = current.get(index)?;
        } else {
            current = current.get(segment)?;
        }
    }
    Some(current)
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "scene_run",
            "description": "无头运行厨房场景并执行确定性命令脚本（move_to/interact/select/wait/set_view/set_quality 等），返回结构化状态。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": {"type": "string", "description": "以分号或换行分隔的命令脚本"},
                    "map": {"type": "string"},
                    "view": {"type": "string", "enum": ["first_person", "third_person", "top_down"]},
                    "quality": {"type": "string", "enum": ["low", "medium", "high"]},
                    "width": {"type": "integer"},
                    "height": {"type": "integer"}
                }
            }
        }),
        json!({
            "name": "screenshot",
            "description": "离屏渲染一帧并保存 PNG 截图，同时返回亮度统计。",
            "inputSchema": {
                "type": "object",
                "required": ["path"],
                "properties": {
                    "path": {"type": "string", "description": "输出 PNG 路径"},
                    "script": {"type": "string"},
                    "map": {"type": "string"},
                    "view": {"type": "string"},
                    "quality": {"type": "string"},
                    "width": {"type": "integer"},
                    "height": {"type": "integer"}
                }
            }
        }),
        json!({
            "name": "assert_entity",
            "description": "运行脚本后对状态摘要的字段做断言，例如 target=player.seated equals=\"table_1/north\"。",
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "script": {"type": "string"},
                    "target": {"type": "string", "description": "点分路径，如 player.carried、recipe.name、served.0.name、animation_state"},
                    "equals": {"description": "期望的 JSON 值"},
                    "non_empty": {"type": "boolean"},
                    "contains": {"type": "string"}
                }
            }
        }),
        json!({
            "name": "assert_screen_nonblank",
            "description": "渲染一帧并断言画面非空白（亮度方差、动态范围与变化像素比例）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": {"type": "string"},
                    "path": {"type": "string"},
                    "map": {"type": "string"},
                    "view": {"type": "string"},
                    "quality": {"type": "string"},
                    "min_variance": {"type": "number", "default": 60.0}
                }
            }
        }),
        json!({
            "name": "replay_hash",
            "description": "在两次全新无头会话中回放同一脚本，比较状态指纹与输出，验证确定性。",
            "inputSchema": {
                "type": "object",
                "required": ["script"],
                "properties": {
                    "script": {"type": "string"},
                    "map": {"type": "string"},
                    "view": {"type": "string"},
                    "quality": {"type": "string"}
                }
            }
        }),
        json!({
            "name": "audio_describe",
            "description": "返回音频引擎模式、已加载音效与播放日志（可配合脚本触发音效）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": {"type": "string"}
                }
            }
        }),
        json!({
            "name": "festival_describe",
            "description": "按服务器时钟返回当前节日外观与即将到来的节日（仅外观，无数值加成）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "now_ms": {"type": "integer", "description": "可选 epoch 毫秒；默认当前时间"}
                }
            }
        }),
        json!({
            "name": "room_simulate",
            "description": "运行确定性的房间模拟（最多 100 人），返回 AOI 可见上限、区域、路人数量与状态指纹。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "players": {"type": "integer", "minimum": 2, "maximum": 100, "default": 100},
                    "ticks": {"type": "integer", "minimum": 1, "maximum": 300, "default": 60},
                    "map": {"type": "string", "default": "banquet_hall"}
                }
            }
        }),
        json!({
            "name": "ugc_review_flow",
            "description": "在临时目录端到端验证 UGC 审核门：风险拒绝、未审核不下发、approve 后可取、收集解锁、举报与下架。",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "ops_backup_drill",
            "description": "在临时目录演练备份→校验→恢复演练→改动→还原，返回哈希与恢复后的记录数。",
            "inputSchema": {"type": "object", "properties": {}}
        }),
    ]
}
