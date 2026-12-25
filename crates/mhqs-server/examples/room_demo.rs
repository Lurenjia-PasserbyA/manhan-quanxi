// SPDX-License-Identifier: Apache-2.0
//! M3 demo: start the authoritative server and drive 8 real TCP clients through
//! join, movement sync, view/skin/theme broadcast, interaction adjudication,
//! banquet/atmosphere broadcast and reconnect. Prints a JSON summary.

use std::time::Duration;

use mhqs_net::NetClient;
use mhqs_protocol::*;
use mhqs_scene::MapDefinition;
use mhqs_server::{spawn_server, ServerConfig};
use serde_json::json;

const TIMEOUT: Duration = Duration::from_secs(3);

async fn connect_and_join(addr: &str, name: &str) -> Result<(NetClient, JoinResponse), String> {
    let mut client = NetClient::connect(addr)
        .await
        .map_err(|err| format!("connect failed: {err}"))?;
    client
        .hello("mhqs-room-demo")
        .await
        .map_err(|err| format!("hello failed: {err}"))?;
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
            .map_err(|err| err.to_string())?,
        )
        .await
        .map_err(|err| format!("join send failed: {err}"))?;
    let reply = client
        .recv_until(TIMEOUT, |env| {
            env.kind == msg_kind::JOIN_OK || env.kind == msg_kind::ERROR
        })
        .await
        .map_err(|err| format!("join reply failed: {err}"))?;
    if reply.kind != msg_kind::JOIN_OK {
        return Err(format!("join rejected: {:?}", reply.payload));
    }
    let joined: JoinResponse =
        serde_json::from_value(reply.payload).map_err(|err| err.to_string())?;
    Ok((client, joined))
}

async fn wait_snapshot<F>(client: &mut NetClient, mut predicate: F) -> Result<RoomSnapshot, String>
where
    F: FnMut(&RoomSnapshot) -> bool,
{
    let env = client
        .recv_until(TIMEOUT, |env| {
            if env.kind != msg_kind::SNAPSHOT {
                return false;
            }
            let Ok(snapshot) = serde_json::from_value::<RoomSnapshot>(env.payload.clone()) else {
                return false;
            };
            predicate(&snapshot)
        })
        .await
        .map_err(|err| format!("snapshot wait failed: {err}"))?;
    serde_json::from_value(env.payload).map_err(|err| err.to_string())
}

