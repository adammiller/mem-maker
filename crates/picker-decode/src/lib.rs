//! Preview sources and decoder backends.
//!
//! The library never waits for an original. A preview is served from the Mac's cache when it is
//! there, otherwise produced from the cheapest source available — a preview embedded in the file
//! before a full decode, and a full decode only when nothing smaller exists.

pub mod cache;
pub mod decode;
pub mod embedded;
pub mod orientation;
pub mod queue;

pub use cache::{PreviewCache, PreviewOrigin, PreviewOutcome};
pub use decode::{Decoder, DecoderChain, ImageDecoder};
pub use orientation::apply as apply_orientation;
pub use queue::{Job, Priority, WarmingQueue};

use serde::{Deserialize, Serialize};

/// Which cached rendition a caller wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewSize {
    /// About 320 px on the long edge. Contact sheet and scrolling grids.
    Grid,
    /// About 1,280 px on the long edge. Scoring, the model's images, full-screen review.
    Working,
}

impl PreviewSize {
    #[must_use]
    pub const fn long_edge(self) -> u32 {
        match self {
            Self::Grid => 320,
            Self::Working => 1280,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Working => "working",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "grid" => Self::Grid,
            "working" => Self::Working,
            _ => return None,
        })
    }
}
