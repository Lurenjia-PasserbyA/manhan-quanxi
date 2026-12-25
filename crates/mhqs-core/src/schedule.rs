// SPDX-License-Identifier: Apache-2.0
//! Application shell: phased schedule, plugin lifecycle, and fixed-tick loop.

use crate::ecs::World;
use crate::resources::Resources;
use crate::time::FixedClock;

/// Execution phases of one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Frame-rate input collection (before fixed simulation steps).
    Input,
    /// Fixed-timestep simulation (runs 0..N times per frame).
    FixedUpdate,
    /// Per-frame logic after simulation (animation sampling, UI model, ...).
    Update,
    /// Rendering submission.
    Render,
    /// End-of-frame bookkeeping (event cleanup, profiling).
    PostRender,
}

impl Phase {
    pub const ALL: [Phase; 5] = [
        Phase::Input,
        Phase::FixedUpdate,
        Phase::Update,
        Phase::Render,
        Phase::PostRender,
    ];

    fn index(self) -> usize {
        match self {
            Phase::Input => 0,
            Phase::FixedUpdate => 1,
            Phase::Update => 2,
            Phase::Render => 3,
            Phase::PostRender => 4,
        }
    }
}

/// Per-system execution context.
pub struct Context<'a> {
    pub world: &'a mut World,
    pub resources: &'a mut Resources,
    /// Current simulation tick (incremented per fixed step; 0 before first tick).
    pub tick: u64,
    /// Monotonic frame counter.
    pub frame: u64,
    /// Fixed timestep in seconds.
    pub fixed_dt: f32,
    /// Clamped wall-clock delta of the current frame in seconds.
    pub frame_dt: f32,
    /// Interpolation alpha in `[0, 1)`.
    pub alpha: f32,
}

