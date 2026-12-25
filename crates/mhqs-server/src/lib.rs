// SPDX-License-Identifier: Apache-2.0
//! Self-built authoritative room server (M3).
//!
//! * fixed 30 Hz simulation tick, 20 Hz snapshots;
//! * length-prefixed JSON envelopes over TCP (shared with `mhqs-net`);
//! * server-side validation of movement, interaction distance, seats, skins,
//!   views, map themes, banquet cooldowns, rate limits and reconnect tokens;
//! * broadcast of snapshots, view/skin/theme state and atmosphere events.
//!
//! There is no scoring, settlement, ranking or reward logic anywhere.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mhqs_game::{
    skin_def, theme_def, ActionError, AtmosphereEvent, GameEvent, IngredientKind, MoveInput,
    RoomError, RoomPlayer, RoomSim, RoomView, StationState, DEFAULT_MAX_PLAYERS,
    DEFAULT_RECONNECT_TICKS, MAX_ROOM_PLAYERS,
};
use mhqs_net::{encode_frame, FrameDecoder, TokenBucket};
use mhqs_protocol::messages::msg_kind;
use mhqs_protocol::*;
use mhqs_scene::MapDefinition;
use serde_json::{json, Value};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch, Mutex};
use tokio::task::JoinHandle;

#[derive(Debug, Error)]
pub enum ServerStartError {
    #[error("invalid server config: {0}")]
    Config(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Configuration for one authoritative room server.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Bind address, e.g. `127.0.0.1:7777` or `127.0.0.1:0` for an ephemeral port.
    pub addr: String,
    pub room_id: u64,
    pub map: MapDefinition,
    pub max_players: usize,
    pub tick_hz: u32,
    pub snapshot_hz: u32,
    pub reconnect_ticks: u64,
}

impl ServerConfig {
    pub fn new(map: MapDefinition) -> Self {
        Self {
            addr: "127.0.0.1:7777".to_string(),
            room_id: 1,
            map,
            max_players: DEFAULT_MAX_PLAYERS,
            tick_hz: 30,
            snapshot_hz: 20,
            reconnect_ticks: DEFAULT_RECONNECT_TICKS,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.tick_hz == 0 || self.tick_hz > 120 {
            return Err(format!("tick_hz {} out of range 1..=120", self.tick_hz));
        }
        if self.snapshot_hz == 0 || self.snapshot_hz > self.tick_hz * 2 {
            return Err(format!(
                "snapshot_hz {} out of range 1..={}",
                self.snapshot_hz,
                self.tick_hz * 2
            ));
        }
        if self.max_players == 0 || self.max_players > MAX_ROOM_PLAYERS {
            return Err(format!(
                "max_players {} out of range 1..={MAX_ROOM_PLAYERS}",
                self.max_players
            ));
        }
        Ok(())
    }
}

/// A server push message; each connection assigns its own envelope sequence.
#[derive(Debug, Clone)]
pub struct PushMessage {
    pub kind: String,
    pub payload: Value,
}

impl PushMessage {
    pub fn new(kind: impl Into<String>, payload: Value) -> Self {
        Self {
            kind: kind.into(),
            payload,
        }
    }
}

struct ServerContext {
    room: Arc<Mutex<RoomSim>>,
    pushes: broadcast::Sender<Arc<PushMessage>>,
    room_id: u64,
    tick_counter: Arc<AtomicU64>,
}

/// Handle to a running server. Calling [`Self::shutdown`] stops the accept and
/// simulation loops; dropping the handle signals shutdown as well.
pub struct RunningServer {
    pub addr: SocketAddr,
    pub room_id: u64,
    shutdown: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl RunningServer {
    /// Signal all loops to stop and wait for them to finish.
    pub async fn shutdown(mut self) {
        let _ = self.shutdown.send(true);
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
    }
}

/// Bind the listener and spawn the accept, tick and snapshot loops.
pub async fn spawn_server(config: ServerConfig) -> Result<RunningServer, ServerStartError> {
    config.validate().map_err(ServerStartError::Config)?;
    let listener = TcpListener::bind(&config.addr).await?;
    let addr = listener.local_addr()?;

    let salt = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32);
    let mut sim = RoomSim::with_salt(config.room_id, config.map.clone(), config.max_players, salt);
    sim.reconnect_ticks = config.reconnect_ticks;
    let room = Arc::new(Mutex::new(sim));
    let (pushes, _) = broadcast::channel::<Arc<PushMessage>>(128);
    let (shutdown, _) = watch::channel(false);
    let tick_counter = Arc::new(AtomicU64::new(0));

