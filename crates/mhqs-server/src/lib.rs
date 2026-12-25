// SPDX-License-Identifier: Apache-2.0
//! Self-built authoritative room server (M3 + M4).
//!
//! * fixed 30 Hz simulation tick; 20 Hz full snapshots for small rooms and
//!   per-viewer AOI + incremental deltas at 15 Hz for rooms above the large-room
//!   threshold (up to 100 players), with server-side metrics;
//! * length-prefixed JSON envelopes over TCP (shared with `mhqs-net`);
//! * server-side validation of movement, interaction distance, seats, skins,
//!   views, map themes, banquet cooldowns, rate limits and reconnect tokens;
//! * M4: UGC upload/scan/review/manifest/fetch (unreviewed assets never leave
//!   the server), reports, quality advice, server-clock festivals, zoned maps,
//!   ambient passers-by and participation-only collection.
//!
//! There is no scoring, settlement, ranking or reward logic anywhere.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mhqs_data::{AssetRecord, UgcError, UgcService};
use mhqs_game::{
    skin_def, theme_def, ActionError, CollectionBook, CollectionEntry, FestivalCatalog, GameEvent,
    IngredientKind, MoveInput, Recipe, RoomError, RoomSim, RoomView, DEFAULT_AOI_MAX_ENTITIES,
    DEFAULT_AOI_RADIUS, DEFAULT_MAX_PLAYERS, DEFAULT_RECONNECT_TICKS, MAX_ROOM_PLAYERS,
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

mod admin;
pub mod metrics;
pub mod observability;
pub mod quality;
pub mod snapshot;

use observability::{should_sample_tick, RollingLog, DEFAULT_LOG_MAX_BYTES};

pub use metrics::{
    MetricsSummary, ServerMetrics, AOI_ENTITY_CAP, SNAPSHOT_HARD_MAX_BYTES,
    SNAPSHOT_P95_BUDGET_BYTES, TICK_P95_BUDGET_MS,
};
pub use quality::{quality_advice, LARGE_ROOM_THRESHOLD};
pub use snapshot::{
    atmosphere_snapshot, festival_state, room_snapshot, room_snapshot_with, room_state_view,
    snapshot_for_viewer, SnapshotBaseline,
};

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
    /// Rooms with more players than this switch to AOI + delta snapshots.
    pub delta_snapshot_threshold: usize,
    pub aoi_radius: f32,
    pub aoi_max_entities: usize,
    /// Snapshot rate used while a room is in large-room mode.
    pub large_room_snapshot_hz: u32,
    /// Server-clock festival catalog.
    pub festivals: FestivalCatalog,
    /// Optional UGC store; when `None`, upload/manifest/fetch/report return
    /// `upload_storage_failed`.
    pub ugc: Option<Arc<UgcService>>,
    /// Test hook: freeze the festival clock at this epoch-ms value.
    pub clock_override_ms: Option<u64>,
    /// Optional HTTP health/metrics listener (e.g. `127.0.0.1:7778` or `:0`).
    pub admin_addr: Option<String>,
    /// Optional directory for JSON-lines server logs (`server.log`).
    pub log_dir: Option<PathBuf>,
    /// Rotate `server.log` after this many bytes (minimum 1024).
    pub log_max_bytes: u64,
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
            delta_snapshot_threshold: 12,
            aoi_radius: DEFAULT_AOI_RADIUS,
            aoi_max_entities: DEFAULT_AOI_MAX_ENTITIES,
            large_room_snapshot_hz: 15,
            festivals: FestivalCatalog::official(),
            ugc: None,
            clock_override_ms: None,
            admin_addr: None,
            log_dir: None,
            log_max_bytes: DEFAULT_LOG_MAX_BYTES,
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
        if self.large_room_snapshot_hz == 0 || self.large_room_snapshot_hz > self.snapshot_hz {
            return Err(format!(
                "large_room_snapshot_hz {} out of range 1..={}",
                self.large_room_snapshot_hz, self.snapshot_hz
            ));
        }
        if self.delta_snapshot_threshold > MAX_ROOM_PLAYERS {
            return Err(format!(
                "delta_snapshot_threshold {} out of range 0..={MAX_ROOM_PLAYERS}",
                self.delta_snapshot_threshold
            ));
        }
        if !self.aoi_radius.is_finite() || self.aoi_radius <= 0.0 {
            return Err(format!(
                "aoi_radius {} must be finite and positive",
                self.aoi_radius
            ));
        }
        if self.aoi_max_entities == 0 || self.aoi_max_entities > 512 {
            return Err(format!(
                "aoi_max_entities {} out of range 1..=512",
                self.aoi_max_entities
            ));
        }
        if self.log_max_bytes < 1024 {
            return Err(format!(
                "log_max_bytes {} must be at least 1024",
                self.log_max_bytes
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

struct ClientEntry {
    conn_id: u64,
    tx: mpsc::Sender<PushMessage>,
    baseline: SnapshotBaseline,
}

struct ServerContext {
    room: Arc<Mutex<RoomSim>>,
    pushes: broadcast::Sender<Arc<PushMessage>>,
    room_id: u64,
    tick_counter: Arc<AtomicU64>,
    clients: StdMutex<BTreeMap<u64, ClientEntry>>,
    metrics: Arc<ServerMetrics>,
    festivals: FestivalCatalog,
    ugc: Option<Arc<UgcService>>,
    clock_override_ms: Option<u64>,
    snapshot_hz: u32,
    tick_hz: u32,
    max_players: usize,
    large_room_snapshot_hz: u32,
    delta_threshold: usize,
    aoi_radius: f32,
    aoi_max_entities: usize,
    map_id: String,
    map_name: String,
    collections: StdMutex<BTreeMap<u64, CollectionBook>>,
    next_conn_id: AtomicU64,
    log: Option<Arc<StdMutex<RollingLog>>>,
}

impl ServerContext {
    fn now_ms(&self) -> u64 {
        self.clock_override_ms.unwrap_or_else(now_ms)
    }

    fn is_large_mode(&self, players: usize) -> bool {
        players > self.delta_threshold
    }

    fn register_client(
        &self,
        player_id: u64,
        conn_id: u64,
        tx: mpsc::Sender<PushMessage>,
        baseline: SnapshotBaseline,
    ) {
        let mut clients = self.clients.lock().expect("clients lock");
        clients.insert(
            player_id,
            ClientEntry {
                conn_id,
                tx,
                baseline,
            },
        );
    }

    fn unregister_client(&self, player_id: u64, conn_id: u64) {
        let mut clients = self.clients.lock().expect("clients lock");
        let matches = clients
            .get(&player_id)
            .map(|entry| entry.conn_id == conn_id)
            .unwrap_or(false);
        if matches {
            clients.remove(&player_id);
        }
    }

    fn unlock_collection(&self, player_id: u64, entry: CollectionEntry) {
        let added = {
            let mut books = self.collections.lock().expect("collections lock");
            let book = books.entry(player_id).or_default();
            book.unlock(entry.clone()).unwrap_or(false)
        };
        if added {
            if let Some(ugc) = &self.ugc {
                let _ = ugc.unlock_collection(player_id, &entry);
            }
        }
    }

    fn unlock_map_collection(&self, player_id: u64) {
        self.unlock_collection(
            player_id,
            CollectionEntry {
                collection_type: "map".into(),
                target_id: self.map_id.clone(),
                label: self.map_name.clone(),
                source_ref: format!("join:{}", self.map_id),
                unlocked_at_ms: self.now_ms(),
            },
        );
    }

    fn unlock_festival_collection(&self, player_id: u64) {
        let now = self.now_ms();
        if let Some(festival) = self.festivals.active_at(now) {
            self.unlock_collection(
                player_id,
                CollectionEntry {
                    collection_type: "festival".into(),
                    target_id: festival.festival_id.clone(),
                    label: festival.name.clone(),
                    source_ref: format!("festival:{}", festival.festival_id),
                    unlocked_at_ms: now,
                },
            );
        }
    }

    fn unlock_recipe_collection(&self, player_id: u64, recipe: &Recipe) {
        self.unlock_collection(
            player_id,
            CollectionEntry {
                collection_type: "recipe".into(),
                target_id: recipe.id.clone(),
                label: recipe.name.clone(),
                source_ref: format!("cook:{}", recipe.id),
                unlocked_at_ms: self.now_ms(),
            },
        );
    }

    fn unlock_skin_collection(&self, player_id: u64, skin_id: &str, source_ref: &str) {
        let label = skin_def(skin_id)
            .map(|skin| skin.label.to_string())
            .unwrap_or_else(|| skin_id.to_string());
        self.unlock_collection(
            player_id,
            CollectionEntry {
                collection_type: "skin".into(),
                target_id: skin_id.to_string(),
                label,
                source_ref: source_ref.to_string(),
                unlocked_at_ms: self.now_ms(),
            },
        );
    }

    fn collection_state(&self, player_id: u64) -> CollectionState {
        // Hydrate persisted unlocks the first time this player asks.
        {
            let mut books = self.collections.lock().expect("collections lock");
            books.entry(player_id).or_insert_with(|| {
                let mut book = CollectionBook::new();
                if let Some(ugc) = &self.ugc {
                    if let Ok(entries) = ugc.list_collection(player_id) {
                        for entry in entries {
                            let _ = book.unlock(entry);
                        }
                    }
                }
                book
            });
        }
        self.unlock_map_collection(player_id);
        self.unlock_festival_collection(player_id);
        let entries = self
            .collections
            .lock()
            .expect("collections lock")
            .get(&player_id)
            .map(|book| book.entries())
            .unwrap_or_default();
        CollectionState {
            player_id,
            entries: entries
                .into_iter()
                .map(|entry| CollectionEntrySnapshot {
                    collection_type: entry.collection_type,
                    target_id: entry.target_id,
                    label: entry.label,
                    source_ref: entry.source_ref,
                    unlocked_at_ms: entry.unlocked_at_ms,
                })
                .collect(),
        }
    }
}

/// Handle to a running server. Calling [`Self::shutdown`] stops the accept and
/// simulation loops; dropping the handle signals shutdown as well.
pub struct RunningServer {
    pub addr: SocketAddr,
    pub admin_addr: Option<SocketAddr>,
    pub room_id: u64,
    pub metrics: Arc<ServerMetrics>,
    shutdown: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl RunningServer {
    /// Snapshot of server-side performance metrics accumulated so far.
    pub fn metrics_summary(&self) -> MetricsSummary {
        self.metrics.snapshot()
    }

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
    let admin_listener = match &config.admin_addr {
        Some(admin_addr) => Some(TcpListener::bind(admin_addr).await?),
        None => None,
    };
    let admin_addr = match &admin_listener {
        Some(listener) => Some(listener.local_addr()?),
        None => None,
    };
    let log = match &config.log_dir {
        Some(dir) => Some(Arc::new(StdMutex::new(RollingLog::open(
            dir,
            config.log_max_bytes,
        )?))),
        None => None,
    };

    let salt = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32);
    let mut sim = RoomSim::with_salt(config.room_id, config.map.clone(), config.max_players, salt);
    sim.reconnect_ticks = config.reconnect_ticks;
    let map_id = config.map.map_id.clone();
    let map_name = config.map.name.clone();
    let room = Arc::new(Mutex::new(sim));
    let (pushes, _) = broadcast::channel::<Arc<PushMessage>>(128);
    let (shutdown, _) = watch::channel(false);
    let tick_counter = Arc::new(AtomicU64::new(0));
    let metrics = Arc::new(ServerMetrics::default());

    let ctx = Arc::new(ServerContext {
        room: room.clone(),
        pushes: pushes.clone(),
        room_id: config.room_id,
        tick_counter: tick_counter.clone(),
        clients: StdMutex::new(BTreeMap::new()),
        metrics: metrics.clone(),
        festivals: config.festivals.clone(),
        ugc: config.ugc.clone(),
        clock_override_ms: config.clock_override_ms,
        snapshot_hz: config.snapshot_hz,
        tick_hz: config.tick_hz,
        max_players: config.max_players,
        large_room_snapshot_hz: config.large_room_snapshot_hz,
        delta_threshold: config.delta_snapshot_threshold,
        aoi_radius: config.aoi_radius,
        aoi_max_entities: config.aoi_max_entities,
        map_id,
        map_name,
        collections: StdMutex::new(BTreeMap::new()),
        next_conn_id: AtomicU64::new(1),
        log,
    });
    log_event(
        &ctx.log,
        ctx.now_ms(),
        "info",
        "server_start",
        json!({
            "addr": addr.to_string(),
            "admin_addr": admin_addr.map(|a| a.to_string()),
            "room_id": ctx.room_id,
            "map_id": ctx.map_id,
            "tick_hz": ctx.tick_hz,
            "snapshot_hz": ctx.snapshot_hz,
            "max_players": ctx.max_players,
            "ugc_enabled": ctx.ugc.is_some(),
        }),
    );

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
                            log_event(
                                &accept_ctx.log,
                                accept_ctx.now_ms(),
                                "error",
                                "accept_error",
                                json!({"error": err.to_string()}),
                            );
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
    });

    // Fixed simulation tick loop.
    let tick_duration = Duration::from_secs_f64(1.0 / config.tick_hz as f64);
    let tick_ctx = ctx.clone();
    let mut tick_shutdown = shutdown.subscribe();
    let tick_task = tokio::spawn(async move {
        let mut interval =
            tokio::time::interval_at(tokio::time::Instant::now() + tick_duration, tick_duration);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = tick_shutdown.changed() => break,
                _ = interval.tick() => {
                    let started = Instant::now();
                    let (tick, region_changes, players) = {
                        let mut room = tick_ctx.room.lock().await;
                        let _events = room.tick();
                        let festival_active = tick_ctx.festivals.active_at(tick_ctx.now_ms()).is_some();
                        room.set_festival_active(festival_active);
                        let tick = room.tick;
                        let changes = room.take_region_changes();
                        let players = room.players.len();
                        (tick, changes, players)
                    };
                    tick_ctx.tick_counter.store(tick, Ordering::Relaxed);
                    tick_ctx.metrics.record_tick(started.elapsed());
                    if should_sample_tick(tick) {
                        let summary = tick_ctx.metrics.snapshot();
                        log_event(
                            &tick_ctx.log,
                            tick_ctx.now_ms(),
                            "info",
                            "tick_sample",
                            json!({
                                "tick": tick,
                                "players": players,
                                "tick_p95_ms": summary.tick_p95_ms,
                                "tick_max_ms": summary.tick_max_ms,
                                "snapshots": summary.snapshots,
                                "snapshot_p95_bytes": summary.snapshot_p95_bytes,
                                "snapshot_max_bytes": summary.snapshot_max_bytes,
                            }),
                        );
                    }
                    for (player_id, region_id) in region_changes {
                        let payload = RegionState {
                            player_id,
                            region_id,
                            tick: tick as u32,
                        };
                        broadcast(
                            &tick_ctx,
                            msg_kind::REGION_STATE,
                            serde_json::to_value(payload).unwrap_or(Value::Null),
                        );
                    }
                }
            }
        }
    });

    // Snapshot loop: full at `snapshot_hz` for small rooms, AOI deltas at
    // `large_room_snapshot_hz` for large rooms.
    let snapshot_ctx = ctx.clone();
    let mut snapshot_shutdown = shutdown.subscribe();
    let snapshot_task = tokio::spawn(async move {
        enum Delivery {
            Small(Box<RoomSnapshot>),
            Large(Vec<(u64, DeltaSnapshot, usize, usize)>),
        }
        let mut next = tokio::time::Instant::now();
        loop {
            let players = snapshot_ctx.room.lock().await.players.len();
            let hz = if snapshot_ctx.is_large_mode(players) {
                snapshot_ctx.large_room_snapshot_hz
            } else {
                snapshot_ctx.snapshot_hz
            }
            .max(1);
            let period = Duration::from_secs_f64(1.0 / f64::from(hz));
            next += period;
            tokio::select! {
                _ = snapshot_shutdown.changed() => break,
                _ = tokio::time::sleep_until(next) => {}
            }
            let festival = festival_state(&snapshot_ctx.festivals, snapshot_ctx.now_ms());
            // Decide the snapshot mode under the room lock so a join that
            // crosses the threshold can never produce an oversized full snapshot.
            let delivery = {
                let room = snapshot_ctx.room.lock().await;
                if snapshot_ctx.is_large_mode(room.players.len()) {
                    let mut clients = snapshot_ctx.clients.lock().expect("clients lock");
                    let mut deliveries = Vec::new();
                    for (viewer_id, entry) in clients.iter_mut() {
                        let viewer_connected = room
                            .players
                            .get(viewer_id)
                            .map(|player| player.connected)
                            .unwrap_or(false);
                        if !viewer_connected {
                            continue;
                        }
                        let (delta, entities) = snapshot::build_delta(
                            &mut entry.baseline,
                            &room,
                            *viewer_id,
                            snapshot_ctx.aoi_radius,
                            snapshot_ctx.aoi_max_entities,
                            Some(festival.clone()),
                        );
                        let bytes = serde_json::to_string(&delta)
                            .map(|text| text.len())
                            .unwrap_or(0);
                        deliveries.push((*viewer_id, delta, bytes, entities));
                    }
                    Delivery::Large(deliveries)
                } else {
                    Delivery::Small(Box::new(room_snapshot_with(&room, Some(festival))))
                }
            };
            match delivery {
                Delivery::Large(deliveries) => {
                    for (viewer_id, delta, bytes, entities) in deliveries {
                        snapshot_ctx.metrics.record_snapshot(bytes, true, entities);
                        let payload = serde_json::to_value(&delta).unwrap_or(Value::Null);
                        let message = PushMessage::new(msg_kind::DELTA_SNAPSHOT, payload);
                        let outcome = {
                            let clients = snapshot_ctx.clients.lock().expect("clients lock");
                            clients
                                .get(&viewer_id)
                                .map(|entry| entry.tx.try_send(message))
                        };
                        match outcome {
                            Some(Ok(())) => {}
                            Some(Err(mpsc::error::TrySendError::Full(_))) => {
                                snapshot_ctx.metrics.record_dropped_snapshot();
                                if let Some(entry) = snapshot_ctx
                                    .clients
                                    .lock()
                                    .expect("clients lock")
                                    .get_mut(&viewer_id)
                                {
                                    entry.baseline.valid = false;
                                }
                            }
                            _ => {
                                snapshot_ctx
                                    .clients
                                    .lock()
                                    .expect("clients lock")
                                    .remove(&viewer_id);
                            }
                        }
                    }
                }
                Delivery::Small(snapshot) => {
                    let bytes = serde_json::to_string(&snapshot)
                        .map(|text| text.len())
                        .unwrap_or(0);
                    let entities = snapshot.players.len() + snapshot.ambient.len();
                    snapshot_ctx.metrics.record_snapshot(bytes, false, entities);
                    if let Ok(payload) = serde_json::to_value(&snapshot) {
                        let _ = snapshot_ctx
                            .pushes
                            .send(Arc::new(PushMessage::new(msg_kind::SNAPSHOT, payload)));
                    }
                }
            }
        }
    });

    let mut tasks = vec![accept_task, tick_task, snapshot_task];
    if let Some(listener) = admin_listener {
        tasks.push(admin::spawn_admin_task(
            listener,
            ctx.clone(),
            shutdown.subscribe(),
        ));
    }
    Ok(RunningServer {
        addr,
        admin_addr,
        room_id: config.room_id,
        metrics,
        shutdown,
        tasks,
    })
}

