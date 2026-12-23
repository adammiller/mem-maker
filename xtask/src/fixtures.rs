//! The fixture set and the ground truth that describes it.
//!
//! One table drives everything: what each file is, how to make it, and what the picker is expected
//! to conclude about it. `expected.json` is generated from the same table, so the truth and the
//! images cannot drift apart.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{FixedOffset, NaiveDateTime, TimeZone, Utc};
use image::{
    ExtendedColorType, ImageEncoder, RgbImage, codecs::jpeg::JpegEncoder, codecs::png::PngEncoder,
};
use image_hasher::{HashAlg, HasherConfig};
use serde::Serialize;

use crate::exif::{self, ExifFields};
use crate::scene::{self, Style};

/// Container format. Deliberately not `image::ImageFormat`, because the set includes a video and a
/// HEIC, neither of which this crate writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Heic,
    Mov,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Png => "png",
            Self::Heic => "heic",
            Self::Mov => "mov",
        }
    }
}

/// What the index is supposed to do with the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Photo,
    Video,
    Screenshot,
    ScreenshotSuspect,
}

impl Role {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::Video => "video",
            Self::Screenshot => "screenshot",
            Self::ScreenshotSuspect => "screenshot_suspect",
        }
    }
}

/// Which EXIF time tags to write. `CreateOnly` omits `DateTimeOriginal`, which is how the
/// capture-time fallback order gets exercised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExifKind {
    None,
    Original,
    /// Like `Original`, plus an IFD1 thumbnail: the preview a camera writes beside the original.
    OriginalWithThumbnail,
    CreateOnly,
}

/// A transformation applied to the rendered scene, in order.
#[derive(Debug, Clone, Copy)]
pub enum Op {
    Blur(u32),
    Crop(u32),
    Shift(i32, i32),
    Underexpose,
    Overexpose,
    DarkButSharp,
    RotateCcw,
}

/// One fixture: how to build it and what it is.
#[derive(Debug, Clone, Copy)]
pub struct Fixture {
    pub path: &'static str,
    pub kind: Kind,
    pub role: Role,
    pub style: Style,
    pub seed: u64,
    pub size: (u32, u32),
    pub ops: &'static [Op],
    pub jpeg_quality: u8,
    pub camera: Option<(&'static str, &'static str)>,
    pub exif_kind: ExifKind,
    pub orientation: u16,
    /// Local wall-clock time with no offset suffix, and the offset in minutes when known.
    pub time: Option<(&'static str, Option<i16>)>,
    pub time_source: &'static str,
    pub group: &'static str,
    pub event: &'static str,
    pub burst: &'static str,
    pub quality: &'static [&'static str],
    pub verdict: &'static str,
    /// Committed instead of generated: the HEICs, which need Apple's encoder.
    pub committed: bool,
    pub notes: &'static str,
}

const CAMERA: Option<(&str, &str)> = Some(("Fixture", "SceneCam 1"));

/// Standard photo size for the generated set.
const P: (u32, u32) = (640, 480);
/// Portrait, used for the orientation fixture.
const PORTRAIT: (u32, u32) = (480, 640);