    let ctx = Arc::new(ServerContext {
        room: room.clone(),
        pushes: pushes.clone(),
        room_id: config.room_id,
        tick_counter: tick_counter.clone(),
    });

    // Accept loop.
    let accept_ctx = ctx.clone();
    let mut accept_shutdown = shutdown.subscribe();
    let accept_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = accept_shutdown.changed() => break,
                result = listener.accept() => {
                    match result {
                        Ok((stream, _peer)) => {
                            let ctx = accept_ctx.clone();
                            tokio::spawn(async move {
                                handle_connection(stream, ctx).await;
                            });
                        }
                        Err(err) => {
                            eprintln!("mhqs-server: accept error: {err}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
    });

    // Fixed simulation tick loop.
    let tick_duration = Duration::from_secs_f64(1.0 / config.tick_hz as f64);
    let tick_room = room.clone();
    let tick_counter_loop = tick_counter.clone();
    let mut tick_shutdown = shutdown.subscribe();
    let tick_task = tokio::spawn(async move {
        let mut interval =
            tokio::time::interval_at(tokio::time::Instant::now() + tick_duration, tick_duration);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = tick_shutdown.changed() => break,
                _ = interval.tick() => {
                    let mut room = tick_room.lock().await;
                    let _events = room.tick();
                    tick_counter_loop.store(room.tick, Ordering::Relaxed);
                }
            }
        }
    });

