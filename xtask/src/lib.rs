//! Fixture tooling: deterministic test images and the ground truth that describes them.
//!
//! `cargo xtask gen-fixtures` writes `fixtures/`, `fixtures/expected.json` (what each image really
//! is) and `fixtures/manifest.json` (a checksum of every file, so a dependency bump that changes
//! encoder output fails the test suite instead of quietly churning golden files).
//!
//! Everything generated here is integer arithmetic on purpose: no floats, no clock, no RNG seeded
//! from the environment, so the same commit produces the same bytes on any architecture.

pub mod exif;
pub mod fixtures;
pub mod rng;
pub mod sanitize;
pub mod scene;
pub mod scrub;
pub mod synology;

pub use fixtures::{
    GenerateOptions, expected_json_bytes, fixtures_dir, generate_all, manifest_json_bytes,
    render_committed_assets,
};
