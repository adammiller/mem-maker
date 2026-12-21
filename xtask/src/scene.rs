//! Synthetic scenes and the transitions that turn one scene into a family of test cases.
//!
//! Every operation is integer-only so that a fixture regenerated on an arm64 Mac and on an x86 CI
//! runner is byte-identical. The scenes carry deliberate high-frequency texture: it is what makes
//! variance-of-Laplacian separate a sharp frame from a blurred one, which is the property M6 needs
//! to test.

use crate::rng::{Rng, byte, mix};
use image::{Rgb, RgbImage};

/// The look of a scene. Distinct styles exist so that "unrelated scenes" in one event really are
/// unrelated, rather than two copies of the same generator output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Harbor,
    Party,
    Hike,
    Cake,
    Beach,
    TrailNight,
    City,
    Marker,
    /// Flat UI-like content for screenshot fixtures: no photographic texture, because a real
    /// screenshot has none and because fine noise would make the PNG enormous.
    Screen,
}

impl Style {
    /// Top and bottom of the background gradient.
    const fn palette(self) -> ([i32; 3], [i32; 3]) {
        match self {
            Self::Harbor => ([96, 148, 196], [32, 64, 96]),
            Self::Party => ([120, 52, 44], [44, 20, 24]),
            Self::Hike => ([120, 150, 96], [40, 64, 36]),
            Self::Cake => ([200, 150, 170], [96, 56, 72]),
            Self::Beach => ([196, 196, 170], [96, 128, 150]),
            Self::TrailNight => ([40, 44, 58], [10, 12, 20]),
            Self::City => ([52, 56, 70], [16, 18, 26]),
            Self::Marker => ([128, 128, 128], [64, 64, 64]),
            Self::Screen => ([242, 242, 246], [208, 212, 222]),
        }
    }

    /// Whether this style carries photographic texture. One-pixel noise would be destroyed by JPEG
    /// and bloat a PNG, so the texture sits on 2x2 blocks: still high-frequency enough for
    /// variance-of-Laplacian to separate sharp from blurred, but compressible.
    const fn textured(self) -> bool {
        !matches!(self, Self::Screen)
    }
}