fn log_event(
    log: &Option<Arc<StdMutex<RollingLog>>>,
    now_ms: u64,
    level: &str,
    event: &str,
    fields: Value,
) {
    if let Some(log) = log {
        if let Ok(mut guard) = log.lock() {
            guard.write(now_ms, level, event, fields);
        }
    }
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

fn ugc_error(err: UgcError) -> (ErrorCode, String) {
    let code = match &err {
        UgcError::UnsupportedFormat(_) | UgcError::ContentMismatch(_) => {
            ErrorCode::UploadUnsupportedFormat
        }
        UgcError::TooLarge { .. } => ErrorCode::UploadTooLarge,
        UgcError::HashConflict(_) => ErrorCode::UploadHashConflict,
        UgcError::Empty | UgcError::InvalidField(_) | UgcError::InvalidState(_) => {
            ErrorCode::BadRequest
        }
        UgcError::NotFound(_) => ErrorCode::AssetNotFound,
        UgcError::NotApproved { .. } => ErrorCode::AssetNotApproved,
        UgcError::TakenDown(_) => ErrorCode::AssetTakenDown,
        UgcError::Storage(_) => ErrorCode::UploadStorageFailed,
    };
    (code, err.to_string())
}

fn asset_info(record: &AssetRecord) -> AssetInfo {
    AssetInfo {
        asset_id: record.asset_id.clone(),
        owner_id: record.owner_id,
        file_name: record.file_name.clone(),
        mime: record.mime.clone(),
        size_bytes: record.size_bytes,
        sha256: record.sha256.clone(),
        status: record.status.as_str().to_string(),
        license_statement: record.license_statement.clone(),
        version: record.version,
        review_note: record.review_note.clone(),
    }
}

fn report_error(err: UgcError) -> (ErrorCode, String) {
    let code = match &err {
        UgcError::InvalidField(_) => ErrorCode::InvalidInput,
        UgcError::NotFound(_) => ErrorCode::AssetNotFound,
        UgcError::Storage(_) => ErrorCode::UploadStorageFailed,
        _ => ErrorCode::BadRequest,
    };
    (code, err.to_string())
}

struct ConnectionState {
    conn_id: u64,
    out_tx: mpsc::Sender<PushMessage>,
    player_id: Option<u64>,
    session_token: Option<String>,
    hello_done: bool,
    last_seq: u64,
    started: Instant,
    input_bucket: TokenBucket,
    interact_bucket: TokenBucket,
    upload_bucket: TokenBucket,
    report_bucket: TokenBucket,
}

impl ConnectionState {
    fn new(conn_id: u64, out_tx: mpsc::Sender<PushMessage>) -> Self {
        Self {
            conn_id,
            out_tx,
            player_id: None,
            session_token: None,
            hello_done: false,
            last_seq: 0,
            started: Instant::now(),
            // Architecture budget: inputs 60/s, interactions 10/s.
            input_bucket: TokenBucket::new(60.0, 60.0),
            interact_bucket: TokenBucket::new(10.0, 10.0),
            // Uploads 3/10min, reports 5/min.
            upload_bucket: TokenBucket::new(3.0, 3.0 / 600.0),
            report_bucket: TokenBucket::new(5.0, 5.0 / 60.0),
        }
    }

    fn elapsed_secs(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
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

    let conn_id = ctx.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let mut conn = ConnectionState::new(conn_id, out_tx);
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
        {
            let mut room = ctx.room.lock().await;
            room.disconnect(player_id);
        }
        ctx.unregister_client(player_id, conn.conn_id);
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
                log_event(
                    &ctx.log,
                    ctx.now_ms(),
                    "error",
                    "join_rejected",
                    json!({"error_code": ErrorCode::RoomNotFound.label(), "room_id": request.room_id}),
                );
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
            let festival = festival_state(&ctx.festivals, ctx.now_ms());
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
                        let large = ctx.is_large_mode(room.players.len());
                        let snapshot = if large {
                            snapshot_for_viewer(
                                &room,
                                joined.player_id,
                                ctx.aoi_radius,
                                ctx.aoi_max_entities,
                                Some(festival),
                            )
                        } else {
                            room_snapshot_with(&room, Some(festival))
                        };
                        Ok((joined, state, snapshot, large))
                    }
                    Err(err) => Err(err),
                }
            };
            match result {
                Ok((joined, state, snapshot, large)) => {
                    conn.player_id = Some(joined.player_id);
                    conn.session_token = Some(joined.session_token.clone());
                    joined_gate.store(true, Ordering::Relaxed);
                    let baseline = if large {
                        SnapshotBaseline::from_full_snapshot(&snapshot)
                    } else {
                        SnapshotBaseline::default()
                    };
                    ctx.register_client(
                        joined.player_id,
                        conn.conn_id,
                        conn.out_tx.clone(),
                        baseline,
                    );
                    ctx.unlock_map_collection(joined.player_id);
                    ctx.unlock_festival_collection(joined.player_id);
                    let snapshot_entities = snapshot.players.len() + snapshot.ambient.len();
                    let response = JoinResponse {
                        player_id: joined.player_id,
                        session_token: joined.session_token,
                        room_id: ctx.room_id,
                        state,
                        snapshot,
                    };
                    let payload = serde_json::to_value(response).unwrap_or(Value::Null);
                    ctx.metrics.record_snapshot(
                        payload.to_string().len(),
                        large,
                        snapshot_entities,
                    );
                    conn.send(msg_kind::JOIN_OK, payload).await;
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "info",
                        "join",
                        json!({"player_id": joined.player_id, "large_mode": large}),
                    );
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "error",
                        "join_rejected",
                        json!({"error_code": code.label(), "message": message}),
                    );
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
            let festival = festival_state(&ctx.festivals, ctx.now_ms());
            let result = {
                let mut room = ctx.room.lock().await;
                match room.reconnect(
                    request.player_id,
                    &request.session_token,
                    request.last_ack_tick,
                ) {
                    Ok(resumed) => {
                        let state = room_state_view(&room);
                        let large = ctx.is_large_mode(room.players.len());
                        let snapshot = if large {
                            snapshot_for_viewer(
                                &room,
                                resumed.player_id,
                                ctx.aoi_radius,
                                ctx.aoi_max_entities,
                                Some(festival),
                            )
                        } else {
                            room_snapshot_with(&room, Some(festival))
                        };
                        Ok((resumed, state, snapshot, large))
                    }
                    Err(err) => Err(err),
                }
            };
            match result {
                Ok((resumed, state, snapshot, large)) => {
                    conn.player_id = Some(resumed.player_id);
                    conn.session_token = Some(resumed.session_token.clone());
                    joined_gate.store(true, Ordering::Relaxed);
                    let baseline = if large {
                        SnapshotBaseline::from_full_snapshot(&snapshot)
                    } else {
                        SnapshotBaseline::default()
                    };
                    ctx.register_client(
                        resumed.player_id,
                        conn.conn_id,
                        conn.out_tx.clone(),
                        baseline,
                    );
                    let snapshot_entities = snapshot.players.len() + snapshot.ambient.len();
                    let response = SessionResumed {
                        player_id: resumed.player_id,
                        session_token: resumed.session_token,
                        last_ack_tick: resumed.last_ack_tick,
                        state,
                        snapshot,
                    };
                    let payload = serde_json::to_value(response).unwrap_or(Value::Null);
                    ctx.metrics.record_snapshot(
                        payload.to_string().len(),
                        large,
                        snapshot_entities,
                    );
                    conn.send(msg_kind::SESSION_RESUMED, payload).await;
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "info",
                        "reconnect",
                        json!({
                            "player_id": resumed.player_id,
                            "last_ack_tick": resumed.last_ack_tick,
                            "large_mode": large,
                        }),
                    );
                }
                Err(err) => {
                    let (code, message) = error_for_room(&err);
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "error",
                        "reconnect_rejected",
                        json!({"error_code": code.label(), "message": message}),
                    );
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
            if !conn.input_bucket.try_consume(conn.elapsed_secs(), 1.0) {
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
            if !conn.interact_bucket.try_consume(conn.elapsed_secs(), 1.0) {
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
                    Ok(outcome) => Ok((outcome, tick, room.last_recipe.clone())),
                    Err(err) => Err((err, tick)),
                }
            };
            match outcome {
                Ok((outcome, tick, last_recipe)) => {
                    if matches!(
                        outcome.event,
                        GameEvent::DishPlated { .. } | GameEvent::DishServed { .. }
                    ) {
                        if let Some(recipe) = &last_recipe {
                            ctx.unlock_recipe_collection(player_id, recipe);
                        }
                    }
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
                    match event.kind.as_str() {
                        "open" => {
                            ctx.unlock_skin_collection(player_id, "chef_jade", "banquet:open")
                        }
                        "celebrate" => {
                            ctx.unlock_skin_collection(player_id, "chef_gold", "banquet:celebrate")
                        }
                        _ => {}
                    }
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
        msg_kind::FESTIVAL_QUERY => {
            if serde_json::from_value::<FestivalQuery>(envelope.payload).is_err() {
                conn.send_error(ErrorCode::BadRequest, "bad festival_query")
                    .await;
                return;
            }
            let state = festival_state(&ctx.festivals, ctx.now_ms());
            conn.send(
                msg_kind::FESTIVAL_STATE,
                serde_json::to_value(state).unwrap_or(Value::Null),
            )
            .await;
        }
        msg_kind::QUALITY_REPORT => {
            let report: QualityReport = match serde_json::from_value(envelope.payload) {
                Ok(report) => report,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad quality_report: {err}"))
                        .await;
                    return;
                }
            };
            if !QUALITY_LEVELS.contains(&report.level.as_str()) {
                conn.send_error(
                    ErrorCode::InvalidInput,
                    format!("unknown quality level `{}`", report.level),
                )
                .await;
                return;
            }
            let players = ctx.room.lock().await.players.len();
            let advice = quality_advice(
                &report.level,
                &report.platform,
                players,
                ctx.delta_threshold,
                ctx.snapshot_hz,
                ctx.large_room_snapshot_hz,
            );
            conn.send(
                msg_kind::QUALITY_ADVICE,
                serde_json::to_value(advice).unwrap_or(Value::Null),
            )
            .await;
        }
        msg_kind::COLLECTION_QUERY => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            if serde_json::from_value::<CollectionQuery>(envelope.payload).is_err() {
                conn.send_error(ErrorCode::BadRequest, "bad collection_query")
                    .await;
                return;
            }
            let state = ctx.collection_state(player_id);
            conn.send(
                msg_kind::COLLECTION_STATE,
                serde_json::to_value(state).unwrap_or(Value::Null),
            )
            .await;
        }
        msg_kind::ASSET_UPLOAD => {
            let Some(player_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            if !conn.upload_bucket.try_consume(conn.elapsed_secs(), 1.0) {
                log_event(
                    &ctx.log,
                    ctx.now_ms(),
                    "error",
                    "upload_rate_limited",
                    json!({"player_id": player_id}),
                );
                conn.send_error(
                    ErrorCode::UploadRateLimited,
                    "upload rate exceeded (3 per 10 minutes)",
                )
                .await;
                return;
            }
            let request: AssetUploadRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad asset_upload: {err}"))
                        .await;
                    return;
                }
            };
            let data = match hex::decode(&request.data_hex) {
                Ok(data) => data,
                Err(err) => {
                    conn.send_error(
                        ErrorCode::UploadUnsupportedFormat,
                        format!("data_hex is not valid hex: {err}"),
                    )
                    .await;
                    return;
                }
            };
            if data.len() > MAX_UPLOAD_BYTES {
                conn.send_error(
                    ErrorCode::UploadTooLarge,
                    format!("asset is {} bytes (max {MAX_UPLOAD_BYTES})", data.len()),
                )
                .await;
                return;
            }
            let Some(ugc) = &ctx.ugc else {
                conn.send_error(
                    ErrorCode::UploadStorageFailed,
                    "ugc store is not configured",
                )
                .await;
                return;
            };
            match ugc.submit_and_scan(
                player_id,
                &request.file_name,
                &request.mime,
                &data,
                &request.license_statement,
                ctx.now_ms(),
            ) {
                Ok(outcome) => {
                    let status = AssetUploadStatus {
                        asset_id: outcome.asset.asset_id,
                        task_id: outcome.task_id,
                        status: outcome.asset.status.as_str().to_string(),
                        sha256: outcome.asset.sha256,
                        size_bytes: outcome.asset.size_bytes,
                        review_note: outcome.asset.review_note,
                    };
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "info",
                        "asset_upload",
                        json!({
                            "player_id": player_id,
                            "asset_id": status.asset_id,
                            "status": status.status,
                            "size_bytes": status.size_bytes,
                        }),
                    );
                    conn.send(
                        msg_kind::ASSET_UPLOAD_STATUS,
                        serde_json::to_value(status).unwrap_or(Value::Null),
                    )
                    .await;
                }
                Err(err) => {
                    let (code, message) = ugc_error(err);
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "error",
                        "asset_upload_rejected",
                        json!({
                            "player_id": player_id,
                            "file_name": request.file_name,
                            "error_code": code.label(),
                            "message": message,
                        }),
                    );
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::ASSET_QUERY => {
            let request: AssetQueryRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad asset_query: {err}"))
                        .await;
                    return;
                }
            };
            let Some(ugc) = &ctx.ugc else {
                conn.send_error(
                    ErrorCode::UploadStorageFailed,
                    "ugc store is not configured",
                )
                .await;
                return;
            };
            match ugc.get(&request.asset_id) {
                Ok(Some(record)) => {
                    let status = AssetReviewStatus {
                        asset: asset_info(&record),
                    };
                    conn.send(
                        msg_kind::ASSET_REVIEW_STATUS,
                        serde_json::to_value(status).unwrap_or(Value::Null),
                    )
                    .await;
                }
                Ok(None) => {
                    conn.send_error(
                        ErrorCode::AssetNotFound,
                        format!("asset `{}` not found", request.asset_id),
                    )
                    .await;
                }
                Err(err) => {
                    let (code, message) = ugc_error(err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::ASSET_MANIFEST => {
            let request: AssetManifestRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad asset_manifest: {err}"))
                        .await;
                    return;
                }
            };
            let _ = request;
            let Some(ugc) = &ctx.ugc else {
                conn.send_error(
                    ErrorCode::UploadStorageFailed,
                    "ugc store is not configured",
                )
                .await;
                return;
            };
            match ugc.manifest() {
                Ok(records) => {
                    let assets: Vec<ApprovedAsset> = records
                        .into_iter()
                        .map(|record| ApprovedAsset {
                            asset_id: record.asset_id,
                            owner_id: record.owner_id,
                            file_name: record.file_name,
                            mime: record.mime,
                            size_bytes: record.size_bytes,
                            sha256: record.sha256,
                            version: record.version,
                        })
                        .collect();
                    let manifest = AssetManifest {
                        manifest_version: 1,
                        server_time_ms: ctx.now_ms(),
                        assets,
                    };
                    conn.send(
                        msg_kind::ASSET_MANIFEST,
                        serde_json::to_value(manifest).unwrap_or(Value::Null),
                    )
                    .await;
                }
                Err(err) => {
                    let (code, message) = ugc_error(err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::ASSET_FETCH => {
            let request: AssetFetchRequest = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad asset_fetch: {err}"))
                        .await;
                    return;
                }
            };
            let Some(ugc) = &ctx.ugc else {
                conn.send_error(
                    ErrorCode::UploadStorageFailed,
                    "ugc store is not configured",
                )
                .await;
                return;
            };
            match ugc.fetch_approved(&request.asset_id) {
                Ok((record, data)) => {
                    let result = AssetFetchResult {
                        asset_id: record.asset_id,
                        mime: record.mime,
                        sha256: record.sha256,
                        size_bytes: record.size_bytes,
                        data_hex: hex::encode(data),
                    };
                    conn.send(
                        msg_kind::ASSET_FETCH_RESULT,
                        serde_json::to_value(result).unwrap_or(Value::Null),
                    )
                    .await;
                }
                Err(err) => {
                    let (code, message) = ugc_error(err);
                    conn.send_error(code, message).await;
                }
            }
        }
        msg_kind::REPORT_SUBMIT => {
            let Some(reporter_id) = conn.player_id else {
                conn.send_error(ErrorCode::NotInRoom, "join or reconnect first")
                    .await;
                return;
            };
            if !conn.report_bucket.try_consume(conn.elapsed_secs(), 1.0) {
                log_event(
                    &ctx.log,
                    ctx.now_ms(),
                    "error",
                    "report_rate_limited",
                    json!({"player_id": reporter_id}),
                );
                conn.send_error(ErrorCode::ReportRateLimited, "report rate exceeded (5/min)")
                    .await;
                return;
            }
            let request: ReportSubmit = match serde_json::from_value(envelope.payload) {
                Ok(request) => request,
                Err(err) => {
                    conn.send_error(ErrorCode::BadRequest, format!("bad report_submit: {err}"))
                        .await;
                    return;
                }
            };
            let Some(ugc) = &ctx.ugc else {
                conn.send_error(
                    ErrorCode::UploadStorageFailed,
                    "ugc store is not configured",
                )
                .await;
                return;
            };
            let tick = ctx.tick_counter.load(Ordering::Relaxed) as u32;
            match ugc.report(
                reporter_id,
                &request.target_type,
                &request.target_id,
                &request.reason,
                &request.details,
                ctx.now_ms(),
            ) {
                Ok(report) => {
                    let receipt = ReportReceipt {
                        request_id: request.request_id,
                        report_id: report.report_id,
                        status: report.status,
                        tick,
                    };
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "info",
                        "report_submit",
                        json!({
                            "player_id": reporter_id,
                            "report_id": receipt.report_id,
                            "target_type": request.target_type,
                            "reason": request.reason,
                        }),
                    );
                    conn.send(
                        msg_kind::REPORT_RECEIPT,
                        serde_json::to_value(receipt).unwrap_or(Value::Null),
                    )
                    .await;
                }
                Err(err) => {
                    let (code, message) = report_error(err);
                    log_event(
                        &ctx.log,
                        ctx.now_ms(),
                        "error",
                        "report_rejected",
                        json!({"player_id": reporter_id, "error_code": code.label(), "message": message}),
                    );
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
                server_time_ms: ctx.now_ms(),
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

/// Small helper used by tooling/demos: server-side description of the room.
pub fn describe_server_state(room: &RoomSim) -> Value {
    json!({
        "room": room_state_view(room),
        "players": room.players.len(),
        "connected": room.players.values().filter(|p| p.connected).count(),
        "ambient_npcs": room.ambient.len(),
        "skin": skin_def("chef_white").map(|skin| skin.label),
        "theme": theme_def(&room.theme_id).map(|theme| theme.label),
        "tick": room.tick,
        "snapshot_players": room_snapshot(room).players.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kitchen() -> MapDefinition {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        MapDefinition::load(root.join("maps/basic_kitchen.json")).unwrap()
    }

    fn hall() -> MapDefinition {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        MapDefinition::load(root.join("maps/banquet_hall.json")).unwrap()
    }

    #[test]
    fn config_validation_rejects_bad_rates_and_sizes() {
        let mut config = ServerConfig::new(kitchen());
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
        config.max_players = 100;
        config.validate().unwrap();
        config.large_room_snapshot_hz = 0;
        assert!(config.validate().is_err());
        config.large_room_snapshot_hz = 15;
        config.aoi_radius = 0.0;
        assert!(config.validate().is_err());
        config.aoi_radius = DEFAULT_AOI_RADIUS;
        config.aoi_max_entities = 0;
        assert!(config.validate().is_err());
        config.aoi_max_entities = DEFAULT_AOI_MAX_ENTITIES;
        config.validate().unwrap();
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
        assert_eq!(
            ugc_error(UgcError::UnsupportedFormat("image/svg+xml".into())).0,
            ErrorCode::UploadUnsupportedFormat
        );
        assert_eq!(
            ugc_error(UgcError::TooLarge { size: 1, max: 0 }).0,
            ErrorCode::UploadTooLarge
        );
        assert_eq!(
            ugc_error(UgcError::HashConflict("asset:x".into())).0,
            ErrorCode::UploadHashConflict
        );
        assert_eq!(
            ugc_error(UgcError::NotApproved {
                asset: "a".into(),
                status: "pending_review".into()
            })
            .0,
            ErrorCode::AssetNotApproved
        );
        assert_eq!(
            ugc_error(UgcError::TakenDown("a".into())).0,
            ErrorCode::AssetTakenDown
        );
    }

    #[test]
    fn festival_state_and_describe_use_server_clock_and_zoned_map() {
        let catalog = FestivalCatalog::official();
        let state = festival_state(&catalog, 1_798_099_200_000);
        assert_eq!(
            state.active.as_ref().unwrap().festival_id,
            "winter_solstice"
        );
        assert_eq!(state.upcoming.len(), 3);

        let room = RoomSim::new(1, hall(), 100);
        let description = describe_server_state(&room);
        assert_eq!(description["ambient_npcs"], 48);
        assert_eq!(description["room"]["map_id"], "banquet_hall");
        assert_eq!(
            description["room"]["available_regions"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
    }
}
