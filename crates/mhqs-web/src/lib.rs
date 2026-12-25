// SPDX-License-Identifier: Apache-2.0
//! wasm-facing demo binding for the browser (M4).
//!
//! A tiny JSON command bridge over `mhqs-game` with no external JS toolchain
//! (no wasm-bindgen): JS writes a UTF-8 command into [`mhqs_input_ptr`] and
//! calls [`mhqs_call`], then reads the response from [`mhqs_output_ptr`] /
//! [`mhqs_output_len`]. Everything runs in pure logic crates (no file system,
//! no wall-clock dependency, no database), so the same code is unit-tested
//! natively.

use std::cell::RefCell;

use mhqs_game::{
    skin_def, theme_def, CollectionBook, CollectionEntry, FestivalCatalog, GameEvent,
    IngredientKind, MoveInput, RoomSim, RoomView, MAX_ROOM_PLAYERS,
};
use mhqs_scene::MapDefinition;
use serde_json::{json, Value};

const BANQUET_HALL_JSON: &str = include_str!("../../../maps/banquet_hall.json");
const BASIC_KITCHEN_JSON: &str = include_str!("../../../maps/basic_kitchen.json");
const DEMO_NOW_MS: u64 = 1_798_099_200_000;
pub const MAX_COMMAND_BYTES: usize = 4096;
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const TICK_MS: f32 = 1000.0 / 30.0;

thread_local! {
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static APP: RefCell<WebApp> = RefCell::new(WebApp::new());
}

/// Buffer capacity JS may fill before calling [`mhqs_call`].
#[no_mangle]
pub extern "C" fn mhqs_input_capacity() -> u32 {
    MAX_COMMAND_BYTES as u32
}

/// Pointer to the thread-local command scratch buffer.
#[no_mangle]
pub extern "C" fn mhqs_input_ptr() -> *const u8 {
    INPUT.with(|cell| {
        let mut buffer = cell.borrow_mut();
        if buffer.len() != MAX_COMMAND_BYTES {
            buffer.resize(MAX_COMMAND_BYTES, 0);
        }
        buffer.as_ptr()
    })
}

