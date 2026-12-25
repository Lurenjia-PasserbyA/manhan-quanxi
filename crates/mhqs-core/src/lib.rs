// SPDX-License-Identifier: Apache-2.0
//! Core engine module: game loop, fixed tick, ECS, resources, and scheduling.

pub mod ecs;
pub mod events;
pub mod pool;
pub mod resources;
pub mod rng;
pub mod schedule;
pub mod time;

pub use ecs::{ComponentStore, Entity, World};
pub use events::EventQueue;
pub use pool::ObjectPool;
pub use resources::Resources;
pub use rng::Rng;
pub use schedule::{App, Context, FrameStats, Lifecycle, Phase, Plugin, Schedule};
pub use time::{FixedClock, FixedStep};
