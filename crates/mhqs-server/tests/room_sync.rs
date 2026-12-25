// SPDX-License-Identifier: Apache-2.0
//! End-to-end M3 authoritative server test with 8 concurrent TCP clients.

use std::time::Duration;

use mhqs_net::NetClient;
use mhqs_protocol::*;
use mhqs_scene::MapDefinition;
use mhqs_server::{spawn_server, ServerConfig};
use serde_json::json;

const TIMEOUT: Duration = Duration::from_secs(3);

fn map() -> MapDefinition {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    MapDefinition::load(root.join("maps/basic_kitchen.json")).unwrap()
}

fn config() -> ServerConfig {
    let mut config = ServerConfig::new(map());
    config.addr = "127.0.0.1:0".to_string();
    config.max_players = 8;
    config
}

async fn connect(addr: &str) -> NetClient {
    let mut client = NetClient::connect(addr).await.expect("connect");
    let hello = client.hello("m3-test").await.expect("hello");
    assert_eq!(hello.protocol, PROTOCOL_VERSION);
    assert_eq!(hello.tick_rate, 30);
    client
}

async fn join(addr: &str, name: &str) -> (NetClient, JoinResponse) {
    let mut client = connect(addr).await;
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
    assert_eq!(
        reply.kind,
        msg_kind::JOIN_OK,
        "join failed: {:?}",
        reply.payload
    );
    let joined: JoinResponse = serde_json::from_value(reply.payload).unwrap();
    (client, joined)
}

async fn recv_error(client: &mut NetClient) -> ServerError {
    let env = client
        .recv_until(TIMEOUT, |env| env.kind == msg_kind::ERROR)
        .await
        .expect("error reply");
    env.decode_error().expect("decode error")
}

async fn wait_snapshot<F>(client: &mut NetClient, mut predicate: F) -> RoomSnapshot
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
        .expect("snapshot");
    serde_json::from_value(env.payload).unwrap()
}

async fn recv_kind(client: &mut NetClient, kind: &str) -> Envelope {
    client
        .recv_until(TIMEOUT, |env| env.kind == kind)
        .await
        .unwrap_or_else(|err| panic!("waiting for {kind}: {err}"))
}

