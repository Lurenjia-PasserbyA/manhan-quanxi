// SPDX-License-Identifier: Apache-2.0
//! Agent MCP server (stdio, newline-delimited JSON-RPC 2.0). Exposes headless
//! scene execution, offscreen screenshots, scene assertions, deterministic
//! replay hashing and audio description. Tools return structured JSON text.

use std::io::{BufRead, Write};

use mhqs_client::{HeadlessSession, SessionConfig, ViewMode};
use mhqs_testkit::{read_png_rgba, ImageStats};
use serde_json::{json, Value};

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
    ]
}
