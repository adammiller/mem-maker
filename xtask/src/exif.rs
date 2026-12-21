//! A minimal EXIF writer.
//!
//! The fixture images need capture times, time-zone offsets, camera make and model, and an
//! orientation flag. `exiftool` is not a dependency we want in CI, and the available Rust EXIF
//! crates are readers, so this module writes the handful of tags the picker actually reads. It
//! emits a little-endian TIFF structure inside a JPEG APP1 segment, which is the layout every
//! EXIF reader (and every iPhone) understands.
//!
//! The tests read the output back with the independent `exif` crate, so a mistake here fails a
//! test rather than silently producing fixtures with no metadata.

/// The fields to write. Everything is optional so a fixture can exercise a partial tag set —
/// notably `datetime_original: None`, which is what the capture-time fallback order keys on.
#[derive(Debug, Clone, Default)]
pub struct ExifFields {
    pub make: Option<String>,
    pub model: Option<String>,
    /// IFD0 `DateTime` (tag 0x0132), the fallback when `DateTimeOriginal` is missing.
    pub datetime: Option<String>,
    /// Exif `DateTimeOriginal` (tag 0x9003).
    pub datetime_original: Option<String>,
    /// Exif `OffsetTime` (tag 0x9010).
    pub offset_time: Option<String>,
    /// Exif `OffsetTimeOriginal` (tag 0x9011).
    pub offset_time_original: Option<String>,
    /// EXIF orientation; 1 is upright.
    pub orientation: u16,
    pub pixel_x: u32,
    pub pixel_y: u32,
    /// A JPEG to store as IFD1's thumbnail, the way a camera stores a preview beside the original.
    pub thumbnail: Option<Vec<u8>>,
}

const TYPE_ASCII: u16 = 2;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;

const TAG_MAKE: u16 = 0x010F;
const TAG_MODEL: u16 = 0x0110;
const TAG_ORIENTATION: u16 = 0x0112;
const TAG_DATETIME: u16 = 0x0132;
const TAG_EXIF_IFD: u16 = 0x8769;
const TAG_THUMBNAIL_OFFSET: u16 = 0x0201;
const TAG_THUMBNAIL_LENGTH: u16 = 0x0202;
const TAG_DATETIME_ORIGINAL: u16 = 0x9003;
const TAG_OFFSET_TIME: u16 = 0x9010;
const TAG_OFFSET_TIME_ORIGINAL: u16 = 0x9011;
const TAG_PIXEL_X: u16 = 0xA002;
const TAG_PIXEL_Y: u16 = 0xA003;

#[derive(Debug)]
struct Entry {
    tag: u16,
    field_type: u16,
    count: u32,
    value: Vec<u8>,
}

fn ascii(tag: u16, s: &str) -> Entry {
    let mut value = s.as_bytes().to_vec();
    value.push(0);
    Entry {
        tag,
        field_type: TYPE_ASCII,
        count: u32::try_from(value.len()).unwrap_or(0),
        value,
    }
}

fn short(tag: u16, v: u16) -> Entry {
    Entry {
        tag,
        field_type: TYPE_SHORT,
        count: 1,
        value: v.to_le_bytes().to_vec(),
    }
}

fn long(tag: u16, v: u32) -> Entry {
    Entry {
        tag,
        field_type: TYPE_LONG,
        count: 1,
        value: v.to_le_bytes().to_vec(),
    }
}

/// Size of the IFD proper: entry count, entries, and the next-IFD pointer.
fn ifd_len(entries: &[Entry]) -> u32 {
    2 + 12 * u32::try_from(entries.len()).unwrap_or(0) + 4
}

/// Bytes needed after the IFD for values too large to sit inline, padded to even offsets.
fn data_len(entries: &[Entry]) -> u32 {
    let mut total = 0;
    for entry in entries {
        if entry.value.len() > 4 {
            total += u32::try_from(entry.value.len()).unwrap_or(0);
            if total % 2 == 1 {
                total += 1;
            }
        }
    }
    total
}

/// Serialize one IFD at `base` (its offset from the start of the TIFF header), pointing at `next`.
fn write_ifd(entries: &[Entry], base: u32, next: u32, out: &mut Vec<u8>) {
    let data_start = base + ifd_len(entries);
    let mut data: Vec<u8> = Vec::new();

    out.extend_from_slice(&u16::try_from(entries.len()).unwrap_or(0).to_le_bytes());
    for entry in entries {
        out.extend_from_slice(&entry.tag.to_le_bytes());
        out.extend_from_slice(&entry.field_type.to_le_bytes());
        out.extend_from_slice(&entry.count.to_le_bytes());
        if entry.value.len() <= 4 {
            let mut inline = entry.value.clone();
            inline.resize(4, 0);
            out.extend_from_slice(&inline);
        } else {
            let offset = data_start + u32::try_from(data.len()).unwrap_or(0);
            out.extend_from_slice(&offset.to_le_bytes());
            data.extend_from_slice(&entry.value);
            if data.len() % 2 == 1 {
                data.push(0);
            }
        }
    }
    out.extend_from_slice(&next.to_le_bytes());
    out.extend_from_slice(&data);
}

