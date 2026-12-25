// SPDX-License-Identifier: Apache-2.0
//! Authoritative room server entry point (M4).
//!
//! `mhqs-server --addr 127.0.0.1:7777 --root .` runs the tokio 30 Hz tick /
//! 20 Hz snapshot server (15 Hz AOI deltas above the large-room threshold).
//! `--check` validates map/simulation and prints a JSON probe.

use std::path::PathBuf;
use std::sync::Arc;

use mhqs_data::{create_backup, restore_backup, restore_drill, verify_backup, UgcService};
use mhqs_game::KitchenSim;
use mhqs_protocol::{negotiate, ClientHello, PROTOCOL_VERSION};
use mhqs_scene::MapDefinition;
use mhqs_server::{observability::DEFAULT_LOG_MAX_BYTES, spawn_server, ServerConfig};
use serde_json::json;

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn print_help() {
    println!(
        "mhqs-server [options]\n\n\
         options:\n  \
         --root <dir>              repository root (default .)\n  \
         --map <path>              map file (default <root>/maps/basic_kitchen.json)\n  \
         --addr <ip:port>          listen address (default 127.0.0.1:7777, :0 = ephemeral)\n  \
         --room <id>               room id (default 1)\n  \
         --max-players <n>         room capacity (default 8, max 100)\n  \
         --tick-hz <n>             simulation tick rate (default 30)\n  \
         --snapshot-hz <n>         snapshot broadcast rate (default 20)\n  \
         --reconnect-seconds <s>   reconnect window (default 120)\n  \
         --ugc-dir <dir>           enable UGC upload/review storage under <dir>/ugc\n  \
         --admin-addr <ip:port>    HTTP /healthz and /metrics listener (e.g. 127.0.0.1:7778)\n  \
         --log-dir <dir>           write structured JSON logs to <dir>/server.log\n  \
         --log-max-bytes <n>       rotate server.log after n bytes (default 1048576)\n  \
         --backup-now <dir>        create a verified SQLite backup of --ugc-dir DB and exit\n  \
         --backup-verify <file>    verify a backup file (hash/integrity/counts) and exit\n  \
         --restore-drill <file>    restore a backup into a scratch copy and verify, then exit\n  \
         --restore <file> --yes    replace the --ugc-dir DB from a backup (confirmation required)\n  \
         --check                   validate map/simulation and print a JSON report\n  \
         --help                    show this help"
    );
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn print_json_exit(value: &serde_json::Value, ok: bool) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into())
    );
    if !ok {
        std::process::exit(1);
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    let root = arg_value(&args, "--root").unwrap_or_else(|| ".".into());
    let ugc_db = arg_value(&args, "--ugc-dir").map(|dir| PathBuf::from(dir).join("ugc.sqlite3"));

    if let Some(backup_dir) = arg_value(&args, "--backup-now") {
        let Some(db) = &ugc_db else {
            eprintln!("mhqs-server: --backup-now requires --ugc-dir");
            std::process::exit(1);
        };
        match create_backup(db, &PathBuf::from(backup_dir), "full", now_ms()) {
            Ok(record) => print_json_exit(&json!(record), true),
            Err(err) => {
                eprintln!("mhqs-server: backup failed: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(file) = arg_value(&args, "--backup-verify") {
        match verify_backup(&PathBuf::from(file)) {
            Ok(verification) => {
                let ok = verification.ok;
                print_json_exit(&json!(verification), ok);
            }
            Err(err) => {
                eprintln!("mhqs-server: verify failed: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(file) = arg_value(&args, "--restore-drill") {
        let work_dir =
            std::env::temp_dir().join(format!("mhqs-restore-drill-{}", std::process::id()));
        match restore_drill(&PathBuf::from(file), &work_dir, None, now_ms()) {
            Ok(report) => {
                let ok = report.ok;
                print_json_exit(&json!(report), ok);
            }
            Err(err) => {
                eprintln!("mhqs-server: restore drill failed: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(file) = arg_value(&args, "--restore") {
        let Some(db) = &ugc_db else {
            eprintln!("mhqs-server: --restore requires --ugc-dir");
            std::process::exit(1);
        };
        if !args.iter().any(|a| a == "--yes") {
            eprintln!("mhqs-server: --restore replaces the database; pass --yes to confirm");
            std::process::exit(1);
        }
        match restore_backup(&PathBuf::from(file), db, now_ms()) {
            Ok(verification) => {
                let ok = verification.ok;
                print_json_exit(&json!(verification), ok);
            }
            Err(err) => {
                eprintln!("mhqs-server: restore failed: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    let map_path = arg_value(&args, "--map")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(&root).join("maps/basic_kitchen.json"));
    let map = match MapDefinition::load(&map_path) {
        Ok(map) => map,
        Err(err) => {
            eprintln!(
                "mhqs-server: failed to load map {}: {err}",
                map_path.display()
            );
            std::process::exit(1);
        }
    };

    if args.iter().any(|a| a == "--check") {
        let sim = KitchenSim::new(map);
        let hello = negotiate(&ClientHello {
            protocol: PROTOCOL_VERSION,
            client_name: "mhqs-server-probe".into(),
        })
        .expect("server negotiates its own protocol version");
        let report = json!({
            "server": "mhqs-server",
            "protocol": PROTOCOL_VERSION,
            "tick_rate": hello.tick_rate,
            "map_id": sim.map.map_id,
            "map_name": sim.map.name,
            "workstations": sim.map.workstations.len(),
            "banquet_tables": sim.map.banquet_tables.len(),
            "fingerprint": sim.state_fingerprint(),
            "status": "ok",
            "mode": "m4-scale",
            "themes": sim.map.available_themes(),
            "regions": sim.map.region_ids(),
            "ambient_npcs": sim.map.ambient_spawns.len(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
        );
        return;
    }

    let tick_hz = arg_value(&args, "--tick-hz")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(30);
    let snapshot_hz = arg_value(&args, "--snapshot-hz")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(20);
    let reconnect_seconds = arg_value(&args, "--reconnect-seconds")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(120);
    let mut config = ServerConfig::new(map);
    config.addr = arg_value(&args, "--addr").unwrap_or_else(|| "127.0.0.1:7777".into());
    config.room_id = arg_value(&args, "--room")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1);
    config.max_players = arg_value(&args, "--max-players")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(8);
    config.tick_hz = tick_hz;
    config.snapshot_hz = snapshot_hz;
    config.reconnect_ticks = reconnect_seconds.saturating_mul(tick_hz as u64);
    if let Some(dir) = arg_value(&args, "--ugc-dir") {
        let dir = std::path::PathBuf::from(dir);
        let db = dir.join("ugc.sqlite3");
        match UgcService::open(&dir, &db) {
            Ok(service) => config.ugc = Some(Arc::new(service)),
            Err(err) => {
                eprintln!(
                    "mhqs-server: failed to open ugc dir {}: {err}",
                    dir.display()
                );
                std::process::exit(1);
            }
        }
    }
    config.admin_addr = arg_value(&args, "--admin-addr");
    config.log_dir = arg_value(&args, "--log-dir").map(PathBuf::from);
    config.log_max_bytes = arg_value(&args, "--log-max-bytes")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(DEFAULT_LOG_MAX_BYTES);

    match spawn_server(config.clone()).await {
        Ok(server) => {
            println!(
                "mhqs-server listening on {} (room {}, map {}, {}Hz tick, {}Hz snapshot, max {} players, admin {})",
                server.addr,
                config.room_id,
                config.map.map_id,
                config.tick_hz,
                config.snapshot_hz,
                config.max_players,
                server
                    .admin_addr
                    .map(|addr| addr.to_string())
                    .unwrap_or_else(|| "disabled".into())
            );
            let _ = tokio::signal::ctrl_c().await;
            server.shutdown().await;
        }
        Err(err) => {
            eprintln!("mhqs-server: failed to start: {err}");
            std::process::exit(1);
        }
    }
}
