//! Previews that are already inside the file.
//!
//! Cameras and phones store a second, small JPEG beside the original: IFD1's thumbnail in a JPEG,
//! and a full-size preview in the maker data of a RAW. Reading either avoids decoding a 12 MP
//! original, which over wifi is the difference between a grid that appears and one that does not.

/// The largest JPEG embedded in `bytes`.
///
/// Used for RAW, where the preview is a plain JPEG somewhere in the file and no index says where.
/// Walking the start and end markers is the standard trick: it needs no knowledge of the container
/// and it degrades to "no preview" rather than a wrong one.
#[must_use]
pub fn largest_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut best: Option<(usize, Vec<u8>)> = None;
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == 0xFF && bytes[index + 1] == 0xD8 {
            if let Some(end) = find_jpeg_end(bytes, index + 2) {
                let candidate = &bytes[index..end];
                if best.as_ref().is_none_or(|(len, _)| candidate.len() > *len) {
                    best = Some((candidate.len(), candidate.to_vec()));
                }
                index = end;
                continue;
            }
        }
        index += 1;
    }
    best.map(|(_, jpeg)| jpeg)
}

fn find_jpeg_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut index = from;
    while index + 1 < bytes.len() {
        if bytes[index] == 0xFF && bytes[index + 1] == 0xD9 {
            return Some(index + 2);
        }
        index += 1;
    }
    None
}

/// The IFD1 thumbnail of a JPEG, if it has one.
#[must_use]
pub fn jpeg_thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    let tiff = app1_tiff(bytes)?;
    let (little_endian, ifd0) = tiff_header(tiff)?;
    let ifd1 = next_ifd(tiff, little_endian, ifd0)?;
    if ifd1 == 0 {
        return None;
    }
    let entries = ifd_entries(tiff, little_endian, ifd1)?;

    let mut offset = None;
    let mut length = None;
    for (tag, value) in entries {
        match tag {
            0x0201 => offset = Some(value),
            0x0202 => length = Some(value),
            _ => {}
        }
    }
    let start = usize::try_from(offset?).ok()?;
    let count = usize::try_from(length?).ok()?;
    let thumbnail = tiff.get(start..start.checked_add(count)?)?;
    // Only trust it if it really is a JPEG.
    if thumbnail.starts_with(&[0xFF, 0xD8]) {
        Some(thumbnail.to_vec())
    } else {
        None
    }
}

/// The TIFF structure inside the first APP1 segment.
fn app1_tiff(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut index = 2;
    while index + 4 <= bytes.len() {
        if bytes[index] != 0xFF {
            return None;
        }
        let marker = bytes[index + 1];
        if marker == 0xDA {
            // Start of scan: the header is over.
            return None;
        }
        let length = usize::from(u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]));
        let payload = bytes.get(index + 4..index + 2 + length)?;
        if marker == 0xE1 && payload.starts_with(b"Exif\0\0") {
            return payload.get(6..);
        }
        index += 2 + length;
    }
    None
}

fn tiff_header(tiff: &[u8]) -> Option<(bool, usize)> {
    let little_endian = match tiff.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let offset = read_u32(tiff, 4, little_endian)?;
    Some((little_endian, usize::try_from(offset).ok()?))
}

fn next_ifd(tiff: &[u8], little_endian: bool, ifd: usize) -> Option<usize> {
    let count = usize::from(read_u16(tiff, ifd, little_endian)?);
    let next_at = ifd.checked_add(2)?.checked_add(count.checked_mul(12)?)?;
    usize::try_from(read_u32(tiff, next_at, little_endian)?).ok()
}

/// `(tag, value)` for every entry whose value fits inline, which is what a thumbnail offset and
/// length both are.
fn ifd_entries(tiff: &[u8], little_endian: bool, ifd: usize) -> Option<Vec<(u16, u32)>> {
    let count = usize::from(read_u16(tiff, ifd, little_endian)?);
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = ifd.checked_add(2)?.checked_add(index.checked_mul(12)?)?;
        let tag = read_u16(tiff, at, little_endian)?;
        let value = read_u32(tiff, at + 8, little_endian)?;
        entries.push((tag, value));
    }
    Some(entries)
}

fn read_u16(bytes: &[u8], at: usize, little_endian: bool) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(at..at + 2)?.try_into().ok()?;
    Some(if little_endian {
        u16::from_le_bytes(slice)
    } else {
        u16::from_be_bytes(slice)
    })
}

fn read_u32(bytes: &[u8], at: usize, little_endian: bool) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
    Some(if little_endian {
        u32::from_le_bytes(slice)
    } else {
        u32::from_be_bytes(slice)
    })
}