    // Snapshot broadcast loop (20 Hz by default).
    let snapshot_duration = Duration::from_secs_f64(1.0 / config.snapshot_hz as f64);
    let snapshot_room = room.clone();
    let snapshot_pushes = pushes.clone();
    let mut snapshot_shutdown = shutdown.subscribe();
    let snapshot_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + snapshot_duration,
            snapshot_duration,
        );
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = snapshot_shutdown.changed() => break,
                _ = interval.tick() => {
                    let snapshot = {
                        let room = snapshot_room.lock().await;
                        room_snapshot(&room)
                    };
                    if let Ok(payload) = serde_json::to_value(&snapshot) {
                        let _ = snapshot_pushes.send(Arc::new(PushMessage::new(
                            msg_kind::SNAPSHOT,
                            payload,
                        )));
                    }
                }
            }
        }
    });

    Ok(RunningServer {
        addr,
        room_id: config.room_id,
        shutdown,
        tasks: vec![accept_task, tick_task, snapshot_task],
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn broadcast(ctx: &ServerContext, kind: &str, payload: Value) {
    let _ = ctx.pushes.send(Arc::new(PushMessage::new(kind, payload)));
}

pub fn room_state_view(room: &RoomSim) -> RoomStateView {
    RoomStateView {
        room_id: room.room_id,
        map_id: room.map.map_id.clone(),
        theme_id: room.theme_id.clone(),
        available_themes: room.available_themes(),
        available_skins: room.available_skins(),
        available_views: room.available_views(),
        max_players: room.max_players,
        tick: room.tick as u32,
    }
}

pub fn atmosphere_snapshot(event: &AtmosphereEvent) -> AtmosphereEventSnapshot {
    AtmosphereEventSnapshot {
        event_id: event.event_id,
        kind: event.kind.clone(),
        table_id: event.table_id.clone(),
        player_id: event.player_id,
        tick: event.tick as u32,
        message: event.message.clone(),
    }
}

fn player_snapshot(player: &RoomPlayer) -> PlayerSnapshot {
    PlayerSnapshot {
        player_id: player.id,
        name: player.name.clone(),
        connected: player.connected,
        position: [player.position.x, player.position.y, player.position.z],
        yaw: player.yaw,
        view: player.view.as_str().to_string(),
        skin: player.skin.clone(),
        selected_ingredient: player.selected_ingredient.as_str().to_string(),
        carried: player
            .carried
            .iter()
            .map(|kind| kind.as_str().to_string())
            .collect(),
        carried_dish: player
            .carried_dish
            .as_ref()
            .map(|dish| dish.recipe.id.clone()),
        carried_dish_name: player
            .carried_dish
            .as_ref()
            .map(|dish| dish.recipe.name.clone()),
        seated: player.seated.clone(),
        last_input_seq: player.last_input_seq,
        last_processed_input_seq: player.last_input_seq,
    }
}

fn station_snapshot(id: &str, state: &StationState) -> StationSnapshot {
    let (kind, ingredients, chopped, cooked, progress) = match state {
        StationState::Pantry => ("pantry", Vec::new(), false, false, 0),
        StationState::Prep { item, progress } => match item {
            Some(item) => (
                "prep",
                item.ingredients
                    .iter()
                    .map(|k| k.as_str().to_string())
                    .collect(),
                item.chopped,
                false,
                *progress,
            ),
            None => ("prep", Vec::new(), false, false, *progress),
        },
        StationState::Stove { item, progress } => match item {
            Some(item) => (
                "stove",
                item.ingredients
                    .iter()
                    .map(|k| k.as_str().to_string())
                    .collect(),
                false,
                item.cooked,
                *progress,
            ),
            None => ("stove", Vec::new(), false, false, *progress),
        },
        StationState::Serving => ("serving", Vec::new(), false, false, 0),
    };
    StationSnapshot {
        id: id.to_string(),
        state: kind.to_string(),
        ingredients,
        chopped,
        cooked,
        progress,
    }
}

pub fn room_snapshot(room: &RoomSim) -> RoomSnapshot {
    RoomSnapshot {
        tick: room.tick as u32,
        ack_tick: room.tick as u32,
        room: room_state_view(room),
        players: room.players.values().map(player_snapshot).collect(),
        stations: room
            .stations
            .iter()
            .map(|(id, state)| station_snapshot(id, state))
            .collect(),
        table_dishes: room
            .table_dishes
            .iter()
            .map(|(table_id, dish)| TableDishSnapshot {
                table_id: table_id.clone(),
                recipe_id: dish.recipe.id.clone(),
                dish_name: dish.recipe.name.clone(),
                description: dish.recipe.description.clone(),
            })
            .collect(),
        last_banquet_event: room.atmosphere_events.last().map(atmosphere_snapshot),
    }
}

fn event_kind(event: &GameEvent) -> &'static str {
    match event {
        GameEvent::IngredientPicked { .. } => "ingredient_picked",
        GameEvent::IngredientsPlaced { .. } => "ingredients_placed",
        GameEvent::Chopped { .. } => "chopped",
        GameEvent::CookingStarted { .. } => "cooking_started",
        GameEvent::Cooked { .. } => "cooked",
        GameEvent::DishPlated { .. } => "dish_plated",
        GameEvent::DishServed { .. } => "dish_served",
        GameEvent::Seated { .. } => "seated",
        GameEvent::StoodUp => "stood_up",
        GameEvent::Toast { .. } => "toast",
    }
}

pub fn error_for_room(err: &RoomError) -> (ErrorCode, String) {
    let code = match err {
        RoomError::RoomFull { .. } => ErrorCode::RoomFull,
        RoomError::WrongRoom => ErrorCode::RoomNotFound,
        RoomError::InvalidName { .. } => ErrorCode::InvalidInput,
        RoomError::PlayerNotFound(_) | RoomError::PlayerDisconnected { .. } => ErrorCode::NotInRoom,
        RoomError::ReconnectFailed(_) => ErrorCode::ReconnectExpired,
        RoomError::InvalidInput(_) => ErrorCode::InvalidInput,
        RoomError::UnknownSkin(_) => ErrorCode::SkinUnavailable,
        RoomError::UnknownTheme(_) => ErrorCode::ThemeUnavailable,
        RoomError::ViewNotAllowed(_) => ErrorCode::ViewNotAllowed,
        RoomError::UnknownBanquetEvent(_) => ErrorCode::BanquetEventInvalid,
        RoomError::BanquetCooldown => ErrorCode::BanquetCooldown,
        RoomError::Action(action) => match action {
            ActionError::NoInteractableInRange { .. } | ActionError::NotAtTable => {
                ErrorCode::OutOfRange
            }
            ActionError::MissingTarget
            | ActionError::UnsupportedInteraction(_)
            | ActionError::Recipe(_) => ErrorCode::BadRequest,
            _ => ErrorCode::ActionRejected,
        },
    };
    (code, err.to_string())
}

struct ConnectionState {
    out_tx: mpsc::Sender<PushMessage>,
    player_id: Option<u64>,
    session_token: Option<String>,
    hello_done: bool,
    last_seq: u64,
    started: Instant,
    input_bucket: TokenBucket,
    interact_bucket: TokenBucket,
}

impl ConnectionState {
    fn new(out_tx: mpsc::Sender<PushMessage>) -> Self {
        Self {
            out_tx,
            player_id: None,
            session_token: None,
            hello_done: false,
            last_seq: 0,
            started: Instant::now(),
            // Architecture budget: inputs 60/s, interactions 10/s.
            input_bucket: TokenBucket::new(60.0, 60.0),
            interact_bucket: TokenBucket::new(10.0, 10.0),
        }
    }

    async fn send(&self, kind: &str, payload: Value) {
        let _ = self.out_tx.send(PushMessage::new(kind, payload)).await;
    }

    async fn send_error(&self, code: ErrorCode, message: impl Into<String>) {
        let error = ServerError::new(code, message);
        let payload = serde_json::to_value(error).unwrap_or(Value::Null);
        self.send(msg_kind::ERROR, payload).await;
    }
}

async fn handle_connection(stream: TcpStream, ctx: Arc<ServerContext>) {
    let _ = stream.set_nodelay(true);
    let (mut reader, mut writer) = stream.into_split();
    let (out_tx, mut out_rx) = mpsc::channel::<PushMessage>(256);

    let writer_task = tokio::spawn(async move {
        let mut seq = 0u64;
        while let Some(message) = out_rx.recv().await {
            seq += 1;
            let envelope = Envelope::new(seq, message.kind, message.payload);
            let Ok(text) = envelope.to_json() else {
                continue;
            };
            let Ok(frame) = encode_frame(text.as_bytes()) else {
                continue;
            };
            if writer.write_all(&frame).await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    });

    let joined_gate = Arc::new(AtomicBool::new(false));
    let mut broadcast_rx = ctx.pushes.subscribe();
    let forward_tx = out_tx.clone();
    let gate = joined_gate.clone();
    let forward_task = tokio::spawn(async move {
        loop {
            match broadcast_rx.recv().await {
                Ok(message) => {
                    if gate.load(Ordering::Relaxed)
                        && forward_tx.send((*message).clone()).await.is_err()
                    {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut conn = ConnectionState::new(out_tx);
    let mut decoder = FrameDecoder::new();
    let mut buf = [0u8; 4096];
    'read: loop {
        let read = match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => break,
        };
        let frames = match decoder.feed(&buf[..read]) {
            Ok(frames) => frames,
            Err(_) => break,
        };
        for frame in frames {
            let Ok(text) = std::str::from_utf8(&frame) else {
                conn.send_error(ErrorCode::BadRequest, "non-utf8 envelope")
                    .await;
                continue;
            };
            let envelope = match Envelope::from_json(text) {
                Ok(envelope) => envelope,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, err.to_string())
                        .await;
                    continue;
                }
            };
            process_envelope(&mut conn, envelope, &ctx, &joined_gate).await;
            if conn.out_tx.is_closed() {
                break 'read;
            }
        }
    }

    if let Some(player_id) = conn.player_id {
        let mut room = ctx.room.lock().await;
        room.disconnect(player_id);
    }
    forward_task.abort();
    drop(conn);
    let _ = writer_task.await;
}

async fn process_envelope(
    conn: &mut ConnectionState,
    envelope: Envelope,
    ctx: &Arc<ServerContext>,
    joined_gate: &Arc<AtomicBool>,
) {
    if let Err(err) = envelope.validate() {
        conn.send_error(ErrorCode::BadRequest, err.to_string())
            .await;
        return;
    }
    if envelope.seq == 0 || envelope.seq <= conn.last_seq {
        conn.send_error(
            ErrorCode::BadRequest,
            format!(
                "non-monotonic envelope seq {} (last {})",
                envelope.seq, conn.last_seq
            ),
        )
        .await;
        return;
    }
    conn.last_seq = envelope.seq;

    match envelope.kind.as_str() {
        msg_kind::HELLO => {
            let hello: ClientHello = match serde_json::from_value(envelope.payload) {
                Ok(hello) => hello,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad hello: {err}"))
                        .await;
                    return;
                }
            };
            match negotiate(&hello) {
                Ok(server_hello) => {
                    conn.hello_done = true;
                    let payload = serde_json::to_value(server_hello).unwrap_or(Value::Null);
                    conn.send(msg_kind::HELLO, payload).await;
                }
                Err(err) => {
                    conn.send_error(ErrorCode::VersionMismatch, err.to_string())
                        .await;
                }
            }
        }
        msg_kind::JOIN => {
            if !conn.hello_done {
                conn.send_error(
                    ErrorCode::BadRequest,
                    "hello handshake required before join",
                )
                .await;
                return;
            }
            if conn.player_id.is_some() {
                conn.send_error(ErrorCode::AlreadyInRoom, "connection already joined a room")
                    .await;
                return;
            }
            let request: JoinRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad join: {err}"))
                        .await;
                    return;
                }
            };
            if request.room_id != ctx.room_id {
                conn.send_error(
                    ErrorCode::RoomNotFound,
                    format!("room {} does not exist", request.room_id),
                )
                .await;
                return;
            }
            let requested_view = match request.view.as_deref() {
                Some(raw) => match RoomView::parse(raw) {
                    Some(view) => Some(view),
                    None => {
                        conn.send_error(ErrorCode::ViewNotAllowed, format!("unknown view `{raw}`"))
                            .await;
                        return;
                    }
                },
                None => None,
            };
            let result = {
                let mut room = ctx.room.lock().await;
                match room.add_player(
                    &request.player_name,
                    requested_view,
                    request.skin.as_deref(),
                    request.theme.as_deref(),
                ) {
                    Ok(joined) => {
                        let state = room_state_view(&room);
                        let snapshot = room_snapshot(&room);
                        Ok((joined, state, snapshot))
                    }
                    Err(err) => Err(err),
                }
            };
            match result {
                Ok((joined, state, snapshot)) => {
                    conn.player_id = Some(joined.player_id);
                    conn.session_token = Some(joined.session_token.clone());
                    joined_gate.store(true, Ordering::Relaxed);
                    let response = JoinResponse {
                        player_id: joined.player_id,
                        session_token: joined.session_token,
                        room_id: ctx.room_id,
                        state,
                        snapshot,
                    };
                    let payload = serde_json::to_value(response).unwrap_or(Value::Null);
                    conn.send(msg_kind::JOIN_OK, payload).await;
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::RECONNECT => {
            if !conn.hello_done {
                conn.send_error(
                    ErrorCode::BadRequest,
                    "hello handshake required before reconnect",
                )
                .await;
                return;
            }
            if conn.player_id.is_some() {
                conn.send_error(ErrorCode::AlreadyInRoom, "connection already joined a room")
                    .await;
                return;
            }
            let request: ReconnectRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad reconnect: {err}"))
                        .await;
                    return;
                }
            };
            let result = {
                let mut room = ctx.room.lock().await;
                match room.reconnect(
                    request.player_id,
                    &request.session_token,
                    request.last_ack_tick,
                ) {
                    Ok(resumed) => {
                        let state = room_state_view(&room);
                        let snapshot = room_snapshot(&room);
                        Ok((resumed, state, snapshot))
                    }
                    Err(err) => Err(err),
                }
            };
            match result {
                Ok((resumed, state, snapshot)) => {
                    conn.player_id = Some(resumed.player_id);
                    conn.session_token = Some(resumed.session_token.clone());
                    joined_gate.store(true, Ordering::Relaxed);
                    let response = SessionResumed {
                        player_id: resumed.player_id,
                        session_token: resumed.session_token,
                        last_ack_tick: resumed.last_ack_tick,
                        state,
                        snapshot,
                    };
                    let payload = serde_json::to_value(response).unwrap_or(Value::Null);
                    conn.send(msg_kind::SESSION_RESUMED, payload).await;
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::INPUT => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            let frame: InputFrame = match serde_json::from_value(envelope.payload) {
                Ok(frame) => frame,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad input: {err}"))
                        .await;
                    return;
                }
            };
            if !conn
                .input_bucket
                .try_consume(conn.started.elapsed().as_secs_f32(), 1.0)
            {
                conn.send_error(ErrorCode::RateLimited, "input rate exceeded (60/s)")
                    .await;
                return;
            }
            let result = {
                let mut room = ctx.room.lock().await;
                room.apply_input(
                    player_id,
                    MoveInput {
                        seq: frame.seq,
                        move_x: frame.move_x,
                        move_y: frame.move_y,
                        yaw: frame.yaw,
                        client_tick: frame.client_tick,
                    },
                )
            };
            if let Err(err) = result {
                let (code, message) = error_for_room(&err);
                conn.send_error(code, message).await;
            }
        }
        msg_kind::SELECT_INGREDIENT => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            let select: SelectIngredient = match serde_json::from_value(envelope.payload) {
                Ok(select) => select,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad select: {err}"))
                        .await;
                    return;
                }
            };
            let Some(kind) = IngredientKind::parse(&select.ingredient) else {
                conn.send_error(
                    ErrorCode::InvalidInput,
                    format!("unknown ingredient `{}`", select.ingredient),
                )
                .await;
                return;
            };
            let result = {
                let mut room = ctx.room.lock().await;
                room.select_ingredient(player_id, kind)
            };
            if let Err(err) = result {
                let (code, message) = error_for_room(&err);
                conn.send_error(code, message).await;
            }
        }
        msg_kind::INTERACT => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            let request: InteractRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad interact: {err}"))
                        .await;
                    return;
                }
            };
            if !conn
                .interact_bucket
                .try_consume(conn.started.elapsed().as_secs_f32(), 1.0)
            {
                let result = InteractResult {
                    request_id: request.request_id,
                    player_id,
                    ok: false,
                    event_kind: None,
                    message: None,
                    error_code: Some(ErrorCode::RateLimited),
                    error_message: Some("interact rate exceeded (10/s)".into()),
                    tick: ctx.tick_counter.load(Ordering::Relaxed) as u32,
                };
                conn.send(
                    msg_kind::INTERACT_RESULT,
                    serde_json::to_value(result).unwrap_or(Value::Null),
                )
                .await;
                return;
            }
            let outcome = {
                let mut room = ctx.room.lock().await;
                let tick = room.tick as u32;
                match room.apply_interact(
                    player_id,
                    request.point_id.as_deref(),
                    request.expected_distance,
                ) {
                    Ok(outcome) => Ok((outcome, tick)),
                    Err(err) => Err((err, tick)),
                }
            };
            match outcome {
                Ok((outcome, tick)) => {
                    let result = InteractResult {
                        request_id: request.request_id,
                        player_id,
                        ok: true,
                        event_kind: Some(event_kind(&outcome.event).to_string()),
                        message: Some(outcome.event.message()),
                        error_code: None,
                        error_message: None,
                        tick,
                    };
                    conn.send(
                        msg_kind::INTERACT_RESULT,
                        serde_json::to_value(result).unwrap_or(Value::Null),
                    )
                    .await;
                    if let Some(atmosphere) = outcome.atmosphere {
                        let payload = serde_json::to_value(atmosphere_snapshot(&atmosphere))
                            .unwrap_or(Value::Null);
                        broadcast(ctx, msg_kind::BANQUET_EVENT_BROADCAST, payload);
                    }
                }
                Err((err, tick)) => {
                    let (code, message) = error_for_room(&err);
                    let result = InteractResult {
                        request_id: request.request_id,
                        player_id,
                        ok: false,
                        event_kind: None,
                        message: None,
                        error_code: Some(code),
                        error_message: Some(message),
                        tick,
                    };
                    conn.send(
                        msg_kind::INTERACT_RESULT,
                        serde_json::to_value(result).unwrap_or(Value::Null),
                    )
                    .await;
                }
            }
        }
        msg_kind::VIEW_SET => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            let request: ViewModeSet = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad view_set: {err}"))
                        .await;
                    return;
                }
            };
            let Some(view) = RoomView::parse(&request.view) else {
                conn.send_error(
                    ErrorCode::ViewNotAllowed,
                    format!("unknown view `{}`", request.view),
                )
                .await;
                return;
            };
            let result = {
                let mut room = ctx.room.lock().await;
                room.set_view(player_id, view)
            };
            match result {
                Ok(()) => {
                    let payload = ViewModeState {
                        player_id,
                        view: view.as_str().to_string(),
                    };
                    broadcast(
                        ctx,
                        msg_kind::VIEW_MODE_STATE,
                        serde_json::to_value(payload).unwrap_or(Value::Null),
                    );
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::SKIN_SELECT => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            let request: SkinSelect = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad skin_select: {err}"))
                        .await;
                    return;
                }
            };
            let result = {
                let mut room = ctx.room.lock().await;
                room.select_skin(player_id, &request.skin)
            };
            match result {
                Ok(()) => {
                    let payload = SkinState {
                        player_id,
                        skin: request.skin,
                    };
                    broadcast(
                        ctx,
                        msg_kind::SKIN_STATE,
                        serde_json::to_value(payload).unwrap_or(Value::Null),
                    );
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::MAP_THEME_SELECT => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            let request: MapThemeSelect = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(
                        ErrorCode::BadRequest,
                        format!("bad map_theme_select: {err}"),
                    )
                    .await;
                    return;
                }
            };
            let result = {
                let mut room = ctx.room.lock().await;
                match room.select_theme(player_id, &request.theme) {
                    Ok(()) => Ok((room.theme_id.clone(), room.tick as u32)),
                    Err(err) => Err(err),
                }
            };
            match result {
                Ok((theme_id, tick)) => {
                    let payload = MapThemeState {
                        theme_id,
                        player_id,
                        tick,
                    };
                    broadcast(
                        ctx,
                        msg_kind::MAP_THEME_STATE,
                        serde_json::to_value(payload).unwrap_or(Value::Null),
                    );
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::BANQUET_EVENT => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            let request: BanquetEventRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad banquet_event: {err}"))
                        .await;
                    return;
                }
            };
            let result = {
                let mut room = ctx.room.lock().await;
                room.request_banquet(player_id, &request.kind, request.table_id.as_deref())
            };
            match result {
                Ok(event) => {
                    let payload =
                        serde_json::to_value(atmosphere_snapshot(&event)).unwrap_or(Value::Null);
                    broadcast(ctx, msg_kind::BANQUET_EVENT_BROADCAST, payload);
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::PING => {
            let ping: Ping = match serde_json::from_value(envelope.payload) {
                Ok(ping) => ping,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad ping: {err}"))
                        .await;
                    return;
                }
            };
            let pong = Pong {
                client_time_ms: ping.client_time_ms,
                server_tick: ctx.tick_counter.load(Ordering::Relaxed) as u32,
                server_time_ms: now_ms(),
            };
            conn.send(
                msg_kind::PONG,
                serde_json::to_value(pong).unwrap_or(Value::Null),
            )
            .await;
        }
        other => {
            conn.send_error(
                ErrorCode::BadRequest,
                format!("unknown message kind `{other}`"),
            )
            .await;
        }
    }
}