/// Build a complete APP1 segment: marker, length, `Exif\0\0`, and the TIFF structure.
#[must_use]
pub fn app1_segment(fields: &ExifFields) -> Vec<u8> {
    let mut exif_entries = Vec::new();
    if let Some(v) = &fields.datetime_original {
        exif_entries.push(ascii(TAG_DATETIME_ORIGINAL, v));
    }
    if let Some(v) = &fields.offset_time {
        exif_entries.push(ascii(TAG_OFFSET_TIME, v));
    }
    if let Some(v) = &fields.offset_time_original {
        exif_entries.push(ascii(TAG_OFFSET_TIME_ORIGINAL, v));
    }
    if fields.pixel_x > 0 {
        exif_entries.push(long(TAG_PIXEL_X, fields.pixel_x));
    }
    if fields.pixel_y > 0 {
        exif_entries.push(long(TAG_PIXEL_Y, fields.pixel_y));
    }

    let mut ifd0 = Vec::new();
    if let Some(v) = &fields.make {
        ifd0.push(ascii(TAG_MAKE, v));
    }
    if let Some(v) = &fields.model {
        ifd0.push(ascii(TAG_MODEL, v));
    }
    ifd0.push(short(TAG_ORIENTATION, fields.orientation));
    if let Some(v) = &fields.datetime {
        ifd0.push(ascii(TAG_DATETIME, v));
    }
    // Placeholder; the pointer is filled in once IFD0's layout (and therefore the Exif IFD's
    // offset) is known.
    ifd0.push(long(TAG_EXIF_IFD, 0));

    let ifd0_base = 8;
    let exif_base = ifd0_base + ifd_len(&ifd0) + data_len(&ifd0);
    let ifd1_base = exif_base + ifd_len(&exif_entries) + data_len(&exif_entries);

    if let Some(pointer) = ifd0.last_mut() {
        pointer.value = exif_base.to_le_bytes().to_vec();
    }

    // IFD1 holds the thumbnail. Both of its tags are inline, so the thumbnail itself sits directly
    // after the IFD.
    let thumbnail = fields.thumbnail.as_deref().unwrap_or(&[]);
    let thumbnail_offset = ifd1_base + ifd_len(&thumbnail_ifd(0, 0));
    let ifd1 = thumbnail_ifd(
        thumbnail_offset,
        u32::try_from(thumbnail.len()).unwrap_or(0),
    );
    let next_ifd = if thumbnail.is_empty() { 0 } else { ifd1_base };

    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&0x002A_u16.to_le_bytes());
    tiff.extend_from_slice(&ifd0_base.to_le_bytes());
    write_ifd(&ifd0, ifd0_base, next_ifd, &mut tiff);
    write_ifd(&exif_entries, exif_base, 0, &mut tiff);
    if !thumbnail.is_empty() {
        write_ifd(&ifd1, ifd1_base, 0, &mut tiff);
        tiff.extend_from_slice(thumbnail);
    }

    let mut segment = Vec::new();
    segment.extend_from_slice(&[0xFF, 0xE1]);
    // Length counts itself plus the payload, and does not include the marker.
    let payload_len = 2 + 6 + u32::try_from(tiff.len()).unwrap_or(0);
    segment.extend_from_slice(&u16::try_from(payload_len).unwrap_or(u16::MAX).to_be_bytes());
    segment.extend_from_slice(b"Exif\0\0");
    segment.extend_from_slice(&tiff);
    segment
}

fn thumbnail_ifd(offset: u32, length: u32) -> Vec<Entry> {
    vec![
        long(TAG_THUMBNAIL_OFFSET, offset),
        long(TAG_THUMBNAIL_LENGTH, length),
    ]
}

/// Splice an APP1 segment directly after the JPEG start-of-image marker.
#[must_use]
pub fn inject(jpeg: &[u8], fields: &ExifFields) -> Vec<u8> {
    let mut out = Vec::with_capacity(jpeg.len() + 512);
    if jpeg.starts_with(&[0xFF, 0xD8]) {
        out.extend_from_slice(&[0xFF, 0xD8]);
        out.extend_from_slice(&app1_segment(fields));
        out.extend_from_slice(&jpeg[2..]);
    } else {
        // Not a JPEG: return it unchanged rather than corrupting it with a stray segment.
        out.extend_from_slice(jpeg);
    }
    out
}

/// `2026-07-04T16:02:00` -> `2026:07:04 16:02:00`, the form EXIF stores.
#[must_use]
pub fn exif_datetime(local: &str) -> String {
    local.replace('-', ":").replace('T', " ")
}

/// Offset in minutes -> `+02:00`, the form EXIF stores.
#[must_use]
pub fn exif_offset(minutes: i16) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let abs = minutes.unsigned_abs();
    format!("{}{:02}:{:02}", sign, abs / 60, abs % 60)
}
