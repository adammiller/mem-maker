//! The catalog's vocabulary: media kinds, time provenance and the photo record.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What sort of file a row describes. Videos never reach the index; `Other` exists so that a future
/// format can be recognised and skipped deliberately rather than by accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Jpeg,
    Heic,
    Tiff,
    Png,
    Webp,
    Raw,
    Other,
}

impl MediaKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Heic => "heic",
            Self::Tiff => "tiff",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Raw => "raw",
            Self::Other => "other",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "jpeg" => Self::Jpeg,
            "heic" => Self::Heic,
            "tiff" => Self::Tiff,
            "png" => Self::Png,
            "webp" => Self::Webp,
            "raw" => Self::Raw,
            "other" => Self::Other,
            _ => return None,
        })
    }
}

/// Where a photo's timestamp came from. Anything other than the two EXIF variants is an estimate and
/// is surfaced in the report, because a wrong time breaks bucketing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeSource {
    /// `EXIF DateTimeOriginal`, with `OffsetTimeOriginal` when present.
    ExifOriginal,
    /// `EXIF CreateDate`, or IFD0 `DateTime` when `DateTimeOriginal` is missing.
    ExifCreate,
    /// A date parsed out of the file name.
    Filename,
    /// The file's modification time.
    Mtime,
    /// Supplied by Synology Photos rather than the file.
    Synology,
}

impl TimeSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExifOriginal => "exif_original",
            Self::ExifCreate => "exif_create",
            Self::Filename => "filename",
            Self::Mtime => "mtime",
            Self::Synology => "synology",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "exif_original" => Self::ExifOriginal,
            "exif_create" => Self::ExifCreate,
            "filename" => Self::Filename,
            "mtime" => Self::Mtime,
            "synology" => Self::Synology,
            _ => return None,
        })
    }

    /// Whether the value came from the file's own EXIF rather than a guess.
    #[must_use]
    pub const fn is_exif(self) -> bool {
        matches!(self, Self::ExifOriginal | Self::ExifCreate)
    }
}

/// One row of the catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct Photo {
    /// Stable row id; survives a rename or a move.
    pub id: i64,
    /// blake3 of size plus the head and tail of the file. Used to recognise a moved file without
    /// reading all of it.
    pub fingerprint: [u8; 16],
    /// Set only when two fingerprints collide and the files must be told apart.
    pub full_hash: Option<[u8; 32]>,
    /// Relative to the library root, with forward slashes.
    pub path: String,
    /// Parent directory, as a relative path. Empty for the root.
    pub dir: String,
    pub size: u64,
    pub mtime: i64,
    pub kind: MediaKind,
    /// The instant, when it is known.
    pub captured_at_utc: Option<DateTime<Utc>>,
    /// The wall clock, when EXIF or the file name gives a time but no offset.
    pub captured_local: Option<String>,
    pub utc_offset_min: Option<i16>,
    pub time_source: TimeSource,
    pub width: u32,
    pub height: u32,
    pub orientation: u16,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub gps: Option<(f64, f64)>,
    /// A PNG with no camera that isn't screen-sized. Flagged, still part of runs.
    pub screenshot_suspect: bool,
    /// A PNG at a known screen size with no camera. Excluded from picks, still counted in the loss
    /// table so a misclassification is visible.
    pub is_screenshot: bool,
    pub indexed_at: i64,
    /// Set when the file disappeared; the row is kept so its history survives.
    pub missing_since: Option<i64>,
}

impl Photo {
    /// The instant to bucket on. Files with a wall clock but no offset fall back to treating that
    /// wall clock as UTC, which keeps a single timeline; `utc_offset_min == None` is what marks the
    /// estimate for the report.
    #[must_use]
    pub fn bucket_instant(&self) -> Option<DateTime<Utc>> {
        self.captured_at_utc.or_else(|| {
            self.captured_local
                .as_deref()
                .and_then(|local| {
                    chrono::NaiveDateTime::parse_from_str(local, "%Y-%m-%dT%H:%M:%S").ok()
                })
                .and_then(|naive| naive.and_utc().into())
        })
    }
}
