// SPDX-License-Identifier: Apache-2.0
//! The M1 kitchen interaction loop: pick → chop → cook → plate → serve → sit → toast.
//! Pure simulation logic with deterministic 30 Hz tick timing and no scoring.

use std::collections::BTreeMap;

use glam::{Vec2, Vec3};
use mhqs_physics::{move_and_slide_xz, Aabb, PlayerBody};
use mhqs_scene::{InteractionPointDef, MapDefinition};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ingredient::IngredientKind;
use crate::layout::build_colliders;
use crate::nav::NavGrid;
use crate::recipe::{generate_recipe, Recipe};

/// Fixed ticks required to chop ingredients on the prep table (1.5 s at 30 Hz).
pub const CHOP_TICKS: u32 = 45;
/// Fixed ticks required to cook on the stove (2 s at 30 Hz).
pub const COOK_TICKS: u32 = 60;
/// Maximum number of ingredients the chef can carry.
pub const MAX_CARRIED: usize = 4;
/// Cooldown between toasts in ticks (1 s at 30 Hz).
pub const TOAST_COOLDOWN_TICKS: u32 = 30;
/// Chef walking speed in metres per second.
pub const PLAYER_SPEED: f32 = 3.2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepItem {
    pub ingredients: Vec<IngredientKind>,
    pub chopped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WokItem {
    pub ingredients: Vec<IngredientKind>,
    pub cooked: bool,
}

/// State machine of each workstation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StationState {
    Pantry,
    Prep {
        item: Option<PrepItem>,
        progress: u32,
    },
    Stove {
        item: Option<WokItem>,
        progress: u32,
    },
    Serving,
}

/// A plated dish ready to be served.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatedDish {
    pub recipe: Recipe,
    pub plated_tick: u64,
}

/// Per-chef state.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerState {
    pub position: Vec3,
    pub yaw: f32,
    pub carried: Vec<IngredientKind>,
    pub carried_dish: Option<PlatedDish>,
    /// Seat id as `"<table_id>/<seat_id>"` when seated.
    pub seated: Option<String>,
    pre_seat_position: Option<Vec3>,
    pub selected_ingredient: IngredientKind,
}

/// Events emitted by the kitchen simulation. These drive HUD messages and
/// sound cues; none of them carries a score or completion value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameEvent {
    IngredientPicked { kind: IngredientKind },
    IngredientsPlaced { ingredients: Vec<IngredientKind> },
    Chopped { ingredients: Vec<IngredientKind> },
    CookingStarted { ingredients: Vec<IngredientKind> },
    Cooked { ingredients: Vec<IngredientKind> },
    DishPlated { name: String },
    DishServed { name: String, table_id: String },
    Seated { seat_id: String },
    StoodUp,
    Toast { table_id: String },
}

impl GameEvent {
    /// Sound cue name (see `mhqs_asset::SFX_PRESETS`), if any.
    pub fn sound(&self) -> Option<&'static str> {
        match self {
            GameEvent::Chopped { .. } => Some("chop"),
            GameEvent::Cooked { .. } => Some("sizzle"),
            GameEvent::DishPlated { .. } => Some("clink"),
            GameEvent::DishServed { .. } => Some("serve"),
            GameEvent::Toast { .. } => Some("clink"),
            _ => None,
        }
    }

    /// HUD message text.
    pub fn message(&self) -> String {
        match self {
            GameEvent::IngredientPicked { kind } => format!("取用「{}」", kind.display_name()),
            GameEvent::IngredientsPlaced { ingredients } => {
                format!("将{}放上案板，开始切配", names_joined(ingredients))
            }
            GameEvent::Chopped { ingredients } => {
                format!("{}切配完成", names_joined(ingredients))
            }
            GameEvent::CookingStarted { ingredients } => {
                format!("{}下锅，热油升腾", names_joined(ingredients))
            }
            GameEvent::Cooked { ingredients } => {
                format!("{}出锅，香气四溢", names_joined(ingredients))
            }
            GameEvent::DishPlated { name } => format!("装盘完成「{name}」"),
            GameEvent::DishServed { name, .. } => format!("「{name}」已上桌"),
            GameEvent::Seated { .. } => "入席落座".to_string(),
            GameEvent::StoodUp => "起身离席".to_string(),
            GameEvent::Toast { .. } => "举杯相邀，满堂生辉".to_string(),
        }
    }
}

fn names_joined(ingredients: &[IngredientKind]) -> String {
    ingredients
        .iter()
        .map(|k| k.display_name())
        .collect::<Vec<_>>()
        .join("、")
}

