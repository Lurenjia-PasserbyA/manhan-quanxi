// SPDX-License-Identifier: Apache-2.0
//! Headless session: owns the authoritative kitchen simulation, animation,
//! audio, asset library, renderer and HUD, and exposes deterministic commands
//! for the CLI, integration tests and the MCP agent interface.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use glam::{Vec2, Vec3};
use mhqs_animation::{AnimParams, AnimationController, Skeleton, StateMachineConfig};
use mhqs_asset::{AssetKind, AssetLibrary};
use mhqs_audio::{AudioEngine, Bus};
use mhqs_data::{RecipeRecord, Repository, SqliteRepository};
use mhqs_game::{ActionError, GameEvent, IngredientKind, KitchenSim, COOK_TICKS};
use mhqs_render::renderer::{DirectionalLight, FrameScene, Renderer, RendererConfig};
use mhqs_render::{QualityConfig, QualitySettings};
use mhqs_scene::MapDefinition;
use mhqs_ui::{draw_hud, HudState, UiFont, DEFAULT_FONT_PX};
use serde_json::json;

use crate::scene::RenderScene;
use crate::view::{CameraRig, ViewMode};
use crate::ClientError;

pub const FIXED_HZ: u32 = 30;
pub const FIXED_DT: f32 = 1.0 / FIXED_HZ as f32;

/// Configuration for a headless or windowed session.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Repository root containing `assets/`, `maps/`, `configs/`.
    pub root: PathBuf,
    /// Map asset id (default `map.basic_kitchen`).
    pub map_id: String,
    pub width: u32,
    pub height: u32,
    pub shadow_resolution: u32,
    pub view: Option<ViewMode>,
    pub quality: Option<String>,
    /// Try to open an audio device; when false the engine runs silent.
    pub audio_device: bool,
    pub backends: wgpu::Backends,
    /// Optional auto-exit after N seconds (used by windowed smoke tests).
    pub exit_after_s: Option<f32>,
    /// Optional SQLite database path. When set, generated recipes are persisted
    /// here and are readable again after restarting the client.
    pub db_path: Option<PathBuf>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            root: PathBuf::from("."),
            map_id: "map.basic_kitchen".into(),
            width: 1280,
            height: 720,
            shadow_resolution: 1024,
            view: None,
            quality: None,
            audio_device: false,
            backends: wgpu::Backends::all(),
            exit_after_s: None,
            db_path: None,
        }
    }
}

/// State shared by the headless session and the windowed application.
pub struct HeadlessSession {
    pub root: PathBuf,
    pub renderer: Renderer,
    pub scene: RenderScene,
    pub sim: KitchenSim,
    pub anim: AnimationController,
    pub audio: AudioEngine,
    pub ui_font: Option<UiFont>,
    pub rig: CameraRig,
    pub view: ViewMode,
    pub quality_config: QualityConfig,
    pub quality_name: String,
    pub quality: QualitySettings,
    pub message: String,
    pub time_s: f32,
    pub frames: u64,
    pub last_events: Vec<GameEvent>,
    pub asset_ids: Vec<String>,
    pub animation_config: StateMachineConfig,
    /// Optional SQLite store for cooked recipes (`None` keeps everything in memory).
    pub store: Option<SqliteRepository>,
    pub store_path: Option<PathBuf>,
    pub store_error: Option<String>,
    moved_this_tick: bool,
    anim_action: Option<String>,
    anim_hold: u32,
    pending_action_done: bool,
    accumulator: f32,
    screenshot_counter: u32,
}

impl HeadlessSession {
    /// Renderer configuration derived from session settings.
    pub fn renderer_config(config: &SessionConfig) -> RendererConfig {
        RendererConfig {
            width: config.width,
            height: config.height,
            shadow_resolution: config.shadow_resolution,
            backends: config.backends,
            present_mode: wgpu::PresentMode::AutoVsync,
        }
    }

    /// Create a headless (offscreen) session.
    pub fn new(config: SessionConfig) -> Result<Self, ClientError> {
        let renderer = Renderer::new_headless(Self::renderer_config(&config))?;
        Self::from_renderer(config, renderer)
    }

