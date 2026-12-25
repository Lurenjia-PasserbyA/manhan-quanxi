// SPDX-License-Identifier: Apache-2.0
//! MCP stdio integration test: launches the real `mhqs-mcp` binary and drives
//! it with newline-delimited JSON-RPC 2.0 messages.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

struct McpClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpClient {
    fn spawn() -> Self {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new(env!("CARGO_BIN_EXE_mhqs-mcp"));
        command
            .arg("--root")
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if std::path::Path::new("/usr/share/vulkan/icd.d/lvp_icd.json").exists()
            && std::env::var_os("VK_ICD_FILENAMES").is_none()
        {
            command.env("VK_ICD_FILENAMES", "/usr/share/vulkan/icd.d/lvp_icd.json");
        }
        let mut child = command.spawn().expect("spawn mhqs-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn send_raw(&mut self, raw: &str) {
        writeln!(self.stdin, "{raw}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn read_response(&mut self) -> Value {
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).unwrap();
        assert!(n > 0, "mcp server closed stdout unexpectedly");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad json `{line}`: {e}"))
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send_raw(&msg.to_string());
        let response = self.read_response();
        assert_eq!(response["id"], json!(id));
        response
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        assert!(
            response.get("error").is_none(),
            "tools/call `{name}` errored: {response}"
        );
        let result = &response["result"];
        assert_eq!(result["isError"], json!(false), "tool error: {result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap_or_else(|e| panic!("bad tool text `{text}`: {e}"))
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn adapter_missing(payload: &Value) -> bool {
    let text = payload.to_string();
    text.contains("no suitable graphics adapter") || text.contains("failed to create wgpu device")
}

#[test]
fn mcp_handshake_lists_tools_and_runs_scene_tools() {
    let mut client = McpClient::spawn();

    // Handshake.
    let init = client.request(
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "it", "version": "1"}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "mhqs-mcp");
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    // The initialized notification must not produce a response line.
    client.send_raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);

    // Tool discovery.
    let list = client.request("tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "scene_run",
        "screenshot",
        "assert_entity",
        "assert_screen_nonblank",
        "replay_hash",
        "audio_describe",
        "festival_describe",
        "room_simulate",
        "ugc_review_flow",
        "ops_backup_drill",
    ] {
        assert!(
            names.contains(&expected),
            "missing tool `{expected}`: {names:?}"
        );
    }

    // JSON-RPC error handling.
    client.send_raw("{not json");
    let parse_error = client.read_response();
    assert_eq!(parse_error["error"]["code"], json!(-32700));
    let unknown = client.request("no/such/method", json!({}));
    assert_eq!(unknown["error"]["code"], json!(-32601));

    // M4/M5 observation tools (no GPU required).
    let festival = client.call_tool("festival_describe", json!({"now_ms": 1_798_099_200_000u64}));
    assert_eq!(festival["active"]["festival_id"], json!("winter_solstice"));
    assert_eq!(festival["total_festivals"], json!(6));
    assert_eq!(festival["upcoming"].as_array().unwrap().len(), 3);

    let simulated = client.call_tool(
        "room_simulate",
        json!({"players": 100, "ticks": 30, "map": "banquet_hall"}),
    );
    assert_eq!(simulated["ok"], json!(true), "room_simulate: {simulated}");
    assert_eq!(simulated["regions"].as_array().unwrap().len(), 8);
    assert!(simulated["aoi_max_visible"].as_u64().unwrap() <= 150);
    assert!(!simulated["fingerprint"].as_str().unwrap().is_empty());
    let simulated_again = client.call_tool(
        "room_simulate",
        json!({"players": 100, "ticks": 30, "map": "banquet_hall"}),
    );
    assert_eq!(
        simulated["fingerprint"], simulated_again["fingerprint"],
        "room simulation must be deterministic"
    );

    let ugc = client.call_tool("ugc_review_flow", json!({}));
    assert_eq!(ugc["passed"], json!(true), "ugc_review_flow: {ugc}");
    assert_eq!(ugc["risky_status"], json!("rejected"));
    assert_eq!(ugc["clean_status"], json!("pending_review"));
    assert_eq!(ugc["manifest_before_review"], json!(0));
    assert_eq!(ugc["manifest_after_approval"], json!(1));
    assert_eq!(ugc["manifest_after_takedown"], json!(0));

    let drill = client.call_tool("ops_backup_drill", json!({}));
    assert_eq!(drill["passed"], json!(true), "ops_backup_drill: {drill}");
    assert_eq!(drill["integrity"], json!("ok"));
    assert_eq!(drill["restore_ok"], json!(true));
    assert_eq!(drill["restored_collection_records"], json!(1));

    // replay_hash tool (skips if no GPU adapter on this host).
    let replay = client.call_tool(
        "replay_hash",
        json!({"script": "select cabbage; move_to -4.9 -4.4; interact; wait 0.2"}),
    );
    if adapter_missing(&replay) {
        eprintln!("skipping GPU-dependent MCP tools: {replay}");
        return;
    }
    assert_eq!(replay["passed"], json!(true), "replay: {replay}");
    assert_eq!(replay["deterministic"], json!(true));
    assert_eq!(replay["fingerprint"], replay["fingerprint_replay"]);

    // scene_run returns structured state.
    let run = client.call_tool(
        "scene_run",
        json!({"script": "select cabbage; move_to -4.9 -4.4; interact; wait 0.2", "view": "top_down"}),
    );
    assert_eq!(run["ok"], json!(true));
    assert_eq!(run["state"]["view"], json!("top_down"));
    assert_eq!(run["state"]["player"]["carried"], json!(["白菜"]));
    assert_eq!(run["state"]["animation_state"], json!("idle"));

    // assert_entity (passing and failing expectations).
    let pass = client.call_tool(
        "assert_entity",
        json!({
            "script": "select cabbage; move_to -4.9 -4.4; interact",
            "target": "player.carried",
            "equals": ["白菜"]
        }),
    );
    assert_eq!(pass["passed"], json!(true), "assert_entity: {pass}");
    assert_eq!(pass["actual"], json!(["白菜"]));
    let fail = client.call_tool(
        "assert_entity",
        json!({
            "script": "select cabbage; move_to -4.9 -4.4; interact",
            "target": "player.carried",
            "equals": ["鸡"]
        }),
    );
    assert_eq!(fail["passed"], json!(false));
    let nested = client.call_tool(
        "assert_entity",
        json!({"target": "audio.mode", "equals": "silent"}),
    );
    assert_eq!(nested["passed"], json!(true), "nested: {nested}");

    // assert_screen_nonblank + screenshot artifact.
    let shot_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.screenshots/mcp_assert.png");
    let nonblank = client.call_tool(
        "assert_screen_nonblank",
        json!({"path": shot_path.display().to_string(), "min_variance": 80.0}),
    );
    assert_eq!(nonblank["passed"], json!(true), "nonblank: {nonblank}");
    assert!(shot_path.exists());
    let stats = &nonblank["stats"];
    assert!(stats["variance"].as_f64().unwrap() > 80.0);
    assert!(stats["max_luma"].as_u64().unwrap() > stats["min_luma"].as_u64().unwrap());

    // audio_describe reports the silent engine with five baked sounds.
    let audio = client.call_tool(
        "audio_describe",
        json!({"script": "select cabbage; move_to -4.9 -4.4; interact; move_to -3.6 -1.5; interact; wait 2.0"}),
    );
    assert_eq!(audio["audio"]["mode"], json!("silent"));
    assert_eq!(audio["audio"]["sounds"].as_array().unwrap().len(), 5);
    assert!(audio["audio"]["played"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "chop"));

    // Full screenshot tool.
    let path2 = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.screenshots/mcp_screenshot.png");
    let shot = client.call_tool(
        "screenshot",
        json!({
            "path": path2.display().to_string(),
            "script": "move_to 0.0 5.4",
            "view": "third_person",
            "quality": "low",
            "width": 640,
            "height": 360
        }),
    );
    assert_eq!(shot["ok"], json!(true), "screenshot: {shot}");
    assert_eq!(shot["width"], json!(640));
    assert!(path2.exists());
}
