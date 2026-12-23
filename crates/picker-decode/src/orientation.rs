//! Applying EXIF orientation.
//!
//! iPhones store the sensor's frame and a flag rather than rotating the pixels, so every preview
//! has to be turned the right way up before anything looks at it. A preview that is sideways is
//! still recognisable to a person and confusing to a model, so this happens once, at production
//! time, and the cache only ever holds upright images.

use image::RgbImage;
use image::imageops;

/// Turn `image` according to its EXIF orientation tag (1 to 8). Unknown values are left alone.
#[must_use]
pub fn apply(image: RgbImage, orientation: u16) -> RgbImage {
    match orientation {
        2 => imageops::flip_horizontal(&image),
        3 => imageops::rotate180(&image),
        4 => imageops::flip_vertical(&image),
        // Transpose: rotate clockwise, then mirror horizontally.
        5 => imageops::flip_horizontal(&imageops::rotate90(&image)),
        6 => imageops::rotate90(&image),
        // Transverse: rotate anticlockwise, then mirror horizontally.
        7 => imageops::flip_horizontal(&imageops::rotate270(&image)),
        8 => imageops::rotate270(&image),
        _ => image,
    }
}
