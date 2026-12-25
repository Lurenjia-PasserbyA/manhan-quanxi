// SPDX-License-Identifier: Apache-2.0
//! Game rules: ingredients, recipe combination, kitchen interaction loop,
//! shared layout metrics and navigation helpers. Pure logic, no rendering.

pub mod ambient;
pub mod collection;
pub mod festival;
pub mod ingredient;
pub mod kitchen;
pub mod layout;
pub mod nav;
pub mod recipe;
pub mod room;

pub use ambient::{AmbientNpc, AmbientSim, AmbientState, AMBIENT_STATES};
pub use collection::{
    CollectionBook, CollectionEntry, CollectionError, COLLECTION_TYPES, MAX_COLLECTION_ID_CHARS,
    MAX_COLLECTION_LABEL_CHARS,
};
pub use festival::{
    FestivalCatalog, FestivalDef, FestivalError, FESTIVAL_SCHEMA, MAX_UPCOMING_FESTIVALS,
    OFFICIAL_FESTIVALS_JSON,
};
pub use ingredient::{DescriptorCategory, DescriptorTag, IngredientCategory, IngredientKind};
pub use kitchen::{
    ActionError, GameEvent, KitchenSim, PlatedDish, PlayerState, PrepItem, StationState, WokItem,
    CHOP_TICKS, COOK_TICKS, MAX_CARRIED, PLAYER_SPEED, TOAST_COOLDOWN_TICKS,
};
pub use layout::{
    build_colliders, station_aabb, station_size, station_top, SEAT_HEIGHT, TABLE_COLLIDER_HALF,
    TABLE_HEIGHT, TABLE_TOP_RADIUS, WALL_THICKNESS,
};
pub use nav::NavGrid;
pub use recipe::{
    generate_recipe, validate_descriptive_tag, CookingStep, CookingStyle, Recipe, RecipeBlueprint,
    RecipeError, RecipeTagGroup, MAX_BLUEPRINT_TAGS, MAX_RECIPE_INGREDIENTS, MAX_TAG_CHARS,
};
pub use room::{
    skin_def, theme_def, AtmosphereEvent, InteractOutcome, JoinedPlayer, MoveInput,
    ReconnectedPlayer, RoomError, RoomPlayer, RoomSim, RoomView, SkinDef, ThemeDef, BANQUET_KINDS,
    BANQUET_PLAYER_COOLDOWN_TICKS, BANQUET_ROOM_COOLDOWN_TICKS, DEFAULT_AOI_MAX_ENTITIES,
    DEFAULT_AOI_RADIUS, DEFAULT_MAX_PLAYERS, DEFAULT_RECONNECT_TICKS, FIXED_DT,
    MAX_ATMOSPHERE_HISTORY, MAX_PLAYER_NAME_CHARS, MAX_ROOM_PLAYERS, SKINS, THEMES,
};