    /// Create a session around an existing renderer (used for windowed mode).
    pub fn from_renderer(
        config: SessionConfig,
        mut renderer: Renderer,
    ) -> Result<Self, ClientError> {
        let root = config.root.clone();
        let manifest_path = root.join("assets/manifests/official_assets.json");
        let assets = AssetLibrary::open(&root, &manifest_path)?;
        let map = MapDefinition::from_json(
            &String::from_utf8(assets.manifest().read_approved(&root, &config.map_id)?)
                .map_err(|e| ClientError::Message(format!("map is not UTF-8: {e}")))?,
        )?;
        let quality_config: QualityConfig = toml::from_str(
            &String::from_utf8(assets.manifest().read_approved(&root, "config.quality")?)
                .map_err(|e| ClientError::Message(format!("quality config is not UTF-8: {e}")))?,
        )
        .map_err(|e| ClientError::Message(format!("invalid quality config: {e}")))?;
        let animation_config = StateMachineConfig::from_json(
            &String::from_utf8(assets.manifest().read_approved(&root, "config.animation")?)
                .map_err(|e| ClientError::Message(format!("animation config is not UTF-8: {e}")))?,
        )?;
        let quality_name = config
            .quality
            .clone()
            .unwrap_or_else(|| quality_config.default.clone());
        let quality = quality_config.tier(&quality_name).ok_or_else(|| {
            ClientError::Message(format!(
                "unknown quality tier `{quality_name}` (known: low, medium, high)"
            ))
        })?;

        let view = config
            .view
            .unwrap_or_else(|| ViewMode::parse(&map.default_view).unwrap_or(ViewMode::ThirdPerson));
        if !map.allowed_views.iter().any(|v| v == view.as_str()) {
            return Err(ClientError::Message(format!(
                "view `{}` is not allowed by map `{}` (allowed: {})",
                view.as_str(),
                map.map_id,
                map.allowed_views_fmt()
            )));
        }

        // UI font subset via manifest (hash verified).
        let ui_font = match (
            assets.manifest().read_approved(&root, "font.ui"),
            assets.manifest().read_approved(&root, "data.ui_charset"),
        ) {
            (Ok(font_bytes), Ok(charset_bytes)) => {
                let charset = String::from_utf8_lossy(&charset_bytes).to_string();
                let font = UiFont::from_bytes(&font_bytes, &charset, DEFAULT_FONT_PX)?;
                let (pixels, w, h) = font.atlas_rgba();
                renderer.set_ui_atlas(w, h, pixels)?;
                Some(font)
            }
            _ => {
                tracing::warn!("UI font asset unavailable; HUD text disabled");
                None
            }
        };

        let scene = RenderScene::new(&mut renderer, &assets, &map)?;

        // Audio: load the five baked WAVs.
        let mut audio = if config.audio_device {
            AudioEngine::new()
        } else {
            AudioEngine::new_silent("headless session")
        };
        for id in assets.manifest().by_kind(AssetKind::Audio) {
            let Some(name) = id.id.strip_prefix("sfx.") else {
                continue;
            };
            let bytes = assets.manifest().read_approved(&root, &id.id)?;
            let bus = if name == "ambience" {
                Bus::Ambience
            } else {
                Bus::Sfx
            };
            audio.load_wav(name, bus, &bytes, name == "ambience")?;
        }
        let _ = audio.start_ambience("ambience");

        let skeleton = Skeleton::humanoid();
        let anim = AnimationController::new(animation_config.clone(), skeleton)?;
        let sim = KitchenSim::new(map);
        let asset_ids = assets
            .manifest()
            .assets
            .iter()
            .map(|a| a.id.clone())
            .collect();
        let store = match &config.db_path {
            Some(path) => Some(SqliteRepository::open(path)?),
            None => None,
        };
        let store_path = config.db_path.clone();

        let mut session = Self {
            root,
            renderer,
            scene,
            sim,
            anim,
            audio,
            ui_font,
            rig: CameraRig::new(view),
            view,
            quality_config,
            quality_name,
            quality,
            message: String::new(),
            time_s: 0.0,
            frames: 0,
            last_events: Vec::new(),
            asset_ids,
            animation_config,
            store,
            store_path,
            store_error: None,
            moved_this_tick: false,
            anim_action: None,
            anim_hold: 0,
            pending_action_done: false,
            accumulator: 0.0,
            screenshot_counter: 0,
        };
        session.message = "欢迎来到满汉全席后厨".to_string();
        Ok(session)
    }

