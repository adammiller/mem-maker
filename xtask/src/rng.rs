//! Deterministic pseudo-randomness for fixture generation.
//!
//! Nothing here is cryptographic and nothing is seeded from the clock: the same seed always
//! produces the same values, which is what makes `cargo xtask gen-fixtures` reproducible.

/// A stateless mixer. `mix(seed, a, b)` depends only on its inputs, so per-pixel noise does not
/// depend on iteration order (and therefore not on image dimensions either).
#[must_use]
pub fn mix(seed: u64, a: u64, b: u64) -> u64 {
    let mut z =
        seed ^ a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// A value in `0..=255` taken from the high bits of a mixed value.
#[must_use]
pub fn byte(x: u64) -> i32 {
    ((x >> 40) & 0xFF) as i32
}

/// A small sequential generator, for values that are not naturally per-pixel (blob placement).
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// Seed the generator. A zero seed is remapped so the state can never be stuck at zero.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self(seed ^ 0x2545_F491_4F6C_DD1D)
    }

    /// Next 64 bits of state.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = mix(self.0, 0, 0);
        self.0
    }

    /// A value in `lo..hi`, with `lo` returned unchanged when the range is empty.
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        let span = u64::try_from(hi - lo).unwrap_or(1);
        lo + i32::try_from((self.next_u64() >> 16) % span).unwrap_or(0)
    }
}