/// Small helper used by tooling/demos: server-side description of the room.
pub fn describe_server_state(room: &RoomSim) -> Value {
    json!({
        "room": room_state_view(room),
        "players": room.players.len(),
        "connected": room.players.values().filter(|p| p.connected).count(),
        "skin": skin_def("chef_white").map(|skin| skin.label),
        "theme": theme_def(&room.theme_id).map(|theme| theme.label),
        "tick": room.tick,
        "snapshot_players": room_snapshot(room).players.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validation_rejects_bad_rates_and_sizes() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let map = MapDefinition::load(root.join("maps/basic_kitchen.json")).unwrap();
        let mut config = ServerConfig::new(map);
        config.validate().unwrap();
        config.tick_hz = 0;
        assert!(config.validate().is_err());
        config.tick_hz = 30;
        config.snapshot_hz = 0;
        assert!(config.validate().is_err());
        config.snapshot_hz = 20;
        config.max_players = 0;
        assert!(config.validate().is_err());
        config.max_players = MAX_ROOM_PLAYERS + 1;
        assert!(config.validate().is_err());
    }

    #[test]
    fn error_mapping_covers_validation_classes() {
        assert_eq!(
            error_for_room(&RoomError::RoomFull { max: 8 }).0,
            ErrorCode::RoomFull
        );
        assert_eq!(
            error_for_room(&RoomError::ReconnectFailed("x".into())).0,
            ErrorCode::ReconnectExpired
        );
        assert_eq!(
            error_for_room(&RoomError::Action(ActionError::NoInteractableInRange {
                position: [0.0; 3]
            }))
            .0,
            ErrorCode::OutOfRange
        );
        assert_eq!(
            error_for_room(&RoomError::BanquetCooldown).0,
            ErrorCode::BanquetCooldown
        );
        assert_eq!(
            error_for_room(&RoomError::UnknownSkin("x".into())).0,
            ErrorCode::SkinUnavailable
        );
    }
}