/// Why an interaction could not be performed. These are UI prompts, not penalties.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ActionError {
    #[error("附近没有可交互的物件")]
    NoInteractableInRange { position: [f32; 3] },
    #[error("双手已端着菜盘")]
    HandsBusy,
    #[error("手中食材已达上限，先放上案板")]
    CarriedFull,
    #[error("手中没有食材")]
    NothingToPlace,
    #[error("正在切配，稍候片刻")]
    ChoppingInProgress,
    #[error("已切配完成，可移入灶台")]
    AlreadyChopped,
    #[error("需要先切配好的食材")]
    NeedChoppedIngredients,
    #[error("正在烹制，静候火候")]
    CookingInProgress,
    #[error("灶台已有出锅菜品，请先装盘")]
    StoveHasCookedDish,
    #[error("灶台空着，先去取料切配")]
    NothingToCook,
    #[error("火候未到，静候片刻")]
    NotCookedYet,
    #[error("手中没有装盘的菜")]
    DishNotCarried,
    #[error("已入席，先起身再行事")]
    AlreadySeated,
    #[error("尚未入席，无法举杯")]
    NotSeated,
    #[error("稍等片刻再举杯")]
    ToastCooldown,
    #[error("当前不在餐桌旁")]
    NotAtTable,
    #[error("餐桌旁已无空位")]
    SeatTaken,
    #[error("该交互点没有对应的设施")]
    MissingTarget,
    #[error("不支持的交互类型：{0}")]
    UnsupportedInteraction(String),
    #[error("菜谱生成失败：{0}")]
    Recipe(String),
}

/// Complete kitchen simulation state.
pub struct KitchenSim {
    pub map: MapDefinition,
    pub player: PlayerState,
    pub stations: BTreeMap<String, StationState>,
    pub table_dishes: Vec<(String, PlatedDish)>,
    pub last_recipe: Option<Recipe>,
    pub log: Vec<String>,
    pub tick: u64,
    toast_cooldown: u32,
    colliders: Vec<Aabb>,
    nav: NavGrid,
}

impl KitchenSim {
    /// Create a simulation from a validated map definition.
    pub fn new(map: MapDefinition) -> Self {
        let spawn = map.default_spawn();
        let mut stations = BTreeMap::new();
        for station in &map.workstations {
            let state = match station.kind.as_str() {
                "pantry" => StationState::Pantry,
                "prep_table" => StationState::Prep {
                    item: None,
                    progress: 0,
                },
                "stove" => StationState::Stove {
                    item: None,
                    progress: 0,
                },
                "serving_counter" => StationState::Serving,
                _ => continue,
            };
            stations.insert(station.id.clone(), state);
        }
        let colliders = build_colliders(&map);
        let nav = NavGrid::with_colliders(&map, colliders.clone(), 0.35, PlayerBody::default());
        let player = PlayerState {
            position: Vec3::from_array(spawn.position),
            yaw: spawn.yaw_deg.to_radians(),
            carried: Vec::new(),
            carried_dish: None,
            seated: None,
            pre_seat_position: None,
            selected_ingredient: IngredientKind::Cabbage,
        };
        Self {
            map,
            player,
            stations,
            table_dishes: Vec::new(),
            last_recipe: None,
            log: Vec::new(),
            tick: 0,
            toast_cooldown: 0,
            colliders,
            nav,
        }
    }

    pub fn nav(&self) -> &NavGrid {
        &self.nav
    }

    pub fn colliders(&self) -> &[Aabb] {
        &self.colliders
    }

    pub fn set_yaw(&mut self, yaw: f32) {
        self.player.yaw = yaw;
    }

    pub fn select_ingredient(&mut self, kind: IngredientKind) {
        self.player.selected_ingredient = kind;
    }

    /// Cycle the selected ingredient forward or backward through the roster.
    pub fn cycle_ingredient(&mut self, step: i32) {
        let len = IngredientKind::ALL.len() as i32;
        let current = IngredientKind::ALL
            .iter()
            .position(|k| *k == self.player.selected_ingredient)
            .unwrap_or(0) as i32;
        let next = (current + step).rem_euclid(len) as usize;
        self.player.selected_ingredient = IngredientKind::ALL[next];
    }

