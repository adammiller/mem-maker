//! Preview sources and decoder backends.
//!
//! M2 adds the `PreviewSource` chain (Synology thumbnails, embedded previews, full decode) and the
//! `Decoder` implementations for the `image` crate, macOS ImageIO for HEIC, and optionally
//! `libheif-rs`.

/// Which cached rendition a caller wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreviewSize {
    /// About 320 px, 20 to 40 KB. Contact sheet and scrolling grids.
    Grid,
    /// About 1,280 px, a few hundred KB. Scoring, the model's images, full-screen review.
    Working,
}
