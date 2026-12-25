// SPDX-License-Identifier: Apache-2.0
//! Deterministic PRNG (xoshiro256** seeded by SplitMix64) for simulation and
//! procedural asset generation.

/// Deterministic xoshiro256** random number generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rng {
    state: [u64; 4],
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl Rng {
    /// Seed the generator from a single 64-bit seed.
    pub fn seed(seed: u64) -> Self {
        let mut s = seed;
        let state = [
            splitmix64(&mut s),
            splitmix64(&mut s),
            splitmix64(&mut s),
            splitmix64(&mut s),
        ];
        Self { state }
    }

    /// Derive an independent deterministic stream from this generator's seed space.
    pub fn fork(&self, stream: u64) -> Self {
        Self::seed(self.state[0] ^ stream.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    /// Reconstruct a generator from raw state (used for save/restore).
    pub fn from_state(state: [u64; 4]) -> Self {
        assert!(state != [0; 4], "xoshiro256** state must not be all zero");
        Self { state }
    }

    pub fn state(&self) -> [u64; 4] {
        self.state
    }

    pub fn next_u64(&mut self) -> u64 {
        let result = self.state[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.state[1] << 17;

        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= t;
        self.state[3] = self.state[3].rotate_left(45);

        result
    }

    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// Uniform float in `[0, 1)` with 24 bits of precision.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / 16_777_216.0
    }

    /// Uniform float in `[min, max)`.
    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next_f32()
    }

    /// Uniform integer in `[0, bound)` using multiply-high (no modulo bias).
    pub fn range_u32(&mut self, bound: u32) -> u32 {
        if bound == 0 {
            return 0;
        }
        ((u128::from(self.next_u32()) * u128::from(bound)) >> 32) as u32
    }

    /// Uniform integer in `[min, max]`.
    pub fn range_i32(&mut self, min: i32, max: i32) -> i32 {
        if max <= min {
            return min;
        }
        let span = (i64::from(max) - i64::from(min) + 1) as u32;
        min + self.range_u32(span) as i32
    }

    pub fn chance(&mut self, probability: f32) -> bool {
        self.next_f32() < probability
    }

    /// Fill a byte slice with deterministic random bytes.
    pub fn fill_bytes(&mut self, out: &mut [u8]) {
        let mut chunks = out.chunks_exact_mut(8);
        for chunk in &mut chunks {
            chunk.copy_from_slice(&self.next_u64().to_le_bytes());
        }
        let remainder = chunks.into_remainder();
        if !remainder.is_empty() {
            let bytes = self.next_u64().to_le_bytes();
            remainder.copy_from_slice(&bytes[..remainder.len()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_sequence() {
        let mut a = Rng::seed(42);
        let mut b = Rng::seed(42);
        let mut c = Rng::seed(43);
        let mut differs = false;
        for _ in 0..64 {
            let x = a.next_u64();
            let y = b.next_u64();
            assert_eq!(x, y);
            if x != c.next_u64() {
                differs = true;
            }
        }
        assert!(
            differs,
            "different seeds must not produce identical streams"
        );
    }

    #[test]
    fn known_reference_vector() {
        // Regression guard: this sequence must never change or baked assets change.
        let mut rng = Rng::seed(42);
        let values: Vec<u64> = (0..4).map(|_| rng.next_u64()).collect();
        assert_eq!(
            values,
            vec![
                1546998764402558742,
                6990951692964543102,
                12544586762248559009,
                17057574109182124193
            ]
        );
    }

    #[test]
    fn ranges_are_in_bounds() {
        let mut rng = Rng::seed(7);
        for _ in 0..10_000 {
            let f = rng.next_f32();
            assert!((0.0..1.0).contains(&f));
            let r = rng.range_f32(-2.0, 3.0);
            assert!((-2.0..3.0).contains(&r));
            let i = rng.range_u32(10);
            assert!(i < 10);
            let j = rng.range_i32(-5, 5);
            assert!((-5..=5).contains(&j));
        }
    }

    #[test]
    fn fork_is_independent_and_reproducible() {
        let root = Rng::seed(100);
        let mut a = root.fork(1);
        let mut b = root.fork(2);
        assert_eq!(root.fork(1), a);
        assert_ne!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn fill_bytes_is_deterministic() {
        let mut a = [0u8; 13];
        let mut b = [0u8; 13];
        Rng::seed(5).fill_bytes(&mut a);
        Rng::seed(5).fill_bytes(&mut b);
        assert_eq!(a, b);
        assert_ne!(a, [0u8; 13]);
    }
}