    /// Apply a movement input (`x` = right, `y` = forward) for `dt` seconds.
    /// Walking while seated stands the chef up first. Returns true when the
    /// chef moved.
    pub fn apply_move_input(&mut self, input: Vec2, dt: f32) -> bool {
        if input.length_squared() < 1e-4 {
            return false;
        }
        if self.player.seated.is_some() {
            self.stand_up();
        }
        let input = input.normalize().clamp_length_max(1.0);
        let forward = Vec3::new(-self.player.yaw.sin(), 0.0, -self.player.yaw.cos());
        let right = Vec3::new(self.player.yaw.cos(), 0.0, -self.player.yaw.sin());
        let delta = (forward * input.y + right * input.x) * PLAYER_SPEED * dt;
        let result = move_and_slide_xz(
            self.player.position,
            delta,
            &PlayerBody::default(),
            &self.colliders,
        );
        let moved = result.position.distance(self.player.position) > 1e-5;
        self.player.position = result.position;
        moved
    }

    /// Advance one fixed tick: chopping/cooking progress and cooldowns.
    pub fn tick(&mut self) -> Vec<GameEvent> {
        self.tick += 1;
        let mut events = Vec::new();
        if self.toast_cooldown > 0 {
            self.toast_cooldown -= 1;
        }
        for state in self.stations.values_mut() {
            match state {
                StationState::Prep {
                    item: Some(item),
                    progress,
                } if !item.chopped => {
                    *progress += 1;
                    if *progress >= CHOP_TICKS {
                        item.chopped = true;
                        events.push(GameEvent::Chopped {
                            ingredients: item.ingredients.clone(),
                        });
                    }
                }
                StationState::Stove {
                    item: Some(item),
                    progress,
                } if !item.cooked => {
                    *progress += 1;
                    if *progress >= COOK_TICKS {
                        item.cooked = true;
                        events.push(GameEvent::Cooked {
                            ingredients: item.ingredients.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        self.record(&events);
        events
    }

    fn record(&mut self, events: &[GameEvent]) {
        for event in events {
            self.log.push(event.message());
        }
        if self.log.len() > 6 {
            let overflow = self.log.len() - 6;
            self.log.drain(0..overflow);
        }
    }

    fn stand_up(&mut self) {
        if self.player.seated.take().is_some() {
            if let Some(pos) = self.player.pre_seat_position.take() {
                self.player.position = pos;
            }
        }
    }

    fn target_station_id<'a>(
        &self,
        point: &'a InteractionPointDef,
    ) -> Result<&'a str, ActionError> {
        point
            .target_id
            .as_deref()
            .filter(|id| self.stations.contains_key(*id))
            .ok_or(ActionError::MissingTarget)
    }

    fn point_distance(&self, point: &InteractionPointDef) -> f32 {
        let p = Vec3::from_array(point.position);
        let d = p - self.player.position;
        (d.x * d.x + d.z * d.z).sqrt()
    }

    fn point_in_range(&self, point: &InteractionPointDef) -> bool {
        self.point_distance(point) <= point.radius + 0.05
    }

    /// Nearest interaction point in range, ties broken by id for determinism.
    pub fn nearest_interaction_point(&self) -> Option<&InteractionPointDef> {
        self.map
            .interaction_points
            .iter()
            .filter(|p| self.point_in_range(p))
            .min_by(|a, b| {
                self.point_distance(a)
                    .partial_cmp(&self.point_distance(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.id.cmp(&b.id))
            })
    }

    fn nearest_point_with_kind(&self, kind: &str) -> Option<&InteractionPointDef> {
        self.map
            .interaction_points
            .iter()
            .filter(|p| p.kind == kind && self.point_in_range(p))
            .min_by(|a, b| {
                self.point_distance(a)
                    .partial_cmp(&self.point_distance(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.id.cmp(&b.id))
            })
    }

    /// Context prompt shown in the HUD for the current position.
    pub fn interaction_hint(&self) -> String {
        if self.player.seated.is_some() {
            if self.point_in_range_kind("toast") {
                if self.toast_cooldown == 0 {
                    return "按 E 举杯共饮 · 移动键起身".to_string();
                }
                return "稍候片刻，再举杯 · 移动键起身".to_string();
            }
            return "移动键起身离席".to_string();
        }
        let Some(point) = self.nearest_interaction_point() else {
            return "走近案台、灶台、传菜台或餐桌进行交互".to_string();
        };
        let target = point.target_id.as_deref();
        match point.kind.as_str() {
            "pick" => format!(
                "按 E 取用「{}」· R 切换食材",
                self.player.selected_ingredient.display_name()
            ),
            "chop" => match target.and_then(|id| self.stations.get(id)) {
                Some(StationState::Prep { item: None, .. }) => {
                    "按 E 把手中食材放上案板".to_string()
                }
                Some(StationState::Prep { item: Some(i), .. }) if i.chopped => {
                    "已切配完成，可移入灶台".to_string()
                }
                Some(StationState::Prep { .. }) => "正在切配…".to_string(),
                _ => "案台空着".to_string(),
            },
            "cook" => match target.and_then(|id| self.stations.get(id)) {
                Some(StationState::Stove { item: None, .. }) => {
                    "按 E 将切配好的食材下锅".to_string()
                }
                Some(StationState::Stove { item: Some(i), .. }) if i.cooked => {
                    "已出锅，前往传菜台装盘".to_string()
                }
                Some(StationState::Stove { .. }) => "正在烹制…".to_string(),
                _ => "灶台空着".to_string(),
            },
            "plate" => match self.stove_cooked() {
                Some(_) => "按 E 装盘".to_string(),
                None => "灶台还没有出锅的菜品".to_string(),
            },
            "serve" => {
                if self.player.carried_dish.is_some() {
                    "按 E 上菜".to_string()
                } else {
                    "先到传菜台装盘".to_string()
                }
            }
            "sit" => "按 E 入座".to_string(),
            "toast" => "先入座再举杯".to_string(),
            _ => "按 E 交互".to_string(),
        }
    }

    fn point_in_range_kind(&self, kind: &str) -> bool {
        self.nearest_point_with_kind(kind).is_some()
    }

    fn stove_cooked(&self) -> Option<&[IngredientKind]> {
        self.stations.values().find_map(|state| match state {
            StationState::Stove {
                item: Some(item), ..
            } if item.cooked => Some(item.ingredients.as_slice()),
            _ => None,
        })
    }

    fn prep_chopped_id(&self) -> Option<String> {
        self.stations.iter().find_map(|(id, state)| match state {
            StationState::Prep {
                item: Some(item), ..
            } if item.chopped => Some(id.clone()),
            _ => None,
        })
    }

    fn stove_id(&self) -> Option<String> {
        self.stations.iter().find_map(|(id, state)| match state {
            StationState::Stove { .. } => Some(id.clone()),
            _ => None,
        })
    }

    /// Perform the contextual interaction at the current position.
    pub fn interact(&mut self) -> Result<GameEvent, ActionError> {
        if self.player.seated.is_some() {
            if self.point_in_range_kind("toast") {
                return self.do_toast();
            }
            if self.point_in_range_kind("sit") {
                self.stand_up();
                let event = GameEvent::StoodUp;
                self.record(std::slice::from_ref(&event));
                return Ok(event);
            }
            return Err(ActionError::NotAtTable);
        }
        let Some(point) = self.nearest_interaction_point().cloned() else {
            return Err(ActionError::NoInteractableInRange {
                position: self.player.position.to_array(),
            });
        };
        let event = match point.kind.as_str() {
            "pick" => self.do_pick(&point)?,
            "chop" => self.do_chop(&point)?,
            "cook" => self.do_cook(&point)?,
            "plate" => self.do_plate(&point)?,
            "serve" => self.do_serve(&point)?,
            "sit" => self.do_sit(&point)?,
            "toast" => return Err(ActionError::NotSeated),
            other => return Err(ActionError::UnsupportedInteraction(other.to_string())),
        };
        self.record(std::slice::from_ref(&event));
        Ok(event)
    }

    fn do_pick(&mut self, point: &InteractionPointDef) -> Result<GameEvent, ActionError> {
        let station_id = self.target_station_id(point)?;
        if !matches!(self.stations.get(station_id), Some(StationState::Pantry)) {
            return Err(ActionError::MissingTarget);
        }
        if self.player.carried_dish.is_some() {
            return Err(ActionError::HandsBusy);
        }
        if self.player.carried.len() >= MAX_CARRIED {
            return Err(ActionError::CarriedFull);
        }
        let kind = self.player.selected_ingredient;
        self.player.carried.push(kind);
        Ok(GameEvent::IngredientPicked { kind })
    }

    fn do_chop(&mut self, point: &InteractionPointDef) -> Result<GameEvent, ActionError> {
        let station_id = self.target_station_id(point)?.to_string();
        match self.stations.get(&station_id) {
            Some(StationState::Prep { item: None, .. }) => {}
            Some(StationState::Prep {
                item: Some(item), ..
            }) => {
                return Err(if item.chopped {
                    ActionError::AlreadyChopped
                } else {
                    ActionError::ChoppingInProgress
                });
            }
            _ => return Err(ActionError::MissingTarget),
        }
        if self.player.carried_dish.is_some() {
            return Err(ActionError::HandsBusy);
        }
        if self.player.carried.is_empty() {
            return Err(ActionError::NothingToPlace);
        }
        let ingredients = std::mem::take(&mut self.player.carried);
        let state = self.stations.get_mut(&station_id).expect("checked above");
        *state = StationState::Prep {
            item: Some(PrepItem {
                ingredients: ingredients.clone(),
                chopped: false,
            }),
            progress: 0,
        };
        Ok(GameEvent::IngredientsPlaced { ingredients })
    }

    fn do_cook(&mut self, point: &InteractionPointDef) -> Result<GameEvent, ActionError> {
        let station_id = self.target_station_id(point)?.to_string();
        match self.stations.get(&station_id) {
            Some(StationState::Stove { item: None, .. }) => {}
            Some(StationState::Stove {
                item: Some(item), ..
            }) => {
                return Err(if item.cooked {
                    ActionError::StoveHasCookedDish
                } else {
                    ActionError::CookingInProgress
                });
            }
            _ => return Err(ActionError::MissingTarget),
        }
        let Some(prep_id) = self.prep_chopped_id() else {
            return Err(ActionError::NeedChoppedIngredients);
        };
        let ingredients = match self.stations.get_mut(&prep_id) {
            Some(StationState::Prep { item, progress }) => {
                let taken = item.take().expect("prep item exists");
                *progress = 0;
                taken.ingredients
            }
            _ => return Err(ActionError::NeedChoppedIngredients),
        };
        *self.stations.get_mut(&station_id).expect("checked above") = StationState::Stove {
            item: Some(WokItem {
                ingredients: ingredients.clone(),
                cooked: false,
            }),
            progress: 0,
        };
        Ok(GameEvent::CookingStarted { ingredients })
    }

    fn do_plate(&mut self, point: &InteractionPointDef) -> Result<GameEvent, ActionError> {
        let station_id = self.target_station_id(point)?.to_string();
        if !matches!(self.stations.get(&station_id), Some(StationState::Serving)) {
            return Err(ActionError::MissingTarget);
        }
        if self.player.carried_dish.is_some() {
            return Err(ActionError::HandsBusy);
        }
        let Some(stove_id) = self.stove_id() else {
            return Err(ActionError::NothingToCook);
        };
        let ingredients = match self.stations.get(&stove_id) {
            Some(StationState::Stove {
                item: Some(item), ..
            }) => {
                if !item.cooked {
                    return Err(ActionError::NotCookedYet);
                }
                item.ingredients.clone()
            }
            _ => return Err(ActionError::NothingToCook),
        };
        let recipe =
            generate_recipe(&ingredients).map_err(|err| ActionError::Recipe(err.to_string()))?;
        let name = recipe.name.clone();
        self.last_recipe = Some(recipe.clone());
        self.player.carried_dish = Some(PlatedDish {
            recipe,
            plated_tick: self.tick,
        });
        *self.stations.get_mut(&stove_id).expect("checked above") = StationState::Stove {
            item: None,
            progress: 0,
        };
        Ok(GameEvent::DishPlated { name })
    }

    fn do_serve(&mut self, point: &InteractionPointDef) -> Result<GameEvent, ActionError> {
        let table_id = point.target_id.clone().ok_or(ActionError::MissingTarget)?;
        let dish = self
            .player
            .carried_dish
            .take()
            .ok_or(ActionError::DishNotCarried)?;
        let name = dish.recipe.name.clone();
        self.table_dishes.push((table_id.clone(), dish));
        Ok(GameEvent::DishServed { name, table_id })
    }

    fn do_sit(&mut self, point: &InteractionPointDef) -> Result<GameEvent, ActionError> {
        let table_id = point.target_id.clone().ok_or(ActionError::MissingTarget)?;
        let table = self
            .map
            .table(&table_id)
            .ok_or(ActionError::MissingTarget)?
            .clone();
        let seat = table
            .seats
            .iter()
            .min_by(|a, b| {
                let da = Vec3::from_array(a.position).distance(self.player.position);
                let db = Vec3::from_array(b.position).distance(self.player.position);
                da.partial_cmp(&db)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.id.cmp(&b.id))
            })
            .ok_or(ActionError::NoInteractableInRange {
                position: self.player.position.to_array(),
            })?
            .clone();
        self.player.pre_seat_position = Some(self.player.position);
        self.player.position = Vec3::from_array(seat.position);
        self.player.yaw = seat.yaw_deg.to_radians();
        let seat_id = format!("{table_id}/{}", seat.id);
        self.player.seated = Some(seat_id.clone());
        Ok(GameEvent::Seated { seat_id })
    }

    fn do_toast(&mut self) -> Result<GameEvent, ActionError> {
        if self.player.seated.is_none() {
            return Err(ActionError::NotSeated);
        }
        if self.toast_cooldown > 0 {
            return Err(ActionError::ToastCooldown);
        }
        self.toast_cooldown = TOAST_COOLDOWN_TICKS;
        let table_id = self
            .player
            .seated
            .as_ref()
            .and_then(|s| s.split('/').next())
            .unwrap_or_default()
            .to_string();
        let event = GameEvent::Toast { table_id };
        self.record(std::slice::from_ref(&event));
        Ok(event)
    }

    /// List of display names for ingredients currently carried.
    pub fn carried_names(&self) -> Vec<&'static str> {
        self.player
            .carried
            .iter()
            .map(|k| k.display_name())
            .collect()
    }

    /// Canonical textual state used for deterministic replay hashing.
    pub fn state_canonical(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("tick={};", self.tick));
        out.push_str(&format!(
            "player=({:.6},{:.6},{:.6}) yaw={:.6} carried={:?} dish={} seated={:?};",
            self.player.position.x,
            self.player.position.y,
            self.player.position.z,
            self.player.yaw,
            self.player.carried,
            self.player
                .carried_dish
                .as_ref()
                .map(|d| d.recipe.id.as_str())
                .unwrap_or("-"),
            self.player.seated,
        ));
        for (id, state) in &self.stations {
            out.push_str(&format!("station:{id}={state:?};"));
        }
        for (table, dish) in &self.table_dishes {
            out.push_str(&format!("dish:{table}={};", dish.recipe.id));
        }
        out.push_str(&format!("log={:?};", self.log));
        out
    }

    /// Deterministic SHA-256 fingerprint (64 hex chars) used for replay verification.
    pub fn state_fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(self.state_canonical().as_bytes());
        hex::encode(hasher.finalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn map() -> MapDefinition {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        MapDefinition::load(root.join("maps/basic_kitchen.json")).unwrap()
    }

    fn sim() -> KitchenSim {
        KitchenSim::new(map())
    }

    /// Walk to a target point using the nav grid, advancing fixed ticks.
    fn walk_to(sim: &mut KitchenSim, target: Vec3, max_ticks: usize) -> bool {
        let dt = 1.0 / 30.0;
        let path = {
            let nav = sim.nav();
            nav.find_path(sim.player.position, target)
        };
        let Some(waypoints) = path else {
            return false;
        };
        for waypoint in waypoints {
            for _ in 0..max_ticks {
                let delta = waypoint - sim.player.position;
                let dist = Vec2::new(delta.x, delta.z).length();
                if dist < 0.08 {
                    break;
                }
                let yaw = (-delta.x).atan2(-delta.z);
                sim.set_yaw(yaw);
                sim.apply_move_input(Vec2::new(0.0, 1.0), dt);
                sim.tick();
            }
        }
        let delta = target - sim.player.position;
        Vec2::new(delta.x, delta.z).length() < 0.35
    }

    /// Convenience: stand near the interaction point (offset towards a free spot).
    fn walk_near(sim: &mut KitchenSim, point_id: &str) -> Vec3 {
        let point = sim.map.interaction_point(point_id).unwrap().clone();
        let target = Vec3::from_array(point.position);
        // Find a free spot within the point's radius, closest to the current position.
        let colliders = sim.colliders().to_vec();
        let body = PlayerBody::default();
        let mut best: Option<Vec3> = None;
        let mut best_dist = f32::INFINITY;
        for ring in [0.0f32, 0.35, 0.55, 0.75, 0.95, 1.15] {
            for step in 0..24 {
                let angle = step as f32 / 24.0 * std::f32::consts::TAU;
                let candidate = Vec3::new(
                    target.x + angle.cos() * ring,
                    0.0,
                    target.z + angle.sin() * ring,
                );
                if candidate.distance(target) > point.radius - 0.05 {
                    continue;
                }
                let probe = body.aabb(candidate);
                if colliders.iter().any(|c| probe.intersects(c)) {
                    continue;
                }
                let d = candidate.distance(sim.player.position);
                if d < best_dist {
                    best_dist = d;
                    best = Some(candidate);
                }
            }
            if best.is_some() {
                break;
            }
        }
        let spot = best.expect("interaction point has a standing spot");
        // Prefer a spot where the target point is the nearest interaction point.
        let target_point = sim.map.interaction_point(point_id).unwrap().clone();
        let mut preferred: Option<Vec3> = None;
        'outer: for ring in [0.35f32, 0.55, 0.75, 0.95, 1.15] {
            for step in 0..32 {
                let angle = step as f32 / 32.0 * std::f32::consts::TAU;
                let candidate = Vec3::new(
                    target.x + angle.cos() * ring,
                    0.0,
                    target.z + angle.sin() * ring,
                );
                if candidate.distance(target) > target_point.radius - 0.05 {
                    continue;
                }
                let probe = body.aabb(candidate);
                if colliders.iter().any(|c| probe.intersects(c)) {
                    continue;
                }
                let mut best_point: Option<(f32, &str)> = None;
                for p in &sim.map.interaction_points {
                    let pp = Vec3::from_array(p.position);
                    let d = Vec2::new(pp.x - candidate.x, pp.z - candidate.z).length();
                    if d <= p.radius + 0.05 {
                        let better = match best_point {
                            None => true,
                            Some((bd, bid)) => {
                                d < bd - 1e-6 || ((d - bd).abs() <= 1e-6 && p.id.as_str() < bid)
                            }
                        };
                        if better {
                            best_point = Some((d, p.id.as_str()));
                        }
                    }
                }
                if best_point.map(|(_, id)| id == point_id).unwrap_or(false) {
                    preferred = Some(candidate);
                    break 'outer;
                }
            }
        }
        let spot = preferred.unwrap_or(spot);
        assert!(
            walk_to(sim, spot, 800),
            "cannot walk to {point_id} at {spot:?}"
        );
        spot
    }

    #[test]
    fn full_cooking_loop_pick_chop_cook_plate_serve_sit_toast() {
        let mut sim = sim();
        // Pick cabbage and tofu at the pantry.
        walk_near(&mut sim, "pick_pantry");
        sim.select_ingredient(IngredientKind::Cabbage);
        assert_eq!(
            sim.interact().unwrap(),
            GameEvent::IngredientPicked {
                kind: IngredientKind::Cabbage
            }
        );
        sim.select_ingredient(IngredientKind::Tofu);
        assert_eq!(
            sim.interact().unwrap(),
            GameEvent::IngredientPicked {
                kind: IngredientKind::Tofu
            }
        );

        // Place on prep table.
        walk_near(&mut sim, "chop_prep");
        let placed = sim.interact().unwrap();
        assert!(matches!(placed, GameEvent::IngredientsPlaced { .. }));
        // Cannot place again while chopping.
        assert_eq!(sim.interact().unwrap_err(), ActionError::ChoppingInProgress);
        // Advance ticks until chopped.
        let mut chopped = false;
        for _ in 0..CHOP_TICKS + 2 {
            for event in sim.tick() {
                if matches!(event, GameEvent::Chopped { .. }) {
                    chopped = true;
                    assert_eq!(event.sound(), Some("chop"));
                }
            }
        }
        assert!(chopped, "chopping should complete after {CHOP_TICKS} ticks");

        // Move to stove and cook.
        walk_near(&mut sim, "cook_stove");
        let started = sim.interact().unwrap();
        assert!(matches!(started, GameEvent::CookingStarted { .. }));
        assert_eq!(sim.interact().unwrap_err(), ActionError::CookingInProgress);
        let mut cooked = false;
        for _ in 0..COOK_TICKS + 2 {
            for event in sim.tick() {
                if matches!(event, GameEvent::Cooked { .. }) {
                    cooked = true;
                    assert_eq!(event.sound(), Some("sizzle"));
                }
            }
        }
        assert!(cooked);

        // Plate at serving counter.
        walk_near(&mut sim, "plate_counter");
        let plated = sim.interact().unwrap();
        let name = match plated {
            GameEvent::DishPlated { name } => name,
            other => panic!("unexpected {:?}", other),
        };
        assert_eq!(name, "白菜豆腐清炖");
        assert_eq!(sim.interact().unwrap_err(), ActionError::HandsBusy);

        // Serve at the table.
        walk_near(&mut sim, "serve_table_1");
        let served = sim.interact().unwrap();
        assert!(matches!(served, GameEvent::DishServed { .. }));
        assert_eq!(sim.table_dishes.len(), 1);
        assert_eq!(sim.table_dishes[0].1.recipe.name, name);

        // Sit at north seat and toast.
        walk_near(&mut sim, "sit_north");
        let seated = sim.interact().unwrap();
        assert!(matches!(seated, GameEvent::Seated { .. }));
        assert!(sim.player.seated.is_some());
        let toast = sim.interact().unwrap();
        assert!(matches!(toast, GameEvent::Toast { .. }));
        assert_eq!(toast.sound(), Some("clink"));
        // Cooldown blocks repeated toasts, then expires.
        assert_eq!(sim.interact().unwrap_err(), ActionError::ToastCooldown);
        for _ in 0..TOAST_COOLDOWN_TICKS {
            sim.tick();
        }
        assert!(matches!(sim.interact().unwrap(), GameEvent::Toast { .. }));
        // Moving stands the chef up.
        sim.apply_move_input(Vec2::new(0.0, 1.0), 0.1);
        assert!(sim.player.seated.is_none());
    }

    #[test]
    fn invalid_actions_are_rejected_without_penalty() {
        let mut sim = sim();
        // Nothing nearby at spawn? Spawn is inside kitchen, maybe no point in range.
        assert!(matches!(
            sim.interact(),
            Err(ActionError::NoInteractableInRange { .. })
        ));
        // At prep table with empty hands.
        walk_near(&mut sim, "chop_prep");
        assert_eq!(sim.interact().unwrap_err(), ActionError::NothingToPlace);
        // At stove without chopped ingredients.
        walk_near(&mut sim, "cook_stove");
        assert_eq!(
            sim.interact().unwrap_err(),
            ActionError::NeedChoppedIngredients
        );
        // Plate with nothing cooked.
        walk_near(&mut sim, "plate_counter");
        assert_eq!(sim.interact().unwrap_err(), ActionError::NothingToCook);
        // Serve without a dish.
        walk_near(&mut sim, "serve_table_1");
        assert_eq!(sim.interact().unwrap_err(), ActionError::DishNotCarried);
        // Failed actions do not advance time or mutate state (no timers/penalties).
        let tick_before = sim.tick;
        assert_eq!(sim.interact().unwrap_err(), ActionError::DishNotCarried);
        assert_eq!(sim.tick, tick_before);
        assert!(sim.player.carried.is_empty());
    }

    #[test]
    fn carried_cap_is_enforced() {
        let mut sim = sim();
        walk_near(&mut sim, "pick_pantry");
        for i in 0..MAX_CARRIED {
            sim.select_ingredient(IngredientKind::ALL[i]);
            assert!(sim.interact().is_ok());
        }
        sim.select_ingredient(IngredientKind::Chili);
        assert_eq!(sim.interact().unwrap_err(), ActionError::CarriedFull);
    }

    #[test]
    fn simulation_is_deterministic_for_same_inputs() {
        fn run() -> String {
            let mut sim = sim();
            walk_near(&mut sim, "pick_pantry");
            sim.select_ingredient(IngredientKind::Cabbage);
            sim.interact().unwrap();
            walk_near(&mut sim, "chop_prep");
            sim.interact().unwrap();
            for _ in 0..60 {
                sim.tick();
            }
            walk_near(&mut sim, "cook_stove");
            sim.interact().unwrap();
            for _ in 0..70 {
                sim.tick();
            }
            walk_near(&mut sim, "plate_counter");
            sim.interact().unwrap();
            walk_near(&mut sim, "serve_table_1");
            sim.interact().unwrap();
            walk_near(&mut sim, "sit_north");
            sim.interact().unwrap();
            sim.interact().unwrap();
            sim.state_fingerprint()
        }
        let a = run();
        let b = run();
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn event_messages_are_free_of_scores() {
        let messages = [
            GameEvent::IngredientPicked {
                kind: IngredientKind::Tofu,
            }
            .message(),
            GameEvent::Chopped {
                ingredients: vec![IngredientKind::Tofu],
            }
            .message(),
            GameEvent::Cooked {
                ingredients: vec![IngredientKind::Tofu],
            }
            .message(),
            GameEvent::DishPlated {
                name: "白玉清炖".into(),
            }
            .message(),
            GameEvent::DishServed {
                name: "白玉清炖".into(),
                table_id: "table_1".into(),
            }
            .message(),
            GameEvent::Seated {
                seat_id: "table_1/north".into(),
            }
            .message(),
            GameEvent::StoodUp.message(),
            GameEvent::Toast {
                table_id: "table_1".into(),
            }
            .message(),
        ];
        for message in messages {
            assert!(
                !message.contains('分'),
                "message mentions scores: {message}"
            );
            assert!(
                !message.contains('%'),
                "message mentions percent: {message}"
            );
        }
    }
}
