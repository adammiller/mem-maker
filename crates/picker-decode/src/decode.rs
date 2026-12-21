//! Decoders: how an original becomes pixels.
//!
//! Each backend declares which container formats it can read so the chain can pick one without
//! knowing what is installed. `image` covers JPEG, PNG, TIFF and WebP; HEIC needs a platform
//! decoder and is added in M2's follow-up behind a feature, so a library of iPhone originals falls
//! through to the embedded preview or fails with a clear message rather than a panic.

use std::io::BufReader;

use anyhow::{Context, Result, bail};
use image::{DynamicImage, RgbImage};
use picker_core::MediaKind;
use picker_core::source::ReadSeek;

/// A backend that can turn a file into pixels.
pub trait Decoder: Send + Sync {
    fn supports(&self, kind: MediaKind) -> bool;

    /// Decode, downscaling so the long edge is at most `max_edge`.
    fn decode(&self, source: &mut dyn ReadSeek, max_edge: u32) -> Result<RgbImage>;
}

/// The `image` crate: the baseline for every format that does not need a platform library.
#[derive(Debug, Clone, Copy, Default)]
pub struct ImageDecoder;

impl Decoder for ImageDecoder {
    fn supports(&self, kind: MediaKind) -> bool {
        matches!(
            kind,
            MediaKind::Jpeg | MediaKind::Png | MediaKind::Tiff | MediaKind::Webp
        )
    }

    fn decode(&self, source: &mut dyn ReadSeek, max_edge: u32) -> Result<RgbImage> {
        let reader = image::ImageReader::new(BufReader::new(source))
            .with_guessed_format()
            .context("recognising the image format")?;
        let decoded: DynamicImage = reader.decode().context("decoding the image")?;
        Ok(resize_to_fit(decoded.to_rgb8(), max_edge))
    }
}

/// The decoder chain: the first backend that claims the format wins.
#[derive(Default)]
pub struct DecoderChain {
    decoders: Vec<Box<dyn Decoder>>,
}

impl std::fmt::Debug for DecoderChain {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DecoderChain")
            .field("decoders", &self.decoders.len())
            .finish()
    }
}

impl DecoderChain {
    #[must_use]
    pub fn new(decoders: Vec<Box<dyn Decoder>>) -> Self {
        Self { decoders }
    }

    /// The chain this build ships with.
    #[must_use]
    pub fn standard() -> Self {
        Self::new(vec![Box::new(ImageDecoder)])
    }

    #[must_use]
    pub fn supports(&self, kind: MediaKind) -> bool {
        self.decoders.iter().any(|decoder| decoder.supports(kind))
    }

    pub fn decode(
        &self,
        kind: MediaKind,
        source: &mut dyn ReadSeek,
        max_edge: u32,
    ) -> Result<RgbImage> {
        let decoder = self
            .decoders
            .iter()
            .find(|decoder| decoder.supports(kind))
            .with_context(|| format!("no decoder for {} files in this build", kind.as_str()))?;
        decoder.decode(source, max_edge)
    }
}

/// Downscale so the long edge is at most `max_edge`. Images already small enough are untouched, so
/// a preview never grows.
#[must_use]
pub fn resize_to_fit(image: RgbImage, max_edge: u32) -> RgbImage {
    let (width, height) = image.dimensions();
    let long_edge = width.max(height);
    if max_edge == 0 || long_edge <= max_edge {
        return image;
    }
    let scale = max_edge as f32 / long_edge as f32;
    let target_width = ((width as f32 * scale).round() as u32).max(1);
    let target_height = ((height as f32 * scale).round() as u32).max(1);
    image::imageops::resize(
        &image,
        target_width,
        target_height,
        image::imageops::FilterType::Triangle,
    )
}

/// Encode as JPEG. Previews are JPEG because every consumer reads it and the model's images are
/// sent as JPEG data URLs.
pub fn encode_jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>> {
    if quality == 0 || quality > 100 {
        bail!("JPEG quality must be between 1 and 100, not {quality}");
    }
    let mut buffer = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, quality);
    encoder
        .encode(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgb8,
        )
        .context("encoding the preview as JPEG")?;
    Ok(buffer)
}

/// Decode a standalone JPEG blob (an embedded preview, for instance).
pub fn decode_jpeg(bytes: &[u8]) -> Result<RgbImage> {
    let mut cursor = std::io::Cursor::new(bytes);
    ImageDecoder.decode(&mut cursor, u32::MAX)
}
