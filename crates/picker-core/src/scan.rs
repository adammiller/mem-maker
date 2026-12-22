//! File classification: what a path is, whether it is a screenshot, and when it was taken.

use std::path::Path;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone as _, Utc};

use crate::exifread::ExifSummary;
use crate::model::{MediaKind, TimeSource};

/// What the index should do with a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Photo(MediaKind),
    /// Skipped entirely, including the movie half of an iPhone Live Photo.
    Video,
}

/// Classify by extension. `None` means "not media", and is skipped without being counted as either.
#[must_use]
pub fn classify(path: &Path) -> Option<FileKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "jpg" | "jpeg" | "jpe" => FileKind::Photo(MediaKind::Jpeg),
        "heic" | "heif" => FileKind::Photo(MediaKind::Heic),
        "png" => FileKind::Photo(MediaKind::Png),
        "tif" | "tiff" => FileKind::Photo(MediaKind::Tiff),
        "webp" => FileKind::Photo(MediaKind::Webp),
        "dng" | "nef" | "arw" | "cr2" | "cr3" | "raf" | "orf" | "rw2" | "srw" | "pef" | "iiq" => {
            FileKind::Photo(MediaKind::Raw)
        }
        "mov" | "mp4" | "m4v" | "avi" | "mkv" | "3gp" | "mpg" | "mpeg" => FileKind::Video,
        _ => return None,
    })
}

/// Resolutions a phone or tablet actually produces, used only to *confirm* a screenshot. A PNG that
/// merely lacks a camera is flagged, never dropped: Lightroom exports and received images have no
/// camera either, and one of them could be in a book.
const SCREEN_SIZES: &[(u32, u32)] = &[
    (1179, 2556),
    (1170, 2532),
    (1290, 2796),
    (1320, 2868),
    (1284, 2778),
    (1125, 2436),
    (1242, 2688),
    (1242, 2208),
    (828, 1792),
    (750, 1334),
    (640, 1136),
    (1080, 1920),
    (1080, 2340),
    (1080, 2400),
    (1440, 2560),
    (1440, 3200),
    (720, 1600),
    (2048, 2732),
    (1668, 2388),
    (1668, 2224),
    (1640, 2360),
    (1620, 2160),
    (1536, 2048),
];

/// `(suspect, confirmed)`.
#[must_use]
pub fn screenshot_flags(
    kind: MediaKind,
    width: u32,
    height: u32,
    make: Option<&str>,
    model: Option<&str>,
) -> (bool, bool) {
    let has_camera =
        make.is_some_and(|value| !value.is_empty()) || model.is_some_and(|value| !value.is_empty());
    if kind != MediaKind::Png || has_camera {
        return (false, false);
    }
    let screen_sized = SCREEN_SIZES
        .iter()
        .any(|&(w, h)| (w == width && h == height) || (w == height && h == width));
    if screen_sized {
        (true, true)
    } else {
        (true, false)
    }
}

/// A capture time, however it had to be found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeInfo {
    pub utc: Option<DateTime<Utc>>,
    pub local: Option<String>,
    pub offset_min: Option<i16>,
    pub source: TimeSource,
}

impl TimeInfo {
    #[must_use]
    fn from_exif(value: crate::exifread::ExifTime, source: TimeSource) -> Self {
        let local = value.naive.format("%Y-%m-%dT%H:%M:%S").to_string();
        Self {
            utc: value
                .offset_min
                .and_then(|minutes| local_to_utc(value.naive, minutes)),
            local: Some(local),
            offset_min: value.offset_min,
            source,
        }
    }
}

/// The fallback order: `DateTimeOriginal`, then `CreateDate`, then a date in the file name, then the
/// file's modification time.
#[must_use]
pub fn resolve_time(exif: Option<&ExifSummary>, file_name: &str, mtime: i64) -> TimeInfo {
    if let Some(exif) = exif {
        if let Some(value) = exif.datetime_original {
            return TimeInfo::from_exif(value, TimeSource::ExifOriginal);
        }
        if let Some(value) = exif.create_date {
            return TimeInfo::from_exif(value, TimeSource::ExifCreate);
        }
    }

    if let Some(naive) = from_file_name(file_name) {
        return TimeInfo {
            utc: None,
            local: Some(naive.format("%Y-%m-%dT%H:%M:%S").to_string()),
            offset_min: None,
            source: TimeSource::Filename,
        };
    }

    TimeInfo {
        utc: from_nanos(mtime),
        local: None,
        offset_min: None,
        source: TimeSource::Mtime,
    }
}