async fn wait_kind(client: &mut NetClient, kind: &str) -> Result<Envelope, String> {
    client
        .recv_until(TIMEOUT, |env| env.kind == kind)
        .await
        .map_err(|err| format!("waiting for {kind} failed: {err}"))
}

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        eprintln!("room_demo: {err}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let root = std::env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .windows(2)
        .find(|pair| pair[0] == "--root")
        .map(|pair| pair[1].clone())
        .unwrap_or_else(|| ".".to_string());
    let map_path = std::path::PathBuf::from(&root).join("maps/basic_kitchen.json");
    let map = MapDefinition::load(&map_path).map_err(|err| err.to_string())?;
    let mut config = ServerConfig::new(map);
    config.addr = "127.0.0.1:0".to_string();
    config.max_players = 8;
    let server = spawn_server(config)
        .await
        .map_err(|err| format!("spawn failed: {err}"))?;
    let addr = server.addr.to_string();

    let mut clients = Vec::new();
    let mut joins = Vec::new();
    for i in 0..8 {
        let (client, joined) = connect_and_join(&addr, &format!("厨子{}", i + 1)).await?;
        clients.push(client);
        joins.push(joined);
    }

    // View / skin / map theme broadcast to everyone.
    clients[0]
        .send(msg_kind::VIEW_SET, json!({"view": "top_down"}))
        .await
        .map_err(|err| err.to_string())?;
    for client in &mut clients {
        wait_kind(client, msg_kind::VIEW_MODE_STATE).await?;
    }
    clients[1]
        .send(msg_kind::SKIN_SELECT, json!({"skin": "chef_jade"}))
        .await
        .map_err(|err| err.to_string())?;
    for client in &mut clients {
        wait_kind(client, msg_kind::SKIN_STATE).await?;
    }
    clients[2]
        .send(msg_kind::MAP_THEME_SELECT, json!({"theme": "farm_banquet"}))
        .await
        .map_err(|err| err.to_string())?;
    for client in &mut clients {
        wait_kind(client, msg_kind::MAP_THEME_STATE).await?;
    }

    // Movement: server integrates inputs, all clients observe the same place.
    let moving_id = joins[0].player_id;
    let start_position = joins[0].snapshot.players[0].position;
    for seq in 1..=8u64 {
        clients[0]
            .send(
                msg_kind::INPUT,
                serde_json::to_value(InputFrame {
                    seq,
                    move_x: 0.0,
                    move_y: 1.0,
                    yaw: 0.0,
                    client_tick: seq,
                })
                .map_err(|err| err.to_string())?,
            )
            .await
            .map_err(|err| err.to_string())?;
        tokio::time::sleep(Duration::from_millis(12)).await;
    }
    tokio::time::sleep(Duration::from_millis(180)).await;
    let mut positions = Vec::new();
    let mut final_snapshot = None;
    let mut snapshots_received = 0usize;
    for client in &mut clients {
        let snapshot = wait_snapshot(client, |s| {
            s.players
                .iter()
                .find(|p| p.player_id == moving_id)
                .map(|p| p.last_input_seq == 8)
                .unwrap_or(false)
        })
        .await?;
        let player = snapshot
            .players
            .iter()
            .find(|p| p.player_id == moving_id)
            .ok_or("moving player missing")?;
        positions.push(player.position);
        final_snapshot = Some(snapshot);
        snapshots_received += 1;
    }
    let synced = positions.windows(2).all(|pair| pair[0] == pair[1]);
    let final_snapshot = final_snapshot.ok_or("no snapshot")?;

    // Server adjudicates an interaction rejection based on real distance.
    clients[4]
        .send(
            msg_kind::INTERACT,
            serde_json::to_value(InteractRequest {
                request_id: 7,
                point_id: Some("pick_pantry".into()),
                expected_distance: Some(0.1),
            })
            .map_err(|err| err.to_string())?,
        )
        .await
        .map_err(|err| err.to_string())?;
    let env = wait_kind(&mut clients[4], msg_kind::INTERACT_RESULT).await?;
    let result: InteractResult =
        serde_json::from_value(env.payload).map_err(|err| err.to_string())?;

    // Banquet/atmosphere broadcast.
    clients[5]
        .send(
            msg_kind::BANQUET_EVENT,
            json!({"kind": "open", "table_id": "table_1"}),
        )
        .await
        .map_err(|err| err.to_string())?;
    let mut banquet = None;
    for client in &mut clients {
        let env = wait_kind(client, msg_kind::BANQUET_EVENT_BROADCAST).await?;
        let event: AtmosphereEventSnapshot =
            serde_json::from_value(env.payload).map_err(|err| err.to_string())?;
        banquet = Some(event);
    }

    // Reconnect: drop player 7, wait for disconnected snapshot, resume with token.
    let resumed_id = joins[6].player_id;
    let resumed_token = joins[6].session_token.clone();
    drop(clients.remove(6));
    wait_snapshot(&mut clients[0], |s| {
        s.players
            .iter()
            .find(|p| p.player_id == resumed_id)
            .map(|p| !p.connected)
            .unwrap_or(false)
    })
    .await?;
    let mut resumed_client = NetClient::connect(&addr)
        .await
        .map_err(|err| err.to_string())?;
    resumed_client
        .hello("mhqs-room-demo-resume")
        .await
        .map_err(|err| err.to_string())?;
    resumed_client
        .send(
            msg_kind::RECONNECT,
            serde_json::to_value(ReconnectRequest {
                player_id: resumed_id,
                session_token: resumed_token,
                last_ack_tick: final_snapshot.tick as u64,
            })
            .map_err(|err| err.to_string())?,
        )
        .await
        .map_err(|err| err.to_string())?;
    let reply = resumed_client
        .recv_until(TIMEOUT, |env| {
            env.kind == msg_kind::SESSION_RESUMED || env.kind == msg_kind::ERROR
        })
        .await
        .map_err(|err| err.to_string())?;
    let resumed = reply.kind == msg_kind::SESSION_RESUMED;
    let resumed_view = if resumed {
        let state: SessionResumed =
            serde_json::from_value(reply.payload).map_err(|err| err.to_string())?;
        let player = state
            .snapshot
            .players
            .iter()
            .find(|p| p.player_id == resumed_id)
            .cloned();
        player.map(|p| p.view)
    } else {
        None
    };

    let summary = json!({
        "server": {
            "addr": addr,
            "room_id": server.room_id,
            "tick_hz": 30,
            "snapshot_hz": 20,
        },
        "clients": joins.len(),
        "players": final_snapshot.players.iter().map(|p| json!({
            "id": p.player_id,
            "name": p.name,
            "view": p.view,
            "skin": p.skin,
            "connected": p.connected,
        })).collect::<Vec<_>>(),
        "movement": {
            "player_id": moving_id,
            "start": start_position,
            "end": positions.first().copied(),
            "all_clients_identical": synced,
        },
        "view_sync": "top_down",
        "skin_sync": "chef_jade",
        "theme_sync": final_snapshot.room.theme_id,
        "adjudication": {
            "ok": result.ok,
            "error_code": result.error_code.map(|code| code.as_u32()),
            "message": result.error_message,
        },
        "banquet_event": banquet,
        "reconnect": {
            "player_id": resumed_id,
            "resumed": resumed,
            "preserved_view": resumed_view,
        },
        "snapshots_received": snapshots_received,
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).map_err(|err| err.to_string())?
    );
    server.shutdown().await;
    Ok(())
}
