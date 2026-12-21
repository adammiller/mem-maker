//! Reading the handful of EXIF fields the picker needs.
//!
//! `nom-exif` is handed a stream rather than a path so every byte it consumes is charged to the
//! [`Source`](crate::source::Source), which is what keeps a first sync to the head of each file.

use chrono::NaiveDateTime;
use nom_exif::{EntryValue, Exif, ExifDateTime, ExifTag, MediaParser, MediaSource};

use crate::source::ReadSeek;

/// A wall-clock time and, when the file carried one, its UTC offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExifTime {
    pub naive: NaiveDateTime,
    pub offset_min: Option<i16>,
}

/// The EXIF fields the catalog stores.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExifSummary {
    pub make: Option<String>,
    pub model: Option<String>,
    /// `DateTimeOriginal`, the preferred capture time.
    pub datetime_original: Option<ExifTime>,
    /// `CreateDate`, or IFD0 `DateTime`: the fallback when `DateTimeOriginal` is missing.
    pub create_date: Option<ExifTime>,
    /// 1 is upright. Zero means the tag was absent.
    pub orientation: u16,
    /// `(latitude, longitude)` in signed degrees.
    pub gps: Option<(f64, f64)>,
}

/// Read EXIF from a stream. Returns `None` when the file carries none, which is ordinary for PNG.
#[must_use]
pub fn read(stream: impl ReadSeek) -> Option<ExifSummary> {
    let media = MediaSource::seekable(stream).ok()?;
    let mut parser = MediaParser::new();
    let exif = Exif::from(parser.parse_exif(media).ok()?);
    Some(summarise(&exif))
}

fn summarise(exif: &Exif) -> ExifSummary {
    ExifSummary {
        make: text(exif, ExifTag::Make),
        model: text(exif, ExifTag::Model),
        datetime_original: time(exif, ExifTag::DateTimeOriginal)
            .or_else(|| time_with_offset(exif, ExifTag::DateTimeOriginal)),
        create_date: time(exif, ExifTag::CreateDate).or_else(|| time(exif, ExifTag::ModifyDate)),
        orientation: number(exif, ExifTag::Orientation)
            .and_then(|value| u16::try_from(value).ok())
            .unwrap_or(0),
        gps: gps(exif),
    }
}

fn text(exif: &Exif, tag: ExifTag) -> Option<String> {
    let value = exif.get(tag)?.as_str()?.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn number(exif: &Exif, tag: ExifTag) -> Option<u64> {
    let value = exif.get(tag)?;
    value
        .as_u16()
        .map(u64::from)
        .or_else(|| value.as_u8().map(u64::from))
        .or_else(|| value.as_u32().map(u64::from))
}

/// A datetime as nom-exif parsed it.
fn time(exif: &Exif, tag: ExifTag) -> Option<ExifTime> {
    match exif.get(tag)?.as_datetime()? {
        ExifDateTime::Aware(datetime) => Some(ExifTime {
            naive: datetime.naive_local(),
            offset_min: i16::try_from(datetime.offset().local_minus_utc() / 60).ok(),
        }),
        ExifDateTime::Naive(naive) => Some(ExifTime {
            naive,
            offset_min: None,
        }),
    }
}

/// Some files store the time and the zone in separate tags that the parser does not fold together.
/// This pairs `DateTimeOriginal` with `OffsetTimeOriginal` by hand.
fn time_with_offset(exif: &Exif, tag: ExifTag) -> Option<ExifTime> {
    let naive = match exif.get(tag)?.as_datetime()? {
        ExifDateTime::Aware(datetime) => {
            return Some(ExifTime {
                naive: datetime.naive_local(),
                offset_min: i16::try_from(datetime.offset().local_minus_utc() / 60).ok(),
            });
        }
        ExifDateTime::Naive(naive) => naive,
    };
    let offset = exif
        .get(ExifTag::OffsetTimeOriginal)
        .or_else(|| exif.get(ExifTag::OffsetTime))
        .and_then(EntryValue::as_str)
        .and_then(parse_offset);
    Some(ExifTime {
        naive,
        offset_min: offset,
    })
}

/// `+02:00` -> 120.
#[must_use]
pub fn parse_offset(text: &str) -> Option<i16> {
    let (sign, rest) = match text.trim().as_bytes().first()? {
        b'+' => (1, &text.trim()[1..]),
        b'-' => (-1, &text.trim()[1..]),
        _ => return None,
    };
    let mut parts = rest.split(':');
    let hours: i16 = parts.next()?.parse().ok()?;
    let minutes: i16 = parts.next().unwrap_or("0").parse().ok()?;
    Some(sign * (hours * 60 + minutes))
}

fn gps(exif: &Exif) -> Option<(f64, f64)> {
    let info = exif.gps_info()?;
    let lat = to_degrees(&info.latitude)?;
    let lon = to_degrees(&info.longitude)?;
    let lat = match info.latitude_ref {
        nom_exif::LatRef::South => -lat,
        nom_exif::LatRef::North => lat,
    };
    let lon = match info.longitude_ref {
        nom_exif::LonRef::West => -lon,
        nom_exif::LonRef::East => lon,
    };
    Some((lat, lon))
}

fn to_degrees(value: &nom_exif::LatLng) -> Option<f64> {
    let degrees = value.degrees.to_f64()?;
    let minutes = value.minutes.to_f64().unwrap_or(0.0);
    let seconds = value.seconds.to_f64().unwrap_or(0.0);
    Some(degrees + minutes / 60.0 + seconds / 3600.0)
}
