// SPDX-License-Identifier: Apache-2.0
//! Fixed-tick clock with integer nanosecond arithmetic for deterministic stepping.

/// Default simulation tick rate (30 Hz).
pub const DEFAULT_FIXED_HZ: u32 = 30;
/// Default maximum frame delta (100 ms) to avoid spiral-of-death after stalls.
pub const MAX_FRAME_DELTA_MS: u32 = 100;

/// One simulation step produced by [`FixedClock::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedStep {
    /// Monotonic tick counter, starting at 1 for the first tick.
    pub tick: u64,
    /// Simulation time at the start of this tick, in nanoseconds.
    pub time_ns: u64,
    /// Fixed timestep length in nanoseconds.
    pub fixed_dt_ns: u64,
}

/// Accumulator-based fixed timestep clock.
///
/// All time is tracked in integer nanoseconds so that the tick schedule only
/// depends on the sequence of frame deltas, never on floating point drift.
#[derive(Debug, Clone)]
pub struct FixedClock {
    fixed_dt_ns: u64,
    max_frame_delta_ns: u64,
    accumulator_ns: u64,
    tick: u64,
    frame: u64,
    last_frame_delta_ns: u64,
}

impl FixedClock {
    /// Create a clock with the given fixed tick rate and max clamped frame delta.
    pub fn new(fixed_hz: u32, max_frame_delta_ms: u32) -> Self {
        assert!(fixed_hz > 0, "fixed_hz must be greater than zero");
        assert!(fixed_hz <= 1000, "fixed_hz must be <= 1000, got {fixed_hz}");
        Self {
            fixed_dt_ns: 1_000_000_000 / u64::from(fixed_hz),
            max_frame_delta_ns: u64::from(max_frame_delta_ms) * 1_000_000,
            accumulator_ns: 0,
            tick: 0,
            frame: 0,
            last_frame_delta_ns: 0,
        }
    }

    /// Begin a frame with a wall-clock delta in seconds. Returns the clamped delta in ns.
    pub fn begin_frame(&mut self, frame_delta_secs: f64) -> u64 {
        let raw_ns = if frame_delta_secs.is_finite() && frame_delta_secs > 0.0 {
            let scaled = (frame_delta_secs * 1_000_000_000.0).round();
            if scaled >= u64::MAX as f64 {
                u64::MAX
            } else {
                scaled as u64
            }
        } else {
            0
        };
        let clamped = raw_ns.min(self.max_frame_delta_ns);
        self.accumulator_ns = self.accumulator_ns.saturating_add(clamped);
        self.frame += 1;
        self.last_frame_delta_ns = clamped;
        clamped
    }

    /// Add an exact amount of simulated time without clamping (for headless runs and tests).
    pub fn advance_exact_ns(&mut self, delta_ns: u64) {
        self.accumulator_ns = self.accumulator_ns.saturating_add(delta_ns);
    }

    /// Produce the next fixed step if the accumulator has enough time.
    pub fn step(&mut self) -> Option<FixedStep> {
        if self.accumulator_ns >= self.fixed_dt_ns {
            self.accumulator_ns -= self.fixed_dt_ns;
            self.tick += 1;
            Some(FixedStep {
                tick: self.tick,
                time_ns: self.tick * self.fixed_dt_ns,
                fixed_dt_ns: self.fixed_dt_ns,
            })
        } else {
            None
        }
    }

    /// Interpolation factor in `[0, 1)` for rendering between ticks.
    pub fn alpha(&self) -> f32 {
        self.accumulator_ns as f32 / self.fixed_dt_ns as f32
    }

    pub fn fixed_dt_ns(&self) -> u64 {
        self.fixed_dt_ns
    }

    pub fn fixed_dt_secs(&self) -> f32 {
        self.fixed_dt_ns as f32 / 1_000_000_000.0
    }

    pub fn fixed_hz(&self) -> u32 {
        (1_000_000_000 / self.fixed_dt_ns) as u32
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    pub fn elapsed_ns(&self) -> u64 {
        self.tick * self.fixed_dt_ns + self.accumulator_ns
    }

    pub fn accumulator_ns(&self) -> u64 {
        self.accumulator_ns
    }

    pub fn last_frame_delta_ns(&self) -> u64 {
        self.last_frame_delta_ns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixty_fps_produces_exactly_30_ticks_per_second() {
        let mut clock = FixedClock::new(30, 100);
        let mut ticks = 0;
        for _ in 0..600 {
            clock.begin_frame(1.0 / 60.0);
            while clock.step().is_some() {
                ticks += 1;
            }
        }
        assert_eq!(ticks, 300);
        assert_eq!(clock.tick(), 300);
        assert_eq!(clock.frame(), 600);
    }

    #[test]
    fn total_tick_determinism() {
        // Two independent clocks fed the same irregular frame deltas must match exactly.
        let deltas = [0.016, 0.033, 0.007, 0.021, 0.1001, 0.001, 0.050, 0.0, -1.0];
        let mut a = FixedClock::new(30, 100);
        let mut b = FixedClock::new(30, 100);
        for _ in 0..200 {
            for d in deltas {
                let ca = a.begin_frame(d);
                let cb = b.begin_frame(d);
                assert_eq!(ca, cb);
                loop {
                    let sa = a.step();
                    let sb = b.step();
                    assert_eq!(sa, sb);
                    if sa.is_none() {
                        break;
                    }
                }
                assert_eq!(a.alpha().to_bits(), b.alpha().to_bits());
            }
        }
        assert_eq!(a.tick(), b.tick());
        assert_eq!(a.elapsed_ns(), b.elapsed_ns());
    }

    #[test]
    fn large_frame_delta_is_clamped() {
        let mut clock = FixedClock::new(30, 100);
        let clamped = clock.begin_frame(10.0);
        assert_eq!(clamped, 100_000_000);
        let mut ticks = 0;
        while clock.step().is_some() {
            ticks += 1;
        }
        assert_eq!(ticks, 3);
    }

    #[test]
    fn alpha_tracks_accumulator_fraction() {
        let mut clock = FixedClock::new(30, 100);
        clock.begin_frame(0.016);
        clock.begin_frame(0.016);
        assert!(clock.step().is_none());
        let alpha = clock.alpha();
        assert!(alpha > 0.0 && alpha < 1.0);
        clock.begin_frame(0.016);
        assert!(clock.step().is_some());
    }

    #[test]
    fn advance_exact_ns_runs_requested_ticks() {
        let mut clock = FixedClock::new(30, 100);
        let step_ns = clock.fixed_dt_ns();
        clock.advance_exact_ns(step_ns * 17);
        let mut ticks = 0;
        while clock.step().is_some() {
            ticks += 1;
        }
        assert_eq!(ticks, 17);
    }

    #[test]
    fn negative_and_nan_deltas_are_ignored() {
        let mut clock = FixedClock::new(30, 100);
        assert_eq!(clock.begin_frame(-0.5), 0);
        assert_eq!(clock.begin_frame(f64::NAN), 0);
        assert_eq!(clock.begin_frame(f64::INFINITY), 0);
        assert!(clock.step().is_none());
    }
}