    pub fn width(&self) -> u32 {
        self.renderer.size().0
    }

    pub fn height(&self) -> u32 {
        self.renderer.size().1
    }

    pub fn aspect(&self) -> f32 {
        self.width() as f32 / self.height().max(1) as f32
    }

    pub fn set_view(&mut self, view: ViewMode) {
        self.view = view;
        self.rig.mode = view;
    }

    pub fn set_quality(&mut self, name: &str) -> Result<(), ClientError> {
        let quality = self.quality_config.tier(name).ok_or_else(|| {
            ClientError::Message(format!(
                "unknown quality tier `{name}` (known: low, medium, high)"
            ))
        })?;
        self.quality_name = name.to_string();
        self.quality = quality;
        Ok(())
    }

    /// Advance one fixed 30 Hz simulation tick.
    pub fn fixed_tick(&mut self) {
        let events = self.sim.tick();
        self.process_events(&events);

        if self.anim_hold > 0 {
            self.anim_hold -= 1;
            if self.anim_hold == 0 {
                self.anim_action = None;
                self.pending_action_done = true;
            }
        }
        let params = AnimParams {
            speed: if self.moved_this_tick { 1.0 } else { 0.0 },
            action: self.anim_action.clone(),
            action_done: self.pending_action_done,
            seated: self.sim.player.seated.is_some(),
        };
        self.pending_action_done = false;
        self.moved_this_tick = false;
        let _transitions = self.anim.update(FIXED_DT, &params);
        self.time_s += FIXED_DT;
    }

    fn process_events(&mut self, events: &[GameEvent]) {
        for event in events {
            self.message = event.message();
            if let Some(sound) = event.sound() {
                let _ = self.audio.play(sound);
            }
            match event {
                GameEvent::CookingStarted { .. } => {
                    self.anim_action = Some("cook".into());
                    self.anim_hold = COOK_TICKS;
                }
                GameEvent::DishPlated { .. } => {
                    self.persist_last_recipe();
                }
                GameEvent::DishServed { .. } => {
                    self.anim_action = Some("serve".into());
                    self.anim_hold = 30;
                }
                _ => {}
            }
            self.last_events.push(event.clone());
        }
        if self.last_events.len() > 32 {
            let overflow = self.last_events.len() - 32;
            self.last_events.drain(0..overflow);
        }
    }

    /// Persist the most recently plated recipe into the SQLite store (when a
    /// database path was configured). Errors are recorded and never abort play.
    fn persist_last_recipe(&mut self) {
        if self.store.is_none() {
            return;
        }
        let Some(recipe) = self.sim.last_recipe.clone() else {
            return;
        };
        let record = RecipeRecord::from_recipe(&recipe, self.sim.tick);
        let result = self
            .store
            .as_mut()
            .expect("checked store above")
            .record_recipe(record);
        match result {
            Ok(()) => self.store_error = None,
            Err(err) => {
                tracing::warn!("failed to persist recipe `{}`: {err}", recipe.id);
                self.store_error = Some(err.to_string());
            }
        }
    }

    /// Recipes stored in the SQLite database, ordered by first cooked tick.
    pub fn saved_recipes(&self) -> Result<Vec<RecipeRecord>, mhqs_data::DataError> {
        match &self.store {
            Some(store) => store.list_recipes(),
            None => Ok(Vec::new()),
        }
    }

