// SPDX-License-Identifier: Apache-2.0
//! Server entry point. M1 ships a headless authoritative-baseline probe:
//! loads the map, validates the kitchen simulation and reports protocol
//! metadata. The tokio tick loop / networking server lands in M3.

use mhqs_game::KitchenSim;
use mhqs_protocol::{negotiate, ClientHello, PROTOCOL_VERSION};
use mhqs_scene::MapDefinition;
use serde_json::json;

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "mhqs-server [--root <dir>] [--map <path>] [--check]\n\
             M1: validates map + simulation and prints a JSON health report.\n\
             M3 will add the authoritative networking loop."
        );
        return;
    }
    let root = arg_value(&args, "--root").unwrap_or_else(|| ".".into());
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
        "mode": "m1-baseline",
        "note": "authoritative networking arrives in M3",
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".into())
    );
}
