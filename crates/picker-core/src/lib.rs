//! Core picker logic: catalog, bucketing, stacking, quality, picking and evaluation.
//!
//! This crate is deliberately free of UI, network and platform-specific code, so every pipeline
//! stage can be exercised on a laptop with no NAS and no API key. It is filled in from M1 onward;
//! M0 only establishes the workspace and the fixture tooling.

/// The index schema version this build expects. Real migrations arrive with the index in M1.
pub const SCHEMA_VERSION: u32 = 0;
