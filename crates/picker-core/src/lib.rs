//! Core picker logic: catalog, bucketing, stacking, quality, picking and evaluation.
//!
//! This crate is deliberately free of UI, network and platform-specific code. It holds the local
//! catalog and the stage that keeps it in sync with the library; every later stage reads the catalog
//! and nothing else, so the pipeline can be re-run and tested without a NAS.

pub mod exifread;
pub mod index;
pub mod model;
pub mod scan;
pub mod source;
pub mod sync;

/// The index schema version this build writes.
pub const SCHEMA_VERSION: u32 = 2;

pub use index::{Folder, Index, IndexStats, PreviewRow};
pub use model::{MediaKind, Photo, TimeSource};
pub use source::{
    DirEntry, EntryKind, EntryMeta, FileRef, LocalFs, Source, SourceReader, default_index_path,
};
pub use sync::{SyncOpts, SyncOutcome, SyncStats, sync};