/// Nanoseconds since the epoch -> an instant.
fn from_nanos(nanos: i64) -> Option<DateTime<Utc>> {
    let seconds = nanos.div_euclid(1_000_000_000);
    let remainder = u32::try_from(nanos.rem_euclid(1_000_000_000)).ok()?;
    DateTime::from_timestamp(seconds, remainder)
}

fn local_to_utc(naive: NaiveDateTime, offset_min: i16) -> Option<DateTime<Utc>> {
    let offset = chrono::FixedOffset::east_opt(i32::from(offset_min) * 60)?;
    let local = offset.from_local_datetime(&naive).single()?;
    Some(local.with_timezone(&Utc))
}

/// Pull a date, and optionally a time, out of a file name.
///
/// Handles the shapes cameras and phones actually produce: `2026-03-14_091500`, `PXL_20260704_160200`,
/// `Screenshot_2026-06-01`, `IMG-20260314-WA0001`, and `2026:03:14 09:15:00`.
#[must_use]
pub fn from_file_name(file_name: &str) -> Option<NaiveDateTime> {
    let stem = Path::new(file_name)
        .file_stem()
        .map_or(file_name, |value| value.to_str().unwrap_or(file_name));

    let tokens: Vec<&str> = stem
        .split(|c: char| !c.is_ascii_digit())
        .filter(|token| !token.is_empty())
        .collect();

    for (index, token) in tokens.iter().enumerate() {
        // A single eight-digit run: YYYYMMDD.
        if token.len() == 8 {
            if let Some(date) = parse_date(&token[0..4], &token[4..6], &token[6..8]) {
                let time = tokens
                    .get(index + 1)
                    .filter(|next| next.len() == 6)
                    .and_then(|next| parse_time_compact(next))
                    .unwrap_or_else(midnight);
                return NaiveDateTime::new(date, time).into();
            }
        }
        // A four-digit year followed by month and day.
        if token.len() == 4 && (token.starts_with("19") || token.starts_with("20")) {
            let (Some(month), Some(day)) = (tokens.get(index + 1), tokens.get(index + 2)) else {
                continue;
            };
            if month.len() != 2 || day.len() != 2 {
                continue;
            }
            let Some(date) = parse_date(token, month, day) else {
                continue;
            };
            let time = match (
                tokens.get(index + 3),
                tokens.get(index + 4),
                tokens.get(index + 5),
            ) {
                (Some(hour), Some(minute), Some(second))
                    if hour.len() == 2 && minute.len() == 2 && second.len() == 2 =>
                {
                    parse_time(&[hour, minute, second]).unwrap_or_else(midnight)
                }
                _ => tokens
                    .get(index + 3)
                    .filter(|next| next.len() == 6)
                    .and_then(|next| parse_time_compact(next))
                    .unwrap_or_else(midnight),
            };
            return NaiveDateTime::new(date, time).into();
        }
    }
    None
}

fn parse_date(year: &str, month: &str, day: &str) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?)
}

fn parse_time(parts: &[&str; 3]) -> Option<NaiveTime> {
    NaiveTime::from_hms_opt(
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    )
}

fn parse_time_compact(value: &str) -> Option<NaiveTime> {
    parse_time(&[&value[0..2], &value[2..4], &value[4..6]])
}

fn midnight() -> NaiveTime {
    NaiveTime::from_hms_opt(0, 0, 0).unwrap_or_default()
}

/// Width and height straight out of a JPEG or PNG header, without decoding.
#[must_use]
pub fn image_size(head: &[u8]) -> Option<(u32, u32)> {
    if head.starts_with(&[0xFF, 0xD8]) {
        return jpeg_size(head);
    }
    if head.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return png_size(head);
    }
    None
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    // Signature (8) + chunk length (4) + "IHDR" (4), then width and height as big-endian u32.
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut index = 2;
    while index + 9 < bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        let marker = bytes[index + 1];
        // SOF0..SOF15, excluding DHT (C4), JPG (C8) and DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
            let height = u32::from(u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]));
            let width = u32::from(u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]));
            return Some((width, height));
        }
        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
            index += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]));
        index += 2 + length;
    }
    None
}