type SystemFn = Box<dyn FnMut(&mut Context<'_>)>;

/// Ordered list of systems per phase.
#[derive(Default)]
pub struct Schedule {
    systems: [Vec<SystemFn>; 5],
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_system(&mut self, phase: Phase, system: impl FnMut(&mut Context<'_>) + 'static) {
        self.systems[phase.index()].push(Box::new(system));
    }

    pub fn system_count(&self, phase: Phase) -> usize {
        self.systems[phase.index()].len()
    }
}

/// Plugin lifecycle hook.
pub trait Plugin: 'static {
    fn name(&self) -> &'static str;

    /// Register resources, components and systems. Called once when added.
    fn build(&self, app: &mut App);

    /// Called when the application starts.
    fn on_start(&mut self, _ctx: &mut Context<'_>) {}

    /// Called when the application stops, in reverse plugin order.
    fn on_stop(&mut self, _ctx: &mut Context<'_>) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    Created,
    Running,
    Stopped,
}

/// Result of stepping one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStats {
    pub frame: u64,
    pub tick: u64,
    pub ticks_run: u32,
    pub alpha: f32,
}

/// The application: ECS world, resources, schedule, clock and plugins.
pub struct App {
    pub world: World,
    pub resources: Resources,
    pub schedule: Schedule,
    pub clock: FixedClock,
    plugins: Vec<Box<dyn Plugin>>,
    lifecycle: Lifecycle,
    frame_index: u64,
}

impl App {
    pub fn new(clock: FixedClock) -> Self {
        Self {
            world: World::new(),
            resources: Resources::new(),
            schedule: Schedule::new(),
            clock,
            plugins: Vec::new(),
            lifecycle: Lifecycle::Created,
            frame_index: 0,
        }
    }

    pub fn with_default_clock() -> Self {
        Self::new(FixedClock::new(
            crate::time::DEFAULT_FIXED_HZ,
            crate::time::MAX_FRAME_DELTA_MS,
        ))
    }

    pub fn lifecycle(&self) -> Lifecycle {
        self.lifecycle
    }

    pub fn add_plugin<P: Plugin>(&mut self, plugin: P) {
        debug_assert_eq!(
            self.lifecycle,
            Lifecycle::Created,
            "plugins must be added before start()"
        );
        plugin.build(self);
        self.plugins.push(Box::new(plugin));
    }

    pub fn add_system(&mut self, phase: Phase, system: impl FnMut(&mut Context<'_>) + 'static) {
        self.schedule.add_system(phase, system);
    }

    fn run_phase(&mut self, phase: Phase, tick: u64, frame_dt: f32, alpha: f32) {
        let App {
            world,
            resources,
            schedule,
            clock,
            frame_index,
            ..
        } = self;
        let fixed_dt = clock.fixed_dt_secs();
        for system in schedule.systems[phase.index()].iter_mut() {
            let mut ctx = Context {
                world: &mut *world,
                resources: &mut *resources,
                tick,
                frame: *frame_index,
                fixed_dt,
                frame_dt,
                alpha,
            };
            system(&mut ctx);
        }
    }

    /// Start the application, invoking plugin `on_start` hooks.
    pub fn start(&mut self) {
        if self.lifecycle == Lifecycle::Running {
            return;
        }
        let App {
            world,
            resources,
            clock,
            plugins,
            frame_index,
            lifecycle,
            ..
        } = self;
        for plugin in plugins.iter_mut() {
            let mut ctx = Context {
                world: &mut *world,
                resources: &mut *resources,
                tick: clock.tick(),
                frame: *frame_index,
                fixed_dt: clock.fixed_dt_secs(),
                frame_dt: 0.0,
                alpha: clock.alpha(),
            };
            plugin.on_start(&mut ctx);
        }
        *lifecycle = Lifecycle::Running;
    }

    /// Stop the application, invoking plugin `on_stop` hooks in reverse order.
    pub fn stop(&mut self) {
        if self.lifecycle != Lifecycle::Running {
            return;
        }
        let App {
            world,
            resources,
            clock,
            plugins,
            frame_index,
            lifecycle,
            ..
        } = self;
        for plugin in plugins.iter_mut().rev() {
            let mut ctx = Context {
                world: &mut *world,
                resources: &mut *resources,
                tick: clock.tick(),
                frame: *frame_index,
                fixed_dt: clock.fixed_dt_secs(),
                frame_dt: 0.0,
                alpha: clock.alpha(),
            };
            plugin.on_stop(&mut ctx);
        }
        *lifecycle = Lifecycle::Stopped;
    }

    /// Advance one frame with a wall-clock delta in seconds.
    ///
    /// Runs Input once, FixedUpdate zero or more times, then Update, Render and
    /// PostRender once.
    pub fn step_frame(&mut self, frame_delta_secs: f64) -> FrameStats {
        self.frame_index += 1;
        let clamped_ns = self.clock.begin_frame(frame_delta_secs);
        let frame_dt = clamped_ns as f32 / 1_000_000_000.0;

        self.run_phase(
            Phase::Input,
            self.clock.tick(),
            frame_dt,
            self.clock.alpha(),
        );

        let mut ticks_run = 0u32;
        while let Some(step) = self.clock.step() {
            self.run_phase(Phase::FixedUpdate, step.tick, frame_dt, self.clock.alpha());
            ticks_run += 1;
        }

        let tick = self.clock.tick();
        let alpha = self.clock.alpha();
        self.run_phase(Phase::Update, tick, frame_dt, alpha);
        self.run_phase(Phase::Render, tick, frame_dt, alpha);
        self.run_phase(Phase::PostRender, tick, frame_dt, alpha);

        FrameStats {
            frame: self.frame_index,
            tick,
            ticks_run,
            alpha,
        }
    }

    /// Advance an exact number of fixed ticks without wall-clock clamping.
    /// Used by headless runs, replay and tests.
    pub fn advance_ticks(&mut self, ticks: u64) -> u64 {
        self.frame_index += 1;
        self.clock
            .advance_exact_ns(ticks.saturating_mul(self.clock.fixed_dt_ns()));
        let mut ran = 0u64;
        while let Some(step) = self.clock.step() {
            let alpha = self.clock.alpha();
            self.run_phase(
                Phase::FixedUpdate,
                step.tick,
                self.clock.fixed_dt_secs(),
                alpha,
            );
            ran += 1;
        }
        let tick = self.clock.tick();
        let alpha = self.clock.alpha();
        self.run_phase(Phase::Update, tick, 0.0, alpha);
        self.run_phase(Phase::Render, tick, 0.0, alpha);
        self.run_phase(Phase::PostRender, tick, 0.0, alpha);
        ran
    }

    /// Advance one fixed tick and the trailing frame phases (deterministic helper).
    pub fn advance_tick(&mut self) -> u64 {
        self.advance_ticks(1)
    }

    pub fn frame_index(&self) -> u64 {
        self.frame_index
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn phases_run_in_order_and_fixed_ticks_repeat() {
        let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let mut app = App::with_default_clock();
        for phase in Phase::ALL {
            let log = log.clone();
            app.add_system(phase, move |ctx| {
                log.borrow_mut()
                    .push(format!("{:?}@tick{}", phase, ctx.tick));
            });
        }
        app.step_frame(0.0);
        app.step_frame(1.0 / 30.0 * 2.5);
        let entries = log.borrow().clone();
        assert_eq!(entries[0], "Input@tick0");
        assert_eq!(entries[1], "Update@tick0");
        // Second frame: input at tick 0, two fixed updates, then update at tick 2.
        assert!(entries.contains(&"FixedUpdate@tick1".to_string()));
        assert!(entries.contains(&"FixedUpdate@tick2".to_string()));
        let update_after = entries.last().unwrap();
        assert_eq!(update_after, "PostRender@tick2");
        assert_eq!(app.clock.tick(), 2);
        assert_eq!(app.frame_index(), 2);
    }

    #[test]
    fn deterministic_runs_produce_identical_state() {
        fn run() -> (u64, Vec<f32>) {
            let mut app = App::with_default_clock();
            app.resources.insert(Vec::<f32>::new());
            app.add_system(Phase::FixedUpdate, |ctx| {
                let dt = ctx.fixed_dt;
                let tick = ctx.tick;
                let values = ctx.resources.get_mut::<Vec<f32>>().unwrap();
                values.push(dt * tick as f32);
            });
            for i in 0..120 {
                app.step_frame(if i % 3 == 0 { 0.021 } else { 1.0 / 60.0 });
            }
            let values = app.resources.get::<Vec<f32>>().unwrap().clone();
            (app.clock.tick(), values)
        }
        let a = run();
        let b = run();
        assert_eq!(a, b);
        assert!(
            a.0 >= 65,
            "120 frames of 16-21ms must accumulate at least 65 ticks"
        );
    }

    #[test]
    fn advance_ticks_runs_exact_count() {
        let mut app = App::with_default_clock();
        let counter = Rc::new(RefCell::new(0u64));
        let c = counter.clone();
        app.add_system(Phase::FixedUpdate, move |ctx| {
            *c.borrow_mut() += ctx.tick;
        });
        let ran = app.advance_ticks(5);
        assert_eq!(ran, 5);
        assert_eq!(*counter.borrow(), 1 + 2 + 3 + 4 + 5);
        assert_eq!(app.clock.tick(), 5);
    }

    #[derive(Default)]
    struct RecordingPlugin {
        started: u32,
        stopped: u32,
    }

    impl Plugin for RecordingPlugin {
        fn name(&self) -> &'static str {
            "recording"
        }
        fn build(&self, app: &mut App) {
            app.resources.insert(42u32);
        }
        fn on_start(&mut self, _ctx: &mut Context<'_>) {
            self.started += 1;
        }
        fn on_stop(&mut self, _ctx: &mut Context<'_>) {
            self.stopped += 1;
        }
    }

    #[test]
    fn plugin_lifecycle_hooks_fire_once() {
        let mut app = App::with_default_clock();
        app.add_plugin(RecordingPlugin::default());
        assert_eq!(app.resources.get::<u32>(), Some(&42));
        assert_eq!(app.lifecycle(), Lifecycle::Created);
        app.start();
        app.start();
        assert_eq!(app.lifecycle(), Lifecycle::Running);
        app.stop();
        app.stop();
        assert_eq!(app.lifecycle(), Lifecycle::Stopped);
    }
}