/// The whole set: about forty files covering near-duplicates, exposure, blur, time zones, partial
/// EXIF, non-photo media and orientation.
#[rustfmt::skip]
pub const FIXTURES: &[Fixture] = &[
    // --- A burst of near-duplicates, all sharp: one stack, four members, one best frame. --------
    Fixture { path: "jpeg/harbor_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Harbor,
        seed: 11, size: P, ops: &[], jpeg_quality: 92, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T16:02:00", Some(120))), time_source: "exif_original",
        group: "harbor", event: "trip_harbor", burst: "harbor_b1", quality: &["sharp"],
        verdict: "keep", committed: false, notes: "stack reference frame" },
    Fixture { path: "jpeg/harbor_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Harbor,
        seed: 11, size: P, ops: &[Op::Crop(6)], jpeg_quality: 88, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T16:02:20", Some(120))),
        time_source: "exif_original", group: "harbor", event: "trip_harbor", burst: "harbor_b1",
        quality: &["sharp"], verdict: "keep", committed: false, notes: "6 percent crop" },
    Fixture { path: "jpeg/harbor_03.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Harbor,
        seed: 11, size: P, ops: &[Op::Shift(5, -3)], jpeg_quality: 92, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T16:02:45", Some(120))),
        time_source: "exif_original", group: "harbor", event: "trip_harbor", burst: "harbor_b1",
        quality: &["sharp"], verdict: "keep", committed: false, notes: "hand-held drift" },
    Fixture { path: "jpeg/harbor_04.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Harbor,
        seed: 11, size: P, ops: &[], jpeg_quality: 55, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T16:03:10", Some(120))),
        time_source: "exif_original", group: "harbor", event: "trip_harbor", burst: "harbor_b1",
        quality: &["sharp"], verdict: "keep", committed: false, notes: "recompressed at q55" },

    // --- A sharp frame and its blurred twin: same stack, one keep and one reject. ---------------
    Fixture { path: "jpeg/party_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Party,
        seed: 21, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T21:30:00", Some(120))), time_source: "exif_original",
        group: "party", event: "party", burst: "party_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "sharp twin" },
    Fixture { path: "jpeg/party_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Party,
        seed: 21, size: P, ops: &[Op::Blur(4)], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T21:30:05", Some(120))),
        time_source: "exif_original", group: "party", event: "party", burst: "party_b1",
        quality: &["blurred"], verdict: "reject", committed: false, notes: "camera shake" },

    // --- After midnight, same evening: the overnight rule must keep these in the party event. ---
    Fixture { path: "jpeg/party_late_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Party,
        seed: 22, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-05T00:40:00", Some(120))), time_source: "exif_original",
        group: "party_late", event: "party", burst: "party_b2", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "00:40 local, still the previous evening" },
    Fixture { path: "jpeg/party_late_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Party,
        seed: 22, size: P, ops: &[Op::Shift(-4, 2)], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-05T00:40:30", Some(120))),
        time_source: "exif_original", group: "party_late", event: "party", burst: "party_b2",
        quality: &["sharp"], verdict: "keep", committed: false, notes: "near-duplicate of the above" },

    // --- A hike in a second time zone, with a blurred follow-up. --------------------------------
    Fixture { path: "jpeg/hike_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Hike,
        seed: 31, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T10:15:00", Some(-420))), time_source: "exif_original",
        group: "hike", event: "hike", burst: "hike_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "America/Denver offset" },
    Fixture { path: "jpeg/hike_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Hike,
        seed: 31, size: P, ops: &[Op::Blur(4)], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T10:15:08", Some(-420))),
        time_source: "exif_original", group: "hike", event: "hike", burst: "hike_b1",
        quality: &["blurred"], verdict: "reject", committed: false, notes: "missed focus" },

    // --- A birthday: two frames in one burst, a third twelve minutes later in the same event. ---
    Fixture { path: "jpeg/cake_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Cake,
        seed: 41, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T15:00:00", Some(120))), time_source: "exif_original",
        group: "cake", event: "birthday", burst: "cake_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "candles lit" },
    Fixture { path: "jpeg/cake_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Cake,
        seed: 41, size: P, ops: &[Op::Blur(4)], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T15:00:12", Some(120))),
        time_source: "exif_original", group: "cake", event: "birthday", burst: "cake_b1",
        quality: &["blurred"], verdict: "reject", committed: false, notes: "child moved" },
    Fixture { path: "jpeg/cake_03.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Cake,
        seed: 41, size: P, ops: &[Op::Shift(9, 0)], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T15:12:00", Some(120))),
        time_source: "exif_original", group: "cake_late", event: "birthday", burst: "cake_b2",
        quality: &["sharp"], verdict: "keep", committed: false,
        notes: "same scene, 12 minutes later: same event, separate stack" },

    // --- Exposure: one burst where only the third frame is usable. ------------------------------
    Fixture { path: "jpeg/beach_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Beach,
        seed: 51, size: P, ops: &[Op::Underexpose], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T11:00:00", Some(-420))),
        time_source: "exif_original", group: "beach", event: "beach", burst: "beach_b1",
        quality: &["underexposed"], verdict: "reject", committed: false,
        notes: "metered for the sky" },
    Fixture { path: "jpeg/beach_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Beach,
        seed: 51, size: P, ops: &[Op::Overexpose], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T11:00:30", Some(-420))),
        time_source: "exif_original", group: "beach", event: "beach", burst: "beach_b1",
        quality: &["overexposed"], verdict: "reject", committed: false,
        notes: "metered for the sand" },
    Fixture { path: "jpeg/beach_03.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Beach,
        seed: 51, size: P, ops: &[Op::DarkButSharp], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T11:01:00", Some(-420))),
        time_source: "exif_original", group: "beach", event: "beach", burst: "beach_b1",
        quality: &["dark_but_sharp"], verdict: "keep", committed: false,
        notes: "dim but exposed, and sharp: must not be rejected" },

    // --- A stack where every frame is soft: the stack is rejected as a unit. --------------------
    Fixture { path: "jpeg/trail_night_01.jpg", kind: Kind::Jpeg, role: Role::Photo,
        style: Style::TrailNight, seed: 61, size: P, ops: &[Op::Blur(5)], jpeg_quality: 90,
        camera: CAMERA, exif_kind: ExifKind::Original, orientation: 1,
        time: Some(("2026-07-04T21:50:00", Some(-420))), time_source: "exif_original",
        group: "trail_night", event: "trail_night", burst: "tn_b1", quality: &["blurred"],
        verdict: "reject", committed: false, notes: "no tripod, all three frames soft" },
    Fixture { path: "jpeg/trail_night_02.jpg", kind: Kind::Jpeg, role: Role::Photo,
        style: Style::TrailNight, seed: 61, size: P, ops: &[Op::Blur(5)], jpeg_quality: 90,
        camera: CAMERA, exif_kind: ExifKind::Original, orientation: 1,
        time: Some(("2026-07-04T21:50:10", Some(-420))), time_source: "exif_original",
        group: "trail_night", event: "trail_night", burst: "tn_b1", quality: &["blurred"],
        verdict: "reject", committed: false, notes: "see above" },
    Fixture { path: "jpeg/trail_night_03.jpg", kind: Kind::Jpeg, role: Role::Photo,
        style: Style::TrailNight, seed: 61, size: P, ops: &[Op::Blur(5)], jpeg_quality: 90,
        camera: CAMERA, exif_kind: ExifKind::Original, orientation: 1,
        time: Some(("2026-07-04T21:50:20", Some(-420))), time_source: "exif_original",
        group: "trail_night", event: "trail_night", burst: "tn_b1", quality: &["blurred"],
        verdict: "reject", committed: false, notes: "see above" },

    // --- Progressive drift: a~b, b~c, but a and c are further apart than the stack threshold. ---
    // Union-find alone would merge all three; the medoid rule in M5 must produce two stacks.
    Fixture { path: "jpeg/chain_a.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Marker,
        seed: 71, size: P, ops: &[], jpeg_quality: 92, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T12:00:00", Some(120))), time_source: "exif_original",
        group: "chain_ab", event: "chain", burst: "chain_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "chain anchor" },
    Fixture { path: "jpeg/chain_b.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Marker,
        seed: 71, size: P, ops: &[Op::Shift(12, 0)], jpeg_quality: 92, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T12:00:20", Some(120))),
        time_source: "exif_original", group: "chain_ab", event: "chain", burst: "chain_b1",
        quality: &["sharp"], verdict: "keep", committed: false, notes: "12px drift from a" },
    Fixture { path: "jpeg/chain_c.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Marker,
        seed: 71, size: P, ops: &[Op::Shift(28, 0)], jpeg_quality: 92, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 1, time: Some(("2026-07-04T12:00:40", Some(120))),
        time_source: "exif_original", group: "chain_c", event: "chain", burst: "chain_b1",
        quality: &["sharp"], verdict: "keep", committed: false,
        notes: "28px drift: past the threshold from a, but within it of b" },

    // --- Unrelated scenes. The first pair shares an event and a burst and still must not stack. -
    Fixture { path: "jpeg/uni_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::City,
        seed: 81, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T08:00:00", Some(120))), time_source: "exif_original",
        group: "uni_01", event: "market", burst: "market_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "unrelated to uni_02, same burst" },
    Fixture { path: "jpeg/uni_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Harbor,
        seed: 82, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T08:00:30", Some(120))), time_source: "exif_original",
        group: "uni_02", event: "market", burst: "market_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "different scene, same burst" },
    Fixture { path: "jpeg/uni_03.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Marker,
        seed: 83, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-04T12:30:00", Some(120))), time_source: "exif_original",
        group: "uni_03", event: "market2", burst: "market2_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "" },
    Fixture { path: "jpeg/uni_04.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Party,
        seed: 84, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-05T09:00:00", Some(120))), time_source: "exif_original",
        group: "uni_04", event: "day2_a", burst: "day2_a_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "" },
    Fixture { path: "jpeg/uni_05.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Hike,
        seed: 85, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-05T13:45:00", Some(120))), time_source: "exif_original",
        group: "uni_05", event: "day2_b", burst: "day2_b_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "" },
    Fixture { path: "jpeg/uni_06.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::City,
        seed: 86, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-05T20:00:00", Some(120))), time_source: "exif_original",
        group: "uni_06", event: "day2_c", burst: "day2_c_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "" },

    // --- Time-zone pairs: identical wall clock, different instants. -----------------------------
    Fixture { path: "jpeg/tz_01.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::City,
        seed: 91, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-06T09:00:00", Some(120))), time_source: "exif_original",
        group: "tz_01", event: "tz1", burst: "tz1_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "09:00+02:00 is 07:00Z" },
    Fixture { path: "jpeg/tz_02.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Beach,
        seed: 92, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-06T09:00:00", Some(-420))), time_source: "exif_original",
        group: "tz_02", event: "tz2", burst: "tz2_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "09:00-07:00 is 16:00Z: nine hours from tz_01" },
    Fixture { path: "jpeg/tz_03.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Hike,
        seed: 93, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-07T23:40:00", Some(120))), time_source: "exif_original",
        group: "tz_03", event: "tz3", burst: "tz3_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "late evening local" },
    Fixture { path: "jpeg/tz_04.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Cake,
        seed: 94, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA, exif_kind: ExifKind::Original,
        orientation: 1, time: Some(("2026-07-07T23:40:00", Some(-420))), time_source: "exif_original",
        group: "tz_04", event: "tz4", burst: "tz4_b1", quality: &["sharp"], verdict: "keep",
        committed: false, notes: "same wall clock, lands on the next UTC day" },

    // --- Partial EXIF: the capture-time fallback chain. -----------------------------------------
    Fixture { path: "jpeg/create_date_only.jpg", kind: Kind::Jpeg, role: Role::Photo,
        style: Style::Beach, seed: 101, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::CreateOnly, orientation: 1, time: Some(("2026-07-09T08:30:00", Some(120))),
        time_source: "exif_create", group: "create_date_only", event: "create_date",
        burst: "cd_b1", quality: &["sharp"], verdict: "keep", committed: false,
        notes: "no DateTimeOriginal: falls back to DateTime" },
    Fixture { path: "jpeg/2026-03-14_091500_garden.jpg", kind: Kind::Jpeg, role: Role::Photo,
        style: Style::Hike, seed: 102, size: P, ops: &[], jpeg_quality: 90, camera: None,
        exif_kind: ExifKind::None, orientation: 1, time: Some(("2026-03-14T09:15:00", None)),
        time_source: "filename", group: "filename_date", event: "filename_date", burst: "fd_b1",
        quality: &["sharp"], verdict: "keep", committed: false,
        notes: "no EXIF at all: time comes from the file name, with no known offset" },
    Fixture { path: "jpeg/no_date_no_exif.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::City,
        seed: 103, size: P, ops: &[], jpeg_quality: 90, camera: None, exif_kind: ExifKind::None,
        orientation: 1, time: None, time_source: "mtime", group: "no_time", event: "no_time",
        burst: "nt_b1", quality: &["sharp"], verdict: "keep", committed: false,
        notes: "no usable time: mtime decides, and the report must flag it" },

    // --- Orientation: stored landscape, EXIF says rotate 90 CW, content is portrait. -----------
    Fixture { path: "jpeg/rotated_iphone.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Marker,
        seed: 111, size: PORTRAIT, ops: &[Op::RotateCcw], jpeg_quality: 92, camera: CAMERA,
        exif_kind: ExifKind::Original, orientation: 6,
        time: Some(("2026-07-08T14:00:00", Some(120))), time_source: "exif_original",
        group: "rotated", event: "portrait", burst: "portrait_b1", quality: &["sharp"],
        verdict: "keep", committed: false,
        notes: "stored 640x480 with orientation 6; upright is 480x640" },

    // --- Non-photos: excluded from picks, still counted in the loss table. ---------------------
    Fixture { path: "png/Screenshot_2026-06-01_10.20.30.png", kind: Kind::Png, role: Role::Screenshot,
        style: Style::Screen, seed: 121, size: (1179, 2556), ops: &[], jpeg_quality: 0, camera: None,
        exif_kind: ExifKind::None, orientation: 1, time: Some(("2026-06-01T10:20:30", None)),
        time_source: "filename", group: "screenshot", event: "screenshot", burst: "ss_b1",
        quality: &["screenshot"], verdict: "excluded", committed: false,
        notes: "iOS screenshot name, phone screen dimensions, no camera: confirmed screenshot" },
    Fixture { path: "png/2026-06-02_190500_received.png", kind: Kind::Png, role: Role::ScreenshotSuspect,
        style: Style::Screen, seed: 122, size: (800, 600), ops: &[], jpeg_quality: 0, camera: None,
        exif_kind: ExifKind::None, orientation: 1, time: Some(("2026-06-02T19:05:00", None)),
        time_source: "filename", group: "received", event: "received", burst: "rc_b1",
        quality: &[], verdict: "keep", committed: false,
        notes: "PNG with no camera, ordinary size: flagged, not dropped" },

    // --- An ordinary photo that carries an embedded preview. -----------------------------------
    Fixture { path: "jpeg/embedded_thumb.jpg", kind: Kind::Jpeg, role: Role::Photo, style: Style::Harbor,
        seed: 141, size: P, ops: &[], jpeg_quality: 90, camera: CAMERA,
        exif_kind: ExifKind::OriginalWithThumbnail, orientation: 1,
        time: Some(("2026-07-10T09:00:00", Some(120))), time_source: "exif_original",
        group: "embedded_thumb", event: "embedded_thumb", burst: "et_b1", quality: &["sharp"],
        verdict: "keep", committed: false,
        notes: "carries a 480x360 IFD1 thumbnail, so a grid preview need not decode the original" },

    // --- Committed assets: written by Apple's encoder, checksummed like everything else. -------
    Fixture { path: "heic/2026-07-04_183000.heic", kind: Kind::Heic, role: Role::Photo,
        style: Style::Marker, seed: 131, size: PORTRAIT, ops: &[], jpeg_quality: 0, camera: None,
        exif_kind: ExifKind::None, orientation: 1, time: Some(("2026-07-04T18:30:00", None)),
        time_source: "filename", group: "heic", event: "heic", burst: "heic_b1",
        quality: &["sharp"], verdict: "keep", committed: true,
        notes: "real HEVC bitstream; regenerate with --heic on macOS" },
    Fixture { path: "heic/IMG_0002.HEIC", kind: Kind::Heic, role: Role::Photo, style: Style::Harbor,
        seed: 132, size: PORTRAIT, ops: &[], jpeg_quality: 0, camera: None, exif_kind: ExifKind::None,
        orientation: 1, time: None, time_source: "mtime", group: "live_photo", event: "live_photo",
        burst: "lp_b1", quality: &["sharp"], verdict: "keep", committed: true,
        notes: "still half of a Live Photo pair; the .MOV is dropped" },
    Fixture { path: "mov/IMG_0002.MOV", kind: Kind::Mov, role: Role::Video, style: Style::Harbor,
        seed: 132, size: (0, 0), ops: &[], jpeg_quality: 0, camera: None, exif_kind: ExifKind::None,
        orientation: 1, time: None, time_source: "none", group: "live_photo", event: "live_photo",
        burst: "lp_b1", quality: &["video"], verdict: "excluded", committed: false,
        notes: "minimal MP4 container: enough for the index to skip, not decodable" },
];

/// How to run the generator.
#[derive(Debug, Clone, Copy, Default)]
pub struct GenerateOptions {
    /// Fail if a committed asset is missing. Off in tests that only need generated bytes.
    pub require_committed: bool,
}

/// One file the generator produced (or found, for committed assets).
#[derive(Debug, Clone)]
pub struct Generated {
    pub path: String,
    pub bytes: Vec<u8>,
    pub committed: bool,
}

/// The full output of a generation run.
#[derive(Debug, Clone)]
pub struct Generation {
    pub files: Vec<Generated>,
    pub expected: Vec<ExpectedImage>,
}

/// Ground truth for one file.
#[derive(Debug, Clone, Serialize)]
pub struct ExpectedImage {
    pub file: String,
    pub kind: &'static str,
    pub role: &'static str,
    pub scene: &'static str,
    pub group: &'static str,
    pub quality: Vec<&'static str>,
    pub expected_verdict: &'static str,
    pub width: u32,
    pub height: u32,
    pub orientation: u16,
    pub captured_at: Option<String>,
    pub captured_at_utc: Option<String>,
    pub utc_offset_min: Option<i16>,
    pub time_source: &'static str,
    pub event: &'static str,
    pub burst: &'static str,
    pub dhash64: Option<String>,
    pub notes: &'static str,
}

#[derive(Debug, Serialize)]
struct ExpectedFile {
    note: &'static str,
    images: Vec<ExpectedImage>,
}

#[derive(Debug, Serialize)]
struct ManifestFile {
    path: String,
    bytes: u64,
    blake3: String,
    generated: bool,
}

#[derive(Debug, Serialize)]
struct Manifest {
    generated_by: &'static str,
    toolchain: String,
    dependencies: BTreeMap<String, String>,
    files: Vec<ManifestFile>,
}

/// Render, transform, encode and describe every fixture, writing files under `out`.
pub fn generate_all(out: &Path, opts: &GenerateOptions) -> Result<Generation> {
    fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;

    let mut files = Vec::new();
    let mut expected = Vec::new();

    for fixture in FIXTURES {
        let dest = out.join(fixture.path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }

        let (bytes, dhash) = if fixture.committed {
            match fs::read(&dest) {
                Ok(existing) => (existing, None),
                Err(err) if opts.require_committed => {
                    bail!(
                        "committed fixture {} is missing ({err}); run `cargo xtask gen-fixtures --heic` on macOS",
                        fixture.path
                    );
                }
                Err(_) => (Vec::new(), None),
            }
        } else if fixture.kind == Kind::Mov {
            (video_stub(), None)
        } else {
            let image = render_fixture(fixture);
            let dhash = Some(dhash(&image));
            let encoded = encode(&image, fixture.kind, fixture.jpeg_quality)?;
            let encoded = if fixture.exif_kind == ExifKind::None {
                encoded
            } else {
                exif::inject(&encoded, &exif_fields(fixture))
            };
            (encoded, dhash)
        };

        if !bytes.is_empty() {
            fs::write(&dest, &bytes).with_context(|| format!("writing {}", dest.display()))?;
        }

        let (width, height) = stored_dimensions(fixture);
        expected.push(ExpectedImage {
            file: fixture.path.to_string(),
            kind: fixture.kind.as_str(),
            role: fixture.role.as_str(),
            scene: style_name(fixture.style),
            group: fixture.group,
            quality: fixture.quality.to_vec(),
            expected_verdict: fixture.verdict,
            width,
            height,
            orientation: fixture.orientation,
            captured_at: fixture
                .time
                .and_then(|(local, offset)| captured_at(local, offset)),
            captured_at_utc: fixture
                .time
                .and_then(|(local, offset)| offset.and_then(|o| utc_string(local, o))),
            utc_offset_min: fixture.time.and_then(|(_, offset)| offset),
            time_source: fixture.time_source,
            event: fixture.event,
            burst: fixture.burst,
            dhash64: dhash,
            notes: fixture.notes,
        });

        files.push(Generated {
            path: fixture.path.to_string(),
            bytes,
            committed: fixture.committed,
        });
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    expected.sort_by(|a, b| a.file.cmp(&b.file));
    Ok(Generation { files, expected })
}

/// The expected.json document, exactly as it is written to disk.
pub fn expected_json_bytes(expected: &[ExpectedImage]) -> Result<Vec<u8>> {
    let document = ExpectedFile {
        note: "Ground truth for the fixture set, generated by `cargo xtask gen-fixtures`. Do not edit by hand.",
        images: expected.to_vec(),
    };
    Ok(serde_json::to_vec_pretty(&document)?)
}

/// The manifest document: a checksum per file, plus the versions that produced them.
pub fn manifest_json_bytes(files: &[Generated]) -> Result<Vec<u8>> {
    let mut dependencies = BTreeMap::new();
    for name in ["image", "image_hasher", "blake3"] {
        dependencies.insert(
            name.to_string(),
            lock_version(name).unwrap_or_else(|| "unknown".to_string()),
        );
    }
    let manifest = Manifest {
        generated_by: "cargo xtask gen-fixtures",
        toolchain: toolchain(),
        dependencies,
        files: files
            .iter()
            .map(|file| ManifestFile {
                path: file.path.clone(),
                bytes: file.bytes.len() as u64,
                blake3: blake3::hash(&file.bytes).to_hex().to_string(),
                generated: !file.committed,
            })
            .collect(),
    };
    Ok(serde_json::to_vec_pretty(&manifest)?)
}

/// Render the two HEIC sources and convert them with `sips`. macOS only, run once; the results are
/// committed because Apple's encoder is not reproducible across machines.
pub fn render_committed_assets(out: &Path) -> Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("--heic needs macOS (sips) to encode HEVC");
    }
    let heic_dir = out.join("heic");
    fs::create_dir_all(&heic_dir)?;
    let staging = out.join(".heic-staging");
    fs::create_dir_all(&staging)?;

    for fixture in FIXTURES.iter().filter(|f| f.kind == Kind::Heic) {
        let image = render_fixture(fixture);
        let source = staging.join("source.png");
        let png = encode(&image, Kind::Png, 0)?;
        fs::write(&source, png)?;

        let dest = out.join(fixture.path);
        let status = std::process::Command::new("sips")
            .args(["-s", "format", "heic"])
            .arg(&source)
            .arg("--out")
            .arg(&dest)
            .output()
            .context("running sips; is this a Mac?")?;
        if !status.status.success() {
            bail!(
                "sips failed for {}: {}",
                fixture.path,
                String::from_utf8_lossy(&status.stderr)
            );
        }
        println!("wrote {}", dest.display());
    }

    fs::remove_dir_all(&staging).ok();
    Ok(())
}

fn render_fixture(fixture: &Fixture) -> RgbImage {
    let (w, h) = fixture.size;
    let base = scene::render(fixture.style, fixture.seed, w, h);
    fixture.ops.iter().fold(base, |current, op| match op {
        Op::Blur(radius) => scene::blur(&current, *radius),
        Op::Crop(percent) => scene::crop_fraction(&current, *percent),
        Op::Shift(dx, dy) => scene::shift(&current, *dx, *dy),
        Op::Underexpose => scene::scale(&current, 6),
        Op::Overexpose => scene::scale(&current, 520),
        Op::DarkButSharp => scene::scale(&current, 45),
        Op::RotateCcw => scene::rotate_ccw(&current),
    })
}

/// Dimensions as stored, which for a rotated fixture differ from the upright size. The ops are
/// replayed in the same order the renderer applies them, because a crop before a rotation and a
/// crop after it are not the same thing.
fn stored_dimensions(fixture: &Fixture) -> (u32, u32) {
    let (mut w, mut h) = fixture.size;
    for op in fixture.ops {
        match op {
            Op::RotateCcw => std::mem::swap(&mut w, &mut h),
            Op::Crop(percent) => {
                let keep = u64::from(100 - (*percent).min(50));
                w = (u64::from(w) * keep / 100) as u32;
                h = (u64::from(h) * keep / 100) as u32;
            }
            Op::Blur(_) | Op::Shift(_, _) | Op::Underexpose | Op::Overexpose | Op::DarkButSharp => {
            }
        }
    }
    (w, h)
}

fn encode(image: &RgbImage, kind: Kind, quality: u8) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    match kind {
        Kind::Jpeg => {
            JpegEncoder::new_with_quality(&mut buffer, quality.max(1)).write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgb8,
            )?;
        }
        Kind::Png => {
            PngEncoder::new(&mut buffer).write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgb8,
            )?;
        }
        Kind::Heic | Kind::Mov => bail!("{kind:?} is not encoded by this tool"),
    }
    Ok(buffer)
}

fn exif_fields(fixture: &Fixture) -> ExifFields {
    let mut fields = ExifFields {
        orientation: fixture.orientation,
        pixel_x: fixture.size.0,
        pixel_y: fixture.size.1,
        ..ExifFields::default()
    };
    if let Some((make, model)) = fixture.camera {
        fields.make = Some(make.to_string());
        fields.model = Some(model.to_string());
    }
    if let Some((local, offset)) = fixture.time {
        let stamp = exif::exif_datetime(local);
        match fixture.exif_kind {
            ExifKind::Original | ExifKind::OriginalWithThumbnail => {
                fields.datetime = Some(stamp.clone());
                fields.datetime_original = Some(stamp);
                if let Some(minutes) = offset {
                    let zone = exif::exif_offset(minutes);
                    fields.offset_time = Some(zone.clone());
                    fields.offset_time_original = Some(zone);
                }
                if fixture.exif_kind == ExifKind::OriginalWithThumbnail {
                    fields.thumbnail = Some(thumbnail(fixture));
                }
            }
            ExifKind::CreateOnly => {
                fields.datetime = Some(stamp);
                if let Some(minutes) = offset {
                    fields.offset_time = Some(exif::exif_offset(minutes));
                }
            }
            ExifKind::None => {}
        }
    }
    fields
}

/// The embedded preview. A different seed, so a test can tell which image a preview came from.
fn thumbnail(fixture: &Fixture) -> Vec<u8> {
    let image = scene::render(fixture.style, fixture.seed ^ 0xA5A5, 480, 360);
    encode(&image, Kind::Jpeg, 70).unwrap_or_default()
}

/// A 64-bit dHash, recorded so M5 can check its own hashing against the truth without re-deriving it.
fn dhash(image: &RgbImage) -> String {
    let hasher = HasherConfig::new()
        .hash_size(8, 8)
        .hash_alg(HashAlg::Gradient)
        .to_hasher();
    hasher
        .hash_image(image)
        .as_bytes()
        .iter()
        .fold(String::with_capacity(16), |mut acc, byte| {
            use std::fmt::Write as _;
            let _ = write!(acc, "{byte:02x}");
            acc
        })
}

/// A minimal ISO base media file: an `ftyp` box and an empty `mdat`. Nothing can decode it, which
/// is the point — the index only has to recognise it as video and skip it.
fn video_stub() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&24_u32.to_be_bytes());
    bytes.extend_from_slice(b"ftyp");
    bytes.extend_from_slice(b"qt  ");
    bytes.extend_from_slice(&0x0000_0200_u32.to_be_bytes());
    bytes.extend_from_slice(b"qt  ");
    bytes.extend_from_slice(&8_u32.to_be_bytes());
    bytes.extend_from_slice(b"mdat");
    bytes
}

fn captured_at(local: &str, offset: Option<i16>) -> Option<String> {
    parse_local(local)?;
    Some(match offset {
        Some(minutes) => format!("{local}{}", exif::exif_offset(minutes)),
        None => local.to_string(),
    })
}

fn utc_string(local: &str, offset_min: i16) -> Option<String> {
    let naive = parse_local(local)?;
    let fixed = FixedOffset::east_opt(i32::from(offset_min) * 60)?;
    let local_dt = fixed.from_local_datetime(&naive).single()?;
    Some(
        local_dt
            .with_timezone(&Utc)
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
    )
}

fn parse_local(local: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(local, "%Y-%m-%dT%H:%M:%S").ok()
}

const fn style_name(style: Style) -> &'static str {
    match style {
        Style::Harbor => "harbor",
        Style::Party => "party",
        Style::Hike => "hike",
        Style::Cake => "cake",
        Style::Beach => "beach",
        Style::TrailNight => "trail_night",
        Style::City => "city",
        Style::Marker => "marker",
        Style::Screen => "screen",
    }
}

fn toolchain() -> String {
    std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map_or_else(|| "unknown".to_string(), |s| s.trim().to_string())
}

/// The resolved version of a dependency, read from the lock file so the manifest always describes
/// the build that produced the fixtures.
fn lock_version(name: &str) -> Option<String> {
    let lock = include_str!("../../Cargo.lock");
    for section in lock.split("[[package]]") {
        let mut package = None;
        let mut version = None;
        for line in section.lines().take(4) {
            let line = line.trim();
            if let Some(v) = line.strip_prefix("name = ") {
                package = Some(v.trim_matches('"').to_string());
            }
            if let Some(v) = line.strip_prefix("version = ") {
                version = Some(v.trim_matches('"').to_string());
            }
        }
        if package.as_deref() == Some(name) {
            return version;
        }
    }
    None
}

/// Where the fixture tree lives, relative to the workspace root.
#[must_use]
pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map_or_else(|| PathBuf::from("fixtures"), |root| root.join("fixtures"))
}