    /// Advance simulation by an exact number of fixed ticks.
    pub fn advance_ticks(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.fixed_tick();
        }
    }

    /// Advance by `seconds`, stepping fixed ticks.
    pub fn advance_seconds(&mut self, seconds: f32) {
        let ticks = (seconds * FIXED_HZ as f32).round().max(0.0) as u32;
        self.advance_ticks(ticks);
    }

    /// Frame step with an accumulator (used by interactive / real-time loops).
    pub fn step_frame(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.1);
        self.accumulator += dt;
        let mut guard = 0;
        while self.accumulator >= FIXED_DT && guard < 8 {
            self.fixed_tick();
            self.accumulator -= FIXED_DT;
            guard += 1;
        }
        if guard == 8 {
            self.accumulator = 0.0;
        }
        self.frames += 1;
    }

    /// Contextual interaction at the player's current position.
    pub fn interact(&mut self) -> Result<GameEvent, ActionError> {
        match self.sim.interact() {
            Ok(event) => {
                self.process_events(std::slice::from_ref(&event));
                Ok(event)
            }
            Err(err) => {
                self.message = err.to_string();
                Err(err)
            }
        }
    }

    pub fn select_ingredient(&mut self, name: &str) -> Result<IngredientKind, ClientError> {
        let kind = IngredientKind::parse(name)
            .ok_or_else(|| ClientError::Message(format!("unknown ingredient `{name}`")))?;
        self.sim.select_ingredient(kind);
        self.message = format!("已选食材「{}」", kind.display_name());
        Ok(kind)
    }

    pub fn cycle_ingredient(&mut self, step: i32) {
        self.sim.cycle_ingredient(step);
        self.message = format!(
            "已选食材「{}」",
            self.sim.player.selected_ingredient.display_name()
        );
    }

    /// Walk to an XZ target along the navigation grid. Returns true when the
    /// player ends within interaction distance of the target.
    pub fn move_to(&mut self, x: f32, z: f32) -> Result<bool, ClientError> {
        if !x.is_finite() || !z.is_finite() {
            return Err(ClientError::Message("move_to target must be finite".into()));
        }
        let start = Vec3::new(self.sim.player.position.x, 0.0, self.sim.player.position.z);
        let goal = Vec3::new(x, 0.0, z);
        let Some(path) = self.sim.nav().find_path(start, goal) else {
            self.message = "那里过不去，换条路试试".to_string();
            return Ok(false);
        };
        let mut ticks = 0u32;
        for waypoint in path {
            let mut guard = 0;
            loop {
                let cur = self.sim.player.position;
                let delta = Vec2::new(waypoint.x - cur.x, waypoint.z - cur.z);
                if delta.length() < 0.10 {
                    break;
                }
                guard += 1;
                if guard > 450 {
                    break;
                }
                let yaw = (-delta.x).atan2(-delta.y);
                self.sim.set_yaw(yaw);
                let moved = self.sim.apply_move_input(Vec2::new(0.0, 1.0), FIXED_DT);
                if !moved {
                    break;
                }
                self.moved_this_tick = true;
                self.fixed_tick();
                ticks += 1;
                if ticks > 1200 {
                    break;
                }
            }
        }
        let p = self.sim.player.position;
        let reached = (p.x - x).hypot(p.z - z) < 0.75;
        Ok(reached)
    }

    /// Apply one movement input (player-local x=right, y=forward). Marks the
    /// chef as moving so the animation state machine switches to walk.
    pub fn apply_move_input(&mut self, input: Vec2, dt: f32) -> bool {
        let moved = self.sim.apply_move_input(input, dt);
        if moved {
            self.moved_this_tick = true;
            self.anim_action = None;
            self.anim_hold = 0;
        }
        moved
    }

    pub fn orbit(&mut self, delta_yaw_deg: f32) {
        self.rig.orbit(delta_yaw_deg.to_radians());
    }

    pub fn zoom(&mut self, factor: f32) {
        self.rig.zoom(factor);
    }

    /// Bone skin matrices for the current animation pose.
    pub fn skin_matrices(&self) -> Vec<glam::Mat4> {
        let pose = self.anim.sample_local();
        let skeleton = self.scene.skeleton();
        skeleton.skin_matrices(&pose)
    }

    /// Build the HUD state from the simulation.
    pub fn hud_state(&self) -> HudState {
        let quality_label = match self.quality_name.as_str() {
            "low" => "低（关闭阴影与后处理）".to_string(),
            "medium" => "中（阴影与后处理）".to_string(),
            "high" => "高（含时域抗锯齿）".to_string(),
            other => other.to_string(),
        };
        let recipe_note = self.sim.last_recipe.as_ref().map(|recipe| {
            if recipe.tags.is_empty() {
                format!("新成菜品「{}」", recipe.name)
            } else {
                format!("新成菜品「{}」：{}", recipe.name, recipe.tags.join("、"))
            }
        });
        HudState {
            title: "满汉全席 · 基础厨房".to_string(),
            view_label: self.view.label().to_string(),
            quality_label,
            hint: self.sim.interaction_hint(),
            message: self.message.clone(),
            carried: self
                .sim
                .carried_names()
                .into_iter()
                .map(str::to_string)
                .collect(),
            selected_ingredient: self
                .sim
                .player
                .selected_ingredient
                .display_name()
                .to_string(),
            dish: self
                .sim
                .player
                .carried_dish
                .as_ref()
                .map(|d| d.recipe.name.clone()),
            recipe_note,
            controls: "WASD 移动 · E 交互 · R/Q 换食材 · Tab 切视角 · G 画质 · Esc 退出"
                .to_string(),
        }
    }

    /// Render one frame into the offscreen LDR target (and present if windowed).
    pub fn render_frame(&mut self) -> Result<(), ClientError> {
        let aspect = self.aspect();
        let camera = self.rig.camera(
            self.sim.player.position,
            self.sim.player.yaw,
            self.sim.colliders(),
            aspect,
        );
        let skin = self.skin_matrices();
        let show_character = self.view != ViewMode::FirstPerson;
        let draws = self
            .scene
            .build_draws(&self.sim, &skin, self.time_s, show_character);
        let point_lights = self.scene.point_lights(&self.sim, self.time_s);

        let mut ui = mhqs_render::UiDrawList::new();
        if let Some(font) = &self.ui_font {
            let state = self.hud_state();
            draw_hud(
                font,
                &state,
                &mut ui,
                self.width() as f32,
                self.height() as f32,
            );
        }

        let mut frame = FrameScene::new(camera);
        frame.quality = self.quality;
        frame.directional = DirectionalLight::default();
        frame.ambient_sky = Vec3::new(0.32, 0.37, 0.50);
        frame.ambient_ground = Vec3::new(0.18, 0.13, 0.10);
        frame.ambient_intensity = 0.62;
        frame.point_lights = point_lights;
        frame.draws = draws;
        frame.ui = ui;
        frame.exposure = 1.08;
        frame.fog_density = 0.004;
        frame.time_s = self.time_s;
        self.renderer.render(&frame)?;
        Ok(())
    }

    /// Render and save a PNG screenshot. Returns the path written.
    pub fn screenshot(&mut self, path: impl AsRef<Path>) -> Result<PathBuf, ClientError> {
        let path = path.as_ref().to_path_buf();
        self.render_frame()?;
        self.renderer.save_png(&path)?;
        Ok(path)
    }

    /// Structured state summary for CLI output, MCP assertions and tests.
    pub fn summary(&self) -> serde_json::Value {
        let p = self.sim.player.position;
        let (saved_recipes, store_error) = match self.saved_recipes() {
            Ok(recipes) => (recipes, self.store_error.clone()),
            Err(err) => (Vec::new(), Some(err.to_string())),
        };
        json!({
            "map_id": self.sim.map.map_id,
            "map_name": self.sim.map.name,
            "tick": self.sim.tick,
            "time_s": (self.sim.tick as f64) / FIXED_HZ as f64,
            "frames": self.frames,
            "player": {
                "position": [p.x, p.y, p.z],
                "yaw": self.sim.player.yaw,
                "carried": self.sim.carried_names(),
                "selected": self.sim.player.selected_ingredient.as_str(),
                "selected_name": self.sim.player.selected_ingredient.display_name(),
                "dish": self.sim.player.carried_dish.as_ref().map(|d| d.recipe.name.clone()),
                "seated": self.sim.player.seated,
            },
            "hint": self.sim.interaction_hint(),
            "message": self.message,
            "view": self.view.as_str(),
            "view_label": self.view.label(),
            "quality": self.quality_name,
            "animation_state": self.anim.current_state(),
            "recipe": self.sim.last_recipe.as_ref().map(|r| json!({
                "id": r.id,
                "name": r.name,
                "style": r.style.label(),
                "style_id": r.style.as_str(),
                "ingredients": r.ingredients.iter().map(|k| k.as_str()).collect::<Vec<_>>(),
                "tags": r.tags,
                "tag_groups": r.tag_groups.iter().map(|g| json!({
                    "category": g.category.as_str(),
                    "label": g.category.label(),
                    "tags": g.tags,
                })).collect::<Vec<_>>(),
                "description": r.description,
                "steps": r.steps.iter().map(|s| s.label()).collect::<Vec<_>>(),
            })),
            "served": self.sim.table_dishes.iter().map(|(t, d)| json!({
                "table": t,
                "name": d.recipe.name,
            })).collect::<Vec<_>>(),
            "log": self.sim.log,
            "fingerprint": self.sim.state_fingerprint(),
            "audio": self.audio.describe(),
            "assets": self.asset_ids,
            "store": {
                "enabled": self.store.is_some(),
                "path": self.store_path.as_ref().map(|p| p.display().to_string()),
                "error": store_error,
                "recipes": recipe_records_json(&saved_recipes),
            },
            "adapter": self.renderer.adapter_name(),
            "size": [self.width(), self.height()],
        })
    }

    /// Run a semicolon/newline separated command script, returning one JSON
    /// result per command. Commands are deterministic.
    pub fn run_script(&mut self, script: &str) -> Result<Vec<serde_json::Value>, ClientError> {
        let mut outputs = Vec::new();
        for raw_line in script.split(['\n', ';']) {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            outputs.push(self.run_command(line)?);
        }
        Ok(outputs)
    }

    /// Execute a single command and return a structured result.
    pub fn run_command(&mut self, line: &str) -> Result<serde_json::Value, ClientError> {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(command) = tokens.first().copied() else {
            return Ok(json!({"command": "", "ok": true}));
        };
        let args = &tokens[1..];
        let result = match command {
            "wait" => {
                let seconds = parse_f32(args, 0, "wait <seconds>")?;
                let before = self.sim.tick;
                self.advance_seconds(seconds);
                json!({"command": "wait", "seconds": seconds, "ticks": self.sim.tick - before})
            }
            "advance_ticks" => {
                let ticks = parse_u32(args, 0, "advance_ticks <n>")?;
                self.advance_ticks(ticks);
                json!({"command": "advance_ticks", "ticks": ticks, "tick": self.sim.tick})
            }
            "move_to" => {
                let x = parse_f32(args, 0, "move_to <x> <z>")?;
                let z = parse_f32(args, 1, "move_to <x> <z>")?;
                let before = self.sim.tick;
                let reached = self.move_to(x, z)?;
                let p = self.sim.player.position;
                json!({
                    "command": "move_to", "ok": reached,
                    "position": [p.x, p.y, p.z],
                    "ticks": self.sim.tick - before,
                })
            }
            "interact" => match self.interact() {
                Ok(event) => json!({
                    "command": "interact", "ok": true,
                    "event": format!("{event:?}"),
                    "message": event.message(),
                    "sound": event.sound(),
                }),
                Err(err) => json!({
                    "command": "interact", "ok": false, "error": err.to_string(),
                }),
            },
            "select" => {
                let name = arg(args, 0, "select <ingredient>")?;
                let kind = self.select_ingredient(name)?;
                json!({"command": "select", "ok": true, "selected": kind.as_str(), "name": kind.display_name()})
            }
            "cycle" | "cycle_ingredient" => {
                let step = args
                    .first()
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(1);
                self.cycle_ingredient(step);
                let kind = self.sim.player.selected_ingredient;
                json!({"command": "cycle_ingredient", "ok": true, "selected": kind.as_str(), "name": kind.display_name()})
            }
            "set_view" => {
                let name = arg(args, 0, "set_view <first_person|third_person|top_down>")?;
                let view = ViewMode::parse(name)
                    .ok_or_else(|| ClientError::Message(format!("unknown view `{name}`")))?;
                self.set_view(view);
                json!({"command": "set_view", "ok": true, "view": view.as_str(), "label": view.label()})
            }
            "set_quality" => {
                let name = arg(args, 0, "set_quality <low|medium|high>")?;
                self.set_quality(name)?;
                json!({"command": "set_quality", "ok": true, "quality": self.quality_name})
            }
            "orbit" => {
                let deg = parse_f32(args, 0, "orbit <degrees>")?;
                self.orbit(deg);
                json!({"command": "orbit", "ok": true, "topdown_yaw_deg": self.rig.topdown_yaw.to_degrees()})
            }
            "zoom" => {
                let factor = parse_f32(args, 0, "zoom <factor>")?;
                self.zoom(factor);
                json!({"command": "zoom", "ok": true, "topdown_zoom": self.rig.topdown_zoom})
            }
            "render" => {
                self.render_frame()?;
                json!({"command": "render", "ok": true, "frames": self.renderer.frame_count()})
            }
            "screenshot" => {
                let path = if let Some(p) = args.first() {
                    PathBuf::from(p)
                } else {
                    self.screenshot_counter += 1;
                    PathBuf::from(format!(
                        ".screenshots/script_{:02}.png",
                        self.screenshot_counter
                    ))
                };
                let written = self.screenshot(&path)?;
                json!({"command": "screenshot", "ok": true, "path": written.display().to_string()})
            }
            "recipes" => {
                let recipes = self
                    .saved_recipes()
                    .map_err(|err| ClientError::Message(err.to_string()))?;
                json!({
                    "command": "recipes",
                    "ok": true,
                    "recipes": recipe_records_json(&recipes),
                })
            }
            "state" => json!({"command": "state", "ok": true, "state": self.summary()}),
            other => {
                return Err(ClientError::Message(format!(
                    "unknown script command `{other}`"
                )))
            }
        };
        Ok(result)
    }
}