/// Render one scene. Same `(style, seed, w, h)` always gives the same pixels.
#[must_use]
pub fn render(style: Style, seed: u64, w: u32, h: u32) -> RgbImage {
    let (top, bottom) = style.palette();
    let wi = i32::try_from(w.max(1)).unwrap_or(1);
    let hi = i32::try_from(h.max(1)).unwrap_or(1);
    let denom = (hi - 1).max(1);

    // Blobs stand in for subjects. Coordinates and radii are fixed point over 1024 so the same
    // layout survives any image size.
    let mut rng = Rng::new(seed ^ (style as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut blobs = [[0_i32; 6]; 5];
    for blob in &mut blobs {
        blob[0] = rng.range(0, 1024);
        blob[1] = rng.range(0, 1024);
        blob[2] = rng.range(90, 320);
        blob[3] = rng.range(40, 256);
        blob[4] = rng.range(40, 256);
        blob[5] = rng.range(40, 256);
    }

    let mut img = RgbImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let xi = i32::try_from(x).unwrap_or(0);
        let yi = i32::try_from(y).unwrap_or(0);
        // Flat UI content keeps a solid background: smooth gradients are what make a PNG of a
        // screenshot large, and a real screenshot has flat areas anyway.
        let t = if style.textured() {
            (yi * 255) / denom
        } else {
            0
        };

        let mut c = [0_i32; 3];
        for (slot, (top_ch, bottom_ch)) in c.iter_mut().zip(top.iter().zip(bottom.iter())) {
            *slot = (top_ch * (255 - t) + bottom_ch * t) / 255;
        }

        let xf = (xi * 1024) / wi;
        let yf = (yi * 1024) / hi;
        for blob in &blobs {
            let dx = xf - blob[0];
            let dy = yf - blob[1];
            let d2 = dx * dx + dy * dy;
            let r2 = blob[2] * blob[2];
            if d2 < r2 {
                if style.textured() {
                    let keep = (d2 * 255) / r2;
                    let take = 255 - keep;
                    for (i, slot) in c.iter_mut().enumerate() {
                        *slot = (*slot * keep + blob[3 + i] * take) / 255;
                    }
                } else {
                    for (i, slot) in c.iter_mut().enumerate() {
                        *slot = blob[3 + i];
                    }
                }
            }
        }

        // High-frequency detail on 2x2 blocks: a blur destroys it, while compressing far better than
        // per-pixel noise would. The amplitude is modest on purpose — a blur flattens it completely
        // either way, and a louder texture only inflates the files.
        let texture = if style.textured() {
            let block_x = x / 2;
            let block_y = y / 2;
            let noise = byte(mix(seed, u64::from(block_x), u64::from(block_y))) - 128;
            let checker =
                if (i32::try_from(block_x).unwrap_or(0) + i32::try_from(block_y).unwrap_or(0)) % 2
                    == 0
                {
                    12
                } else {
                    -12
                };
            (noise * 16) / 128 + checker
        } else {
            0
        };
        for slot in &mut c {
            *slot = (*slot + texture).clamp(0, 255);
        }

        *px = Rgb([
            u8::try_from(c[0]).unwrap_or(0),
            u8::try_from(c[1]).unwrap_or(0),
            u8::try_from(c[2]).unwrap_or(0),
        ]);
    }

    markers(&mut img);
    img
}

/// A bright marker high on the left and a dark one low on the right, so a wrong orientation or a
/// wrong crop is visible to a test rather than merely plausible.
fn markers(img: &mut RgbImage) {
    let (w, h) = img.dimensions();
    let size = (w.min(h) / 18).max(6);
    let bright = (w / 8 - size / 2, h / 8 - size / 2, Rgb([255_u8, 255, 255]));
    let dark = (
        7 * w / 8 - size / 2,
        7 * h / 8 - size / 2,
        Rgb([0_u8, 0, 0]),
    );
    for (origin_x, origin_y, colour) in [bright, dark] {
        for dy in 0..size {
            for dx in 0..size {
                let x = origin_x + dx;
                let y = origin_y + dy;
                if x < w && y < h {
                    img.put_pixel(x, y, colour);
                }
            }
        }
    }
}

/// Scale every channel by `percent`. 6 reads as badly underexposed, 520 as blown highlights, and
/// 45 as dim but correctly exposed — the three cases M6 has to tell apart.
#[must_use]
pub fn scale(img: &RgbImage, percent: i32) -> RgbImage {
    let mut out = img.clone();
    for px in out.pixels_mut() {
        for channel in px.0.iter_mut() {
            *channel =
                u8::try_from((i32::from(*channel) * percent / 100).clamp(0, 255)).unwrap_or(0);
        }
    }
    out
}

/// Three box-blur passes, which approximate a Gaussian closely enough to be a real defocus without
/// introducing any floating point.
#[must_use]
pub fn blur(img: &RgbImage, radius: u32) -> RgbImage {
    let radius = i32::try_from(radius).unwrap_or(0);
    let mut current = img.clone();
    for _ in 0..3 {
        current = box_horizontal(&current, radius);
        current = box_vertical(&current, radius);
    }
    current
}

fn box_horizontal(img: &RgbImage, r: i32) -> RgbImage {
    let (w, h) = img.dimensions();
    let wi = i32::try_from(w).unwrap_or(1);
    let n = i64::from(2 * r + 1);
    let mut out = RgbImage::new(w, h);
    for y in 0..h {
        let mut sum = [0_i64; 3];
        for k in -r..=r {
            let x = u32::try_from(k.clamp(0, wi - 1)).unwrap_or(0);
            let p = img.get_pixel(x, y);
            for (slot, channel) in sum.iter_mut().zip(p.0.iter()) {
                *slot += i64::from(*channel);
            }
        }
        for x in 0..wi {
            let averaged = sum.map(|s| u8::try_from(s / n).unwrap_or(0));
            out.put_pixel(u32::try_from(x).unwrap_or(0), y, Rgb(averaged));
            let add = u32::try_from((x + r + 1).clamp(0, wi - 1)).unwrap_or(0);
            let sub = u32::try_from((x - r).clamp(0, wi - 1)).unwrap_or(0);
            let pa = img.get_pixel(add, y);
            let ps = img.get_pixel(sub, y);
            for (i, slot) in sum.iter_mut().enumerate() {
                *slot += i64::from(pa.0[i]) - i64::from(ps.0[i]);
            }
        }
    }
    out
}

fn box_vertical(img: &RgbImage, r: i32) -> RgbImage {
    let (w, h) = img.dimensions();
    let hi = i32::try_from(h).unwrap_or(1);
    let n = i64::from(2 * r + 1);
    let mut out = RgbImage::new(w, h);
    for x in 0..w {
        let mut sum = [0_i64; 3];
        for k in -r..=r {
            let y = u32::try_from(k.clamp(0, hi - 1)).unwrap_or(0);
            let p = img.get_pixel(x, y);
            for (slot, channel) in sum.iter_mut().zip(p.0.iter()) {
                *slot += i64::from(*channel);
            }
        }
        for y in 0..hi {
            let averaged = sum.map(|s| u8::try_from(s / n).unwrap_or(0));
            out.put_pixel(x, u32::try_from(y).unwrap_or(0), Rgb(averaged));
            let add = u32::try_from((y + r + 1).clamp(0, hi - 1)).unwrap_or(0);
            let sub = u32::try_from((y - r).clamp(0, hi - 1)).unwrap_or(0);
            let pa = img.get_pixel(x, add);
            let ps = img.get_pixel(x, sub);
            for (i, slot) in sum.iter_mut().enumerate() {
                *slot += i64::from(pa.0[i]) - i64::from(ps.0[i]);
            }
        }
    }
    out
}

/// Move the content by `(dx, dy)` with edge replication, so a shift never introduces a black band
/// that would dominate a perceptual hash.
#[must_use]
pub fn shift(img: &RgbImage, dx: i32, dy: i32) -> RgbImage {
    let (w, h) = img.dimensions();
    let wi = i32::try_from(w).unwrap_or(1);
    let hi = i32::try_from(h).unwrap_or(1);
    let mut out = RgbImage::new(w, h);
    for (x, y, px) in out.enumerate_pixels_mut() {
        let sx = u32::try_from((i32::try_from(x).unwrap_or(0) - dx).clamp(0, wi - 1)).unwrap_or(0);
        let sy = u32::try_from((i32::try_from(y).unwrap_or(0) - dy).clamp(0, hi - 1)).unwrap_or(0);
        *px = *img.get_pixel(sx, sy);
    }
    out
}

/// Crop a centred fraction of each dimension away, then keep the original dimensions by leaving
/// the crop at its cropped size. Callers record the resulting dimensions.
#[must_use]
pub fn crop_fraction(img: &RgbImage, percent: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let keep_w = (u64::from(w) * u64::from(100 - percent.min(50)) / 100) as u32;
    let keep_h = (u64::from(h) * u64::from(100 - percent.min(50)) / 100) as u32;
    let x0 = (w - keep_w) / 2;
    let y0 = (h - keep_h) / 2;
    image::imageops::crop_imm(img, x0, y0, keep_w.max(1), keep_h.max(1)).to_image()
}

/// Rotate 90 degrees counter-clockwise. Applied before an EXIF orientation of 6 is written, so a
/// correct orientation pass in M2 restores the scene upright.
#[must_use]
pub fn rotate_ccw(img: &RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let mut out = RgbImage::new(h, w);
    for (x, y, px) in out.enumerate_pixels_mut() {
        // out(x, y) = in(w - 1 - y, x)
        let sx = w - 1 - y;
        let sy = x;
        *px = *img.get_pixel(sx, sy);
    }
    out
}