fn player_of(snapshot: &RoomSnapshot, player_id: u64) -> &PlayerSnapshot {
    snapshot
        .players
        .iter()
        .find(|player| player.player_id == player_id)
        .unwrap_or_else(|| panic!("player {player_id} missing from snapshot"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eight_clients_sync_view_skin_theme_banquet_and_reconnect() {
    let server = spawn_server(config()).await.expect("spawn server");
    let addr = server.addr.to_string();

    // Handshake errors are reported with stable codes.
    let mut future = NetClient::connect(&addr).await.unwrap();
    future
        .send(
            msg_kind::HELLO,
            json!({"protocol": PROTOCOL_VERSION + 99, "client_name": "future"}),
        )
        .await
        .unwrap();
    let err = recv_error(&mut future).await;
    assert_eq!(err.code, ErrorCode::VersionMismatch);

    // Join eight clients into the same room.
    let mut clients = Vec::new();
    let mut joins = Vec::new();
    for i in 0..8 {
        let (client, joined) = join(&addr, &format!("厨子{}", i + 1)).await;
        assert_eq!(joined.player_id, i as u64 + 1);
        assert_eq!(joined.room_id, 1);
        assert_eq!(joined.state.map_id, "basic_kitchen");
        assert_eq!(joined.state.max_players, 8);
        assert_eq!(
            joined.state.available_themes,
            vec!["default", "farm_banquet", "tang_banquet", "night_market"]
        );
        assert_eq!(joined.state.available_skins.len(), 4);
        assert_eq!(joined.state.available_views.len(), 3);
        assert_eq!(joined.state.theme_id, "default");
        assert_eq!(joined.session_token.len(), 64);
        assert_eq!(
            joined.snapshot.players.len(),
            i + 1,
            "each joining client should receive the current member list"
        );
        clients.push(client);
        joins.push(joined);
    }

    // Ninth client is rejected: server authoritative capacity.
    let mut extra = connect(&addr).await;
    extra
        .send(
            msg_kind::JOIN,
            serde_json::to_value(JoinRequest {
                room_id: 1,
                player_name: "第九人".into(),
                view: None,
                skin: None,
                theme: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut extra).await;
    assert_eq!(err.code, ErrorCode::RoomFull);
    drop(extra);

    // Every client converges on a snapshot with all 8 members.
    for client in &mut clients {
        let snapshot = wait_snapshot(client, |s| s.players.len() == 8).await;
        assert_eq!(snapshot.players.len(), 8);
        assert!(snapshot.players.iter().all(|p| p.connected));
        let text = serde_json::to_string(&snapshot).unwrap().to_lowercase();
        for banned in [
            "\"score\"",
            "\"rating\"",
            "\"ranking\"",
            "\"settlement\"",
            "\"winner\"",
        ] {
            assert!(
                !text.contains(banned),
                "snapshot must stay descriptive: {banned}"
            );
        }
    }

    // Client 0 sends movement; the server integrates and everyone sees it.
    let moving_id = joins[0].player_id;
    let start_snapshot = wait_snapshot(&mut clients[7], |s| s.players.len() == 8).await;
    let start_position = player_of(&start_snapshot, moving_id).position;
    for seq in 1..=6u64 {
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
                .unwrap(),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(12)).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    let target_tick = start_snapshot.tick + 4;
    let mut synced_positions = Vec::new();
    for client in &mut clients {
        let snapshot = wait_snapshot(client, |s| s.tick >= target_tick).await;
        let player = player_of(&snapshot, moving_id);
        assert_eq!(player.last_input_seq, 6);
        assert_eq!(player.last_processed_input_seq, 6);
        assert!(
            player.position[2] < start_position[2] - 0.1,
            "player should have moved forward: {:?} -> {:?}",
            start_position,
            player.position
        );
        synced_positions.push(player.position);
    }
    for pair in synced_positions.windows(2) {
        assert_eq!(
            pair[0], pair[1],
            "all clients must see the same authoritative position"
        );
    }

    // Invalid auth/seq/input values are rejected by the server.
    clients[0]
        .send(
            msg_kind::INPUT,
            serde_json::to_value(InputFrame {
                seq: 6,
                move_x: 0.0,
                move_y: 1.0,
                yaw: 0.0,
                client_tick: 6,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut clients[0]).await;
    assert_eq!(err.code, ErrorCode::InvalidInput);
    clients[0]
        .send(
            msg_kind::INPUT,
            serde_json::to_value(InputFrame {
                seq: 7,
                move_x: 5.0,
                move_y: 0.0,
                yaw: 0.0,
                client_tick: 7,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let err = recv_error(&mut clients[0]).await;
    assert_eq!(err.code, ErrorCode::InvalidInput);

    // Out-of-range interaction is adjudicated from the real position, not
    // from the client's claimed `expected_distance`.
    let far_id = joins[4].player_id;
    clients[4]
        .send(
            msg_kind::INTERACT,
            serde_json::to_value(InteractRequest {
                request_id: 42,
                point_id: Some("pick_pantry".into()),
                expected_distance: Some(0.2),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let env = clients[4]
        .recv_until(TIMEOUT, |env| env.kind == msg_kind::INTERACT_RESULT)
        .await
        .unwrap();
    let result: InteractResult = serde_json::from_value(env.payload).unwrap();
    assert_eq!(result.request_id, 42);
    assert_eq!(result.player_id, far_id);
    assert!(!result.ok);
    assert_eq!(result.error_code, Some(ErrorCode::OutOfRange));

    // View / skin / map-theme state changes are validated and broadcast.
    let view_target = joins[1].player_id;
    clients[1]
        .send(msg_kind::VIEW_SET, json!({"view": "top_down"}))
        .await
        .unwrap();
    for client in &mut clients {
        let env = recv_kind(client, msg_kind::VIEW_MODE_STATE).await;
        let state: ViewModeState = serde_json::from_value(env.payload).unwrap();
        assert_eq!(state.player_id, view_target);
        assert_eq!(state.view, "top_down");
    }

    let skin_target = joins[2].player_id;
    clients[2]
        .send(msg_kind::SKIN_SELECT, json!({"skin": "chef_jade"}))
        .await
        .unwrap();
    for client in &mut clients {
        let env = recv_kind(client, msg_kind::SKIN_STATE).await;
        let state: SkinState = serde_json::from_value(env.payload).unwrap();
        assert_eq!(state.player_id, skin_target);
        assert_eq!(state.skin, "chef_jade");
    }

    let theme_target = joins[3].player_id;
    clients[3]
        .send(msg_kind::MAP_THEME_SELECT, json!({"theme": "farm_banquet"}))
        .await
        .unwrap();
    for client in &mut clients {
        let env = recv_kind(client, msg_kind::MAP_THEME_STATE).await;
        let state: MapThemeState = serde_json::from_value(env.payload).unwrap();
        assert_eq!(state.theme_id, "farm_banquet");
        assert_eq!(state.player_id, theme_target);
    }
    let snapshot = wait_snapshot(&mut clients[7], |s| s.room.theme_id == "farm_banquet").await;
    assert_eq!(player_of(&snapshot, view_target).view, "top_down");
    assert_eq!(player_of(&snapshot, skin_target).skin, "chef_jade");

    // Invalid selections return stable error codes.
    clients[2]
        .send(msg_kind::SKIN_SELECT, json!({"skin": "neon"}))
        .await
        .unwrap();
    let err = recv_error(&mut clients[2]).await;
    assert_eq!(err.code, ErrorCode::SkinUnavailable);
    clients[3]
        .send(
            msg_kind::MAP_THEME_SELECT,
            json!({"theme": "cyber_banquet"}),
        )
        .await
        .unwrap();
    let err = recv_error(&mut clients[3]).await;
    assert_eq!(err.code, ErrorCode::ThemeUnavailable);
    clients[1]
        .send(msg_kind::VIEW_SET, json!({"view": "fourth_person"}))
        .await
        .unwrap();
    let err = recv_error(&mut clients[1]).await;
    assert_eq!(err.code, ErrorCode::ViewNotAllowed);

    // Banquet/atmosphere event is broadcast to every client, then throttled.
    let banquet_target = joins[5].player_id;
    clients[5]
        .send(
            msg_kind::BANQUET_EVENT,
            json!({"kind": "open", "table_id": "table_1"}),
        )
        .await
        .unwrap();
    for client in &mut clients {
        let env = recv_kind(client, msg_kind::BANQUET_EVENT_BROADCAST).await;
        let event: AtmosphereEventSnapshot = serde_json::from_value(env.payload).unwrap();
        assert_eq!(event.kind, "open");
        assert_eq!(event.player_id, banquet_target);
        assert_eq!(event.table_id.as_deref(), Some("table_1"));
        assert!(!event.message.is_empty());
    }
    clients[5]
        .send(
            msg_kind::BANQUET_EVENT,
            json!({"kind": "together", "table_id": "table_1"}),
        )
        .await
        .unwrap();
    let err = recv_error(&mut clients[5]).await;
    assert_eq!(err.code, ErrorCode::BanquetCooldown);

    // Ping/pong carries tick and time.
    clients[0]
        .send(msg_kind::PING, json!({"client_time_ms": 12345}))
        .await
        .unwrap();
    let pong = clients[0]
        .recv_until(TIMEOUT, |env| env.kind == msg_kind::PONG)
        .await
        .unwrap();
    let pong: Pong = serde_json::from_value(pong.payload).unwrap();
    assert_eq!(pong.client_time_ms, 12345);
    assert!(pong.server_tick > 0);

    // Non-monotonic envelope sequence is rejected.
    let stale_env = Envelope::new(1, msg_kind::PING, json!({"client_time_ms": 1}));
    clients[0].send_envelope(&stale_env).await.unwrap();
    let err = recv_error(&mut clients[0]).await;
    assert_eq!(err.code, ErrorCode::BadRequest);

    // Reconnect: drop client 1 (player 2), observe disconnected state, reject
    // wrong token, then resume with the session token and preserved view.
    let resumed_id = joins[1].player_id;
    let resumed_token = joins[1].session_token.clone();
    let dropped = clients.remove(1);
    drop(dropped);
    wait_snapshot(&mut clients[0], |s| {
        s.players
            .iter()
            .find(|p| p.player_id == resumed_id)
            .map(|p| !p.connected)
            .unwrap_or(false)
    })
    .await;

    let mut bad = connect(&addr).await;
    bad.send(
        msg_kind::RECONNECT,
        serde_json::to_value(ReconnectRequest {
            player_id: resumed_id,
            session_token: "wrong-token".into(),
            last_ack_tick: 0,
        })
        .unwrap(),
    )
    .await
    .unwrap();
    let err = recv_error(&mut bad).await;
    assert_eq!(err.code, ErrorCode::ReconnectExpired);
    drop(bad);

    let mut resumed = connect(&addr).await;
    resumed
        .send(
            msg_kind::RECONNECT,
            serde_json::to_value(ReconnectRequest {
                player_id: resumed_id,
                session_token: resumed_token.clone(),
                last_ack_tick: 10,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let reply = resumed
        .recv_until(TIMEOUT, |env| {
            env.kind == msg_kind::SESSION_RESUMED || env.kind == msg_kind::ERROR
        })
        .await
        .unwrap();
    assert_eq!(reply.kind, msg_kind::SESSION_RESUMED, "{:?}", reply.payload);
    let resumed_state: SessionResumed = serde_json::from_value(reply.payload).unwrap();
    assert_eq!(resumed_state.player_id, resumed_id);
    assert_eq!(resumed_state.last_ack_tick, 10);
    let restored = player_of(&resumed_state.snapshot, resumed_id);
    assert!(restored.connected);
    assert_eq!(restored.view, "top_down");
    assert_eq!(resumed_state.snapshot.room.theme_id, "farm_banquet");
    clients.insert(1, resumed);

    // Resumed connection receives snapshots again.
    let after = wait_snapshot(&mut clients[1], |s| s.players.len() == 8).await;
    assert!(player_of(&after, resumed_id).connected);

    server.shutdown().await;
}