fn arg<'a>(args: &'a [&'a str], index: usize, usage: &str) -> Result<&'a str, ClientError> {
    args.get(index)
        .copied()
        .ok_or_else(|| ClientError::Message(format!("missing argument: {usage}")))
}

fn parse_f32(args: &[&str], index: usize, usage: &str) -> Result<f32, ClientError> {
    let raw = arg(args, index, usage)?;
    raw.parse::<f32>()
        .map_err(|_| ClientError::Message(format!("invalid number `{raw}`: {usage}")))
}

fn parse_u32(args: &[&str], index: usize, usage: &str) -> Result<u32, ClientError> {
    let raw = arg(args, index, usage)?;
    raw.parse::<u32>()
        .map_err(|_| ClientError::Message(format!("invalid integer `{raw}`: {usage}")))
}

/// Convenience map from ingredient names to their enum (used by tooling).
pub fn ingredient_roster() -> BTreeMap<&'static str, &'static str> {
    IngredientKind::ALL
        .iter()
        .map(|k| (k.as_str(), k.display_name()))
        .collect()
}

fn recipe_records_json(records: &[RecipeRecord]) -> Vec<serde_json::Value> {
    records
        .iter()
        .map(|record| {
            json!({
                "id": record.id,
                "name": record.name,
                "ingredients": record.ingredients,
                "tags": record.tags,
                "description": record.description,
                "first_cooked_tick": record.first_cooked_tick,
            })
        })
        .collect()
}