/// Execute `len` bytes from the input buffer and return the response length.
#[no_mangle]
pub extern "C" fn mhqs_call(len: u32) -> u32 {
    let command = INPUT.with(|cell| {
        let buffer = cell.borrow();
        let end = (len as usize).min(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    });
    let response = APP.with(|app| app.borrow_mut().handle_str(&command));
    let bytes = response.into_bytes();
    let bytes = if bytes.len() > MAX_RESPONSE_BYTES {
        br#"{"ok":false,"error":"response too large"}"#.to_vec()
    } else {
        bytes
    };
    OUTPUT.with(|cell| {
        let mut output = cell.borrow_mut();
        *output = bytes;
        output.len() as u32
    })
}

/// Pointer to the response bytes produced by the last [`mhqs_call`].
#[no_mangle]
pub extern "C" fn mhqs_output_ptr() -> *const u8 {
    OUTPUT.with(|cell| cell.borrow().as_ptr())
}

/// Length of the response produced by the last [`mhqs_call`].
#[no_mangle]
pub extern "C" fn mhqs_output_len() -> u32 {
    OUTPUT.with(|cell| cell.borrow().len() as u32)
}

/// ABI/version probe so the page can detect a stale wasm file.
#[no_mangle]
pub extern "C" fn mhqs_abi_version() -> u32 {
    4
}

/// Native helper used by tests and by the JS bridge: run one JSON command.
pub fn handle_command(command: &str) -> String {
    APP.with(|app| app.borrow_mut().handle_str(command))
}

struct Bot {
    player_id: u64,
    phase: f32,
}

struct WebApp {
    room: RoomSim,
    catalog: FestivalCatalog,
    now_ms: u64,
    local_player_id: u64,
    bots: Vec<Bot>,
    sequence: u64,
    accumulator_ms: f32,
    collection: CollectionBook,
    last_event: Option<(String, String)>,
    festival_active: bool,
}

impl Default for WebApp {
    fn default() -> Self {
        Self::new()
    }
}

fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

impl WebApp {
    fn new() -> Self {
        let map: MapDefinition =
            serde_json::from_str(BANQUET_HALL_JSON).expect("embedded banquet_hall map is valid");
        let room = RoomSim::new(1, map, MAX_ROOM_PLAYERS);
        Self {
            room,
            catalog: FestivalCatalog::official(),
            now_ms: DEMO_NOW_MS,
            local_player_id: 0,
            bots: Vec::new(),
            sequence: 0,
            accumulator_ms: 0.0,
            collection: CollectionBook::new(),
            last_event: None,
            festival_active: false,
        }
    }

    fn handle_str(&mut self, command: &str) -> String {
        let response = match serde_json::from_str::<Value>(command) {
            Ok(value) => self.handle(&value),
            Err(err) => json!({"ok": false, "error": format!("invalid command JSON: {err}")}),
        };
        serde_json::to_string(&response)
            .unwrap_or_else(|_| r#"{"ok":false,"error":"failed to encode response"}"#.to_string())
    }

    fn handle(&mut self, command: &Value) -> Value {
        let name = command.get("cmd").and_then(Value::as_str).unwrap_or("");
        match name {
            "new" => self.cmd_new(command),
            "advance" => self.cmd_advance(command),
            "move" => self.cmd_move(command),
            "select" => self.cmd_select(command),
            "interact" => self.cmd_interact(command),
            "banquet" => self.cmd_banquet(command),
            "theme" => self.cmd_theme(command),
            "view" => self.cmd_view(command),
            "skin" => self.cmd_skin(command),
            "festival" => self.cmd_festival(command),
            "collection" => self.cmd_collection(),
            "state" => self.cmd_state(),
            "simulate_scale" => self.cmd_simulate_scale(command),
            other => json!({"ok": false, "error": format!("unknown command `{other}`")}),
        }
    }

    fn cmd_new(&mut self, command: &Value) -> Value {
        let map_key = command
            .get("map")
            .and_then(Value::as_str)
            .unwrap_or("banquet_hall");
        let map_json = if map_key == "basic_kitchen" {
            BASIC_KITCHEN_JSON
        } else {
            BANQUET_HALL_JSON
        };
        let map: MapDefinition = match serde_json::from_str(map_json) {
            Ok(map) => map,
            Err(err) => {
                return json!({"ok": false, "error": format!("embedded map invalid: {err}")})
            }
        };
        let max_players = command
            .get("max_players")
            .and_then(Value::as_u64)
            .unwrap_or(MAX_ROOM_PLAYERS as u64)
            .clamp(2, MAX_ROOM_PLAYERS as u64) as usize;
        self.room = RoomSim::new(1, map, max_players);
        self.now_ms = command
            .get("now_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEMO_NOW_MS);
        self.bots.clear();
        self.sequence = 0;
        self.accumulator_ms = 0.0;
        self.collection = CollectionBook::new();
        self.last_event = None;
        self.festival_active = false;
        let joined = match self.room.add_player("你", None, Some("chef_white"), None) {
            Ok(joined) => joined,
            Err(err) => return json!({"ok": false, "error": err.to_string()}),
        };
        self.local_player_id = joined.player_id;
        self.unlock_map();
        self.sync_festival();
        let bot_count = command
            .get("bots")
            .and_then(Value::as_u64)
            .unwrap_or(8)
            .min((max_players - 1) as u64) as usize;
        self.spawn_bots(bot_count);
        let mut response = self.cmd_state();
        if let Some(object) = response.as_object_mut() {
            object.insert("geometry".into(), self.geometry_json());
        }
        response
    }

    fn spawn_bots(&mut self, count: usize) {
        let room_left = self
            .room
            .max_players
            .saturating_sub(self.room.players.len());
        for index in 0..count.min(room_left) {
            let name = format!("食客{}", index + 1);
            if let Ok(joined) = self.room.add_player(&name, None, None, None) {
                self.bots.push(Bot {
                    player_id: joined.player_id,
                    phase: index as f32 * 0.73,
                });
            }
        }
    }

    fn geometry_json(&self) -> Value {
        let map = &self.room.map;
        json!({
            "map_id": map.map_id,
            "name": map.name,
            "room": {"min": map.room.min, "max": map.room.max},
            "regions": map.regions.iter().map(|region| json!({
                "id": region.id,
                "kind": region.kind,
                "min": region.min,
                "max": region.max,
            })).collect::<Vec<_>>(),
            "workstations": map.workstations.iter().map(|station| json!({
                "id": station.id,
                "kind": station.kind,
                "x": station.position[0],
                "z": station.position[2],
            })).collect::<Vec<_>>(),
            "tables": map.banquet_tables.iter().map(|table| json!({
                "id": table.id,
                "x": table.position[0],
                "z": table.position[2],
                "seats": table.seats.iter().map(|seat| json!({
                    "x": seat.position[0],
                    "z": seat.position[2],
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "props": map.props.iter().map(|prop| json!({
                "kind": prop.kind,
                "x": prop.position[0],
                "y": prop.position[1],
                "z": prop.position[2],
            })).collect::<Vec<_>>(),
        })
    }

    fn unlock_map(&mut self) {
        let _ = self.collection.unlock(CollectionEntry {
            collection_type: "map".into(),
            target_id: self.room.map.map_id.clone(),
            label: self.room.map.name.clone(),
            source_ref: format!("join:{}", self.room.map.map_id),
            unlocked_at_ms: self.now_ms,
        });
    }

    fn sync_festival(&mut self) {
        let active = self.catalog.active_at(self.now_ms).is_some();
        if active != self.festival_active || active {
            self.room.set_festival_active(active);
        }
        self.festival_active = active;
        if let Some(festival) = self.catalog.active_at(self.now_ms) {
            let _ = self.collection.unlock(CollectionEntry {
                collection_type: "festival".into(),
                target_id: festival.festival_id.clone(),
                label: festival.name.clone(),
                source_ref: format!("festival:{}", festival.festival_id),
                unlocked_at_ms: self.now_ms,
            });
        }
    }

    fn unlock_skill_skin(&mut self, skin_id: &str, source_ref: &str) {
        let label = skin_def(skin_id)
            .map(|skin| skin.label.to_string())
            .unwrap_or_else(|| skin_id.to_string());
        let _ = self.collection.unlock(CollectionEntry {
            collection_type: "skin".into(),
            target_id: skin_id.to_string(),
            label,
            source_ref: source_ref.to_string(),
            unlocked_at_ms: self.now_ms,
        });
    }

    fn step_once(&mut self) {
        self.room.tick();
        let active = self.catalog.active_at(self.now_ms).is_some();
        if active != self.festival_active {
            self.room.set_festival_active(active);
            self.festival_active = active;
        }
        let tick = self.room.tick;
        let bot_inputs: Vec<(u64, MoveInput)> = self
            .bots
            .iter()
            .filter(|bot| (tick + bot.player_id).is_multiple_of(3))
            .map(|bot| {
                let angle = bot.phase + tick as f32 * 0.012;
                let input = MoveInput {
                    seq: tick + 1,
                    move_x: angle.sin() * 0.35,
                    move_y: 1.0,
                    yaw: angle.cos() * std::f32::consts::PI,
                    client_tick: tick,
                };
                (bot.player_id, input)
            })
            .collect();
        for (player_id, input) in bot_inputs {
            let _ = self.room.apply_input(player_id, input);
        }
    }

    fn cmd_advance(&mut self, command: &Value) -> Value {
        let ms = command
            .get("ms")
            .and_then(Value::as_f64)
            .unwrap_or(16.0)
            .clamp(0.0, 500.0) as f32;
        if let Some(now) = command.get("now_ms").and_then(Value::as_u64) {
            if now != self.now_ms {
                self.now_ms = now;
                self.sync_festival();
            }
        }
        self.accumulator_ms += ms;
        let mut ticks = 0;
        while self.accumulator_ms >= TICK_MS && ticks < 15 {
            self.accumulator_ms -= TICK_MS;
            self.step_once();
            ticks += 1;
        }
        let mut response = self.cmd_state();
        if let Some(object) = response.as_object_mut() {
            object.insert("ticks_ran".into(), json!(ticks));
        }
        response
    }

    fn cmd_move(&mut self, command: &Value) -> Value {
        let move_x = command.get("move_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let move_y = command.get("move_y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let yaw = command.get("yaw").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        self.sequence += 1;
        match self.room.apply_input(
            self.local_player_id,
            MoveInput {
                seq: self.sequence,
                move_x: move_x.clamp(-1.0, 1.0),
                move_y: move_y.clamp(-1.0, 1.0),
                yaw,
                client_tick: self.room.tick,
            },
        ) {
            Ok(()) => self.cmd_state(),
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        }
    }

    fn cmd_select(&mut self, command: &Value) -> Value {
        let Some(kind) = command
            .get("ingredient")
            .and_then(Value::as_str)
            .and_then(IngredientKind::parse)
        else {
            return json!({"ok": false, "error": "unknown ingredient"});
        };
        match self.room.select_ingredient(self.local_player_id, kind) {
            Ok(()) => self.cmd_state(),
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        }
    }

    fn cmd_interact(&mut self, command: &Value) -> Value {
        let point = command.get("point_id").and_then(Value::as_str);
        match self.room.apply_interact(self.local_player_id, point, None) {
            Ok(outcome) => {
                let kind = match &outcome.event {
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
                };
                let message = outcome.event.message();
                self.last_event = Some((kind.to_string(), message.clone()));
                if matches!(
                    outcome.event,
                    GameEvent::DishPlated { .. } | GameEvent::DishServed { .. }
                ) {
                    if let Some(recipe) = &self.room.last_recipe {
                        let _ = self.collection.unlock(CollectionEntry {
                            collection_type: "recipe".into(),
                            target_id: recipe.id.clone(),
                            label: recipe.name.clone(),
                            source_ref: format!("cook:{}", recipe.id),
                            unlocked_at_ms: self.now_ms,
                        });
                    }
                }
                let mut response = self.cmd_state();
                if let Some(object) = response.as_object_mut() {
                    object.insert("event_kind".into(), json!(kind));
                    object.insert("event_message".into(), json!(message));
                }
                response
            }
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        }
    }

    fn cmd_banquet(&mut self, command: &Value) -> Value {
        let kind = command
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("open");
        let table = command.get("table_id").and_then(Value::as_str);
        match self.room.request_banquet(self.local_player_id, kind, table) {
            Ok(event) => {
                self.last_event = Some((event.kind.clone(), event.message.clone()));
                match event.kind.as_str() {
                    "open" => self.unlock_skill_skin("chef_jade", "banquet:open"),
                    "celebrate" => self.unlock_skill_skin("chef_gold", "banquet:celebrate"),
                    _ => {}
                }
                self.cmd_state()
            }
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        }
    }

    fn cmd_theme(&mut self, command: &Value) -> Value {
        let Some(theme) = command.get("theme").and_then(Value::as_str) else {
            return json!({"ok": false, "error": "missing theme"});
        };
        match self.room.select_theme(self.local_player_id, theme) {
            Ok(()) => self.cmd_state(),
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        }
    }

    fn cmd_view(&mut self, command: &Value) -> Value {
        let Some(view) = command
            .get("view")
            .and_then(Value::as_str)
            .and_then(RoomView::parse)
        else {
            return json!({"ok": false, "error": "unknown view"});
        };
        match self.room.set_view(self.local_player_id, view) {
            Ok(()) => self.cmd_state(),
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        }
    }

    fn cmd_skin(&mut self, command: &Value) -> Value {
        let Some(skin) = command.get("skin").and_then(Value::as_str) else {
            return json!({"ok": false, "error": "missing skin"});
        };
        match self.room.select_skin(self.local_player_id, skin) {
            Ok(()) => self.cmd_state(),
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        }
    }

    fn cmd_festival(&mut self, command: &Value) -> Value {
        if let Some(now) = command.get("now_ms").and_then(Value::as_u64) {
            self.now_ms = now;
        }
        self.sync_festival();
        let state = self.festival_json();
        let mut response = self.cmd_state();
        if let Some(object) = response.as_object_mut() {
            object.insert("festival_state".into(), state);
        }
        response
    }

    fn cmd_collection(&mut self) -> Value {
        let entries: Vec<Value> = self
            .collection
            .entries()
            .into_iter()
            .map(|entry| {
                json!({
                    "collection_type": entry.collection_type,
                    "target_id": entry.target_id,
                    "label": entry.label,
                    "source_ref": entry.source_ref,
                    "unlocked_at_ms": entry.unlocked_at_ms,
                })
            })
            .collect();
        json!({"ok": true, "entries": entries})
    }

    fn festival_json(&self) -> Value {
        let active = self.catalog.active_at(self.now_ms).map(|festival| {
            json!({
                "festival_id": festival.festival_id,
                "name": festival.name,
                "theme_color": festival.theme_color,
                "asset_pack": festival.asset_pack,
                "decorations": festival.decorations,
                "ui_theme": festival.ui_theme,
                "bgm_ref": festival.bgm_ref,
                "map_overlay": festival.map_overlay,
                "starts_at_ms": festival.starts_at_ms,
                "ends_at_ms": festival.ends_at_ms,
            })
        });
        let upcoming: Vec<Value> = self
            .catalog
            .upcoming_at(self.now_ms, mhqs_game::MAX_UPCOMING_FESTIVALS)
            .into_iter()
            .map(|festival| {
                json!({
                    "festival_id": festival.festival_id,
                    "name": festival.name,
                    "starts_at_ms": festival.starts_at_ms,
                })
            })
            .collect();
        json!({
            "server_time_ms": self.now_ms,
            "active": active,
            "upcoming": upcoming,
        })
    }

    fn cmd_state(&self) -> Value {
        let map_id = self.room.map.map_id.clone();
        let theme = theme_def(&self.room.theme_id);
        let players: Vec<Value> = self
            .room
            .players
            .values()
            .map(|player| {
                json!({
                    "id": player.id,
                    "name": player.name,
                    "connected": player.connected,
                    "x": round2(player.position.x),
                    "z": round2(player.position.z),
                    "yaw": round2(player.yaw),
                    "skin": player.skin,
                    "region": self.room.map.region_id_at_or_default(player.position),
                    "carried": player.carried.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
                    "selected_ingredient": player.selected_ingredient.as_str(),
                    "carried_dish": player.carried_dish.as_ref().map(|d| d.recipe.name.clone()),
                    "seated": player.seated,
                })
            })
            .collect();
        let stations: Vec<Value> = self
            .room
            .stations
            .iter()
            .map(|(id, state)| crate::station_json(id, state))
            .collect();
        let table_dishes: Vec<Value> = self
            .room
            .table_dishes
            .iter()
            .map(|(table_id, dish)| {
                json!({
                    "table_id": table_id,
                    "dish_name": dish.recipe.name,
                    "description": dish.recipe.description,
                })
            })
            .collect();
        let ambient: Vec<Value> = self
            .room
            .ambient
            .npcs
            .iter()
            .map(|npc| {
                json!({
                    "id": npc.id,
                    "kind": npc.kind,
                    "region_id": npc.region_id(&self.room.map),
                    "x": round2(npc.position.x),
                    "z": round2(npc.position.z),
                    "yaw": round2(npc.yaw),
                    "state": npc.state.as_str(),
                })
            })
            .collect();
        let last_event = match &self.last_event {
            Some((kind, message)) => json!({"kind": kind, "message": message}),
            None => Value::Null,
        };
        json!({
            "ok": true,
            "tick": self.room.tick,
            "map_id": map_id,
            "theme_id": self.room.theme_id,
            "theme_name": theme.map(|t| t.label).unwrap_or(""),
            "local_player_id": self.local_player_id,
            "available_themes": self.room.available_themes(),
            "available_views": self.room.available_views(),
            "players": players,
            "bot_count": self.bots.len(),
            "stations": stations,
            "table_dishes": table_dishes,
            "ambient": ambient,
            "festival": self.festival_json(),
            "last_event": last_event,
            "collection_count": self.collection.len(),
        })
    }

    fn cmd_simulate_scale(&mut self, command: &Value) -> Value {
        let players = command
            .get("players")
            .and_then(Value::as_u64)
            .unwrap_or(100)
            .clamp(2, MAX_ROOM_PLAYERS as u64) as usize;
        let ticks = command
            .get("ticks")
            .and_then(Value::as_u64)
            .unwrap_or(90)
            .clamp(1, 600);
        let map: MapDefinition =
            serde_json::from_str(BANQUET_HALL_JSON).expect("embedded banquet_hall map is valid");
        let mut room = RoomSim::new(1, map, players);
        for index in 0..players {
            let _ = room.add_player(&format!("食客{}", index + 1), None, None, None);
        }
        let mut moved = 0u64;
        for step in 0..ticks {
            room.tick();
            for player_id in 1..=players as u64 {
                let angle = player_id as f32 * 0.37 + step as f32 * 0.02;
                let _ = room.apply_input(
                    player_id,
                    MoveInput {
                        seq: step + 1,
                        move_x: angle.sin() * 0.3,
                        move_y: 1.0,
                        yaw: angle.cos() * std::f32::consts::PI,
                        client_tick: step,
                    },
                );
                moved += 1;
            }
        }
        // Visible entities for player 1 under the 100-player AOI defaults.
        let visible = room.visible_player_ids(
            1,
            mhqs_game::DEFAULT_AOI_RADIUS,
            mhqs_game::DEFAULT_AOI_MAX_ENTITIES,
        );
        json!({
            "ok": true,
            "players": players,
            "ticks": ticks,
            "inputs": moved,
            "ambient_npcs": room.ambient.len(),
            "visible_for_player1": visible.len(),
            "final_tick": room.tick,
            "fingerprint": room.state_fingerprint(),
            "note": "timing is measured by the browser around this call",
        })
    }
}

fn station_json(id: &str, state: &mhqs_game::StationState) -> Value {
    use mhqs_game::StationState;
    match state {
        StationState::Pantry => {
            json!({"id": id, "state": "pantry", "ingredients": [], "chopped": false, "cooked": false, "progress": 0})
        }
        StationState::Prep { item, progress } => json!({
            "id": id,
            "state": "prep",
            "ingredients": item.as_ref().map(|i| i.ingredients.iter().map(|k| k.as_str()).collect::<Vec<_>>()).unwrap_or_default(),
            "chopped": item.as_ref().map(|i| i.chopped).unwrap_or(false),
            "cooked": false,
            "progress": progress,
        }),
        StationState::Stove { item, progress } => json!({
            "id": id,
            "state": "stove",
            "ingredients": item.as_ref().map(|i| i.ingredients.iter().map(|k| k.as_str()).collect::<Vec<_>>()).unwrap_or_default(),
            "chopped": false,
            "cooked": item.as_ref().map(|i| i.cooked).unwrap_or(false),
            "progress": progress,
        }),
        StationState::Serving => {
            json!({"id": id, "state": "serving", "ingredients": [], "chopped": false, "cooked": false, "progress": 0})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(command: Value) -> Value {
        let text = handle_command(&command.to_string());
        serde_json::from_str(&text).expect("valid JSON response")
    }

    #[test]
    fn new_and_advance_produce_zoned_state_with_ambient_and_festival() {
        let state = call(json!({
            "cmd": "new",
            "map": "banquet_hall",
            "bots": 12,
            "now_ms": DEMO_NOW_MS,
        }));
        assert_eq!(state["ok"], true);
        assert_eq!(state["map_id"], "banquet_hall");
        assert_eq!(state["geometry"]["regions"].as_array().unwrap().len(), 8);
        assert_eq!(state["ambient"].as_array().unwrap().len(), 48);
        assert_eq!(state["players"].as_array().unwrap().len(), 13);
        assert_eq!(
            state["festival"]["active"]["festival_id"],
            "winter_solstice"
        );
        assert_eq!(
            state["collection_count"], 2,
            "map + active festival unlocked"
        );
        let start_tick = state["tick"].as_u64().unwrap();

        let advanced = call(json!({"cmd": "advance", "ms": 200}));
        assert_eq!(advanced["ok"], true);
        assert!(advanced["tick"].as_u64().unwrap() > start_tick);
        assert!(!advanced.as_object().unwrap().contains_key("geometry"));
        let players = advanced["players"].as_array().unwrap();
        assert_eq!(players.len(), 13);
    }

    #[test]
    fn banquet_collection_theme_and_view_commands_work() {
        let _ = call(json!({"cmd": "new", "bots": 6, "now_ms": DEMO_NOW_MS}));
        let opened = call(json!({"cmd": "banquet", "kind": "open", "table_id": "main_1"}));
        assert_eq!(opened["ok"], true);
        assert_eq!(opened["last_event"]["kind"], "open");
        let collection = call(json!({"cmd": "collection"}));
        let kinds: Vec<String> = collection["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["collection_type"].as_str().unwrap().to_string())
            .collect();
        assert!(kinds.contains(&"map".to_string()));
        assert!(kinds.contains(&"festival".to_string()));
        assert!(kinds.contains(&"skin".to_string()));

        let themed = call(json!({"cmd": "theme", "theme": "night_market"}));
        assert_eq!(themed["theme_id"], "night_market");
        let bad_theme = call(json!({"cmd": "theme", "theme": "nope"}));
        assert_eq!(bad_theme["ok"], false);

        let view = call(json!({"cmd": "view", "view": "top_down"}));
        assert_eq!(view["ok"], true);
        let skin = call(json!({"cmd": "skin", "skin": "chef_jade"}));
        assert_eq!(skin["ok"], true);

        let festival = call(json!({"cmd": "festival", "now_ms": 1_779_000_000_000i64}));
        assert!(festival["festival_state"]["active"].is_null());
        assert!(!festival["festival_state"]["upcoming"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn kitchen_interaction_and_scale_simulation_work() {
        let state = call(json!({"cmd": "new", "map": "basic_kitchen", "bots": 0}));
        assert_eq!(state["map_id"], "basic_kitchen");
        let picked = call(json!({"cmd": "select", "ingredient": "cabbage"}));
        assert_eq!(picked["ok"], true);
        let bad = call(json!({"cmd": "select", "ingredient": "moon_rock"}));
        assert_eq!(bad["ok"], false);

        let scale = call(json!({"cmd": "simulate_scale", "players": 100, "ticks": 30}));
        assert_eq!(scale["ok"], true);
        assert_eq!(scale["players"], 100);
        assert_eq!(scale["ambient_npcs"], 48);
        assert!(scale["visible_for_player1"].as_u64().unwrap() <= 150);
        assert_eq!(call(json!({"cmd": "nonsense"}))["ok"], false);
        let bad_json = handle_command("not json");
        assert!(bad_json.contains("\"ok\":false"));
    }
}
