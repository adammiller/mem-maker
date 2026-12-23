//! The preview cache.
//!
//! Previews are files on the Mac's disk, addressed by fingerprint so a renamed original keeps its
//! rendition, and catalogued in SQLite so a lookup is a single query rather than a walk of the
//! cache tree. The cache has a size cap and evicts least recently used first, because a year of
//! working previews would otherwise fill the disk.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use picker_core::source::{FileRef, SourceReader};
use picker_core::{Index, MediaKind, Photo, Source};

use crate::PreviewSize;
use crate::decode::{self, DecoderChain};
use crate::embedded;
use crate::orientation;

/// Bumped when the pipeline changes what a cached preview looks like, so old files are not reused.
const PIPELINE_VERSION: u32 = 1;

/// Where a preview came from, which is recorded so the report and the metrics can tell an embedded
/// preview from a decoded one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewOrigin {
    /// A thumbnail Synology Photos had already made. Added in M3.
    Synology,
    /// A preview stored inside the original.
    Embedded,
    /// A full decode of the original.
    Decoded,
}

impl PreviewOrigin {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Synology => "synology",
            Self::Embedded => "embedded",
            Self::Decoded => "decoded",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "synology" => Self::Synology,
            "embedded" => Self::Embedded,
            "decoded" => Self::Decoded,
            _ => return None,
        })
    }
}

/// What `ensure` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewOutcome {
    /// Already cached; no read of the original at all.
    Hit(PathBuf),
    Produced {
        path: PathBuf,
        source: PreviewOrigin,
    },
}

impl PreviewOutcome {
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Hit(path) | Self::Produced { path, .. } => path,
        }
    }

    #[must_use]
    pub const fn is_hit(&self) -> bool {
        matches!(self, Self::Hit(_))
    }
}

/// A directory of preview files plus the catalog rows that describe them.
#[derive(Debug, Clone)]
pub struct PreviewCache {
    root: PathBuf,
    cap_bytes: u64,
    quality: u8,
}

impl PreviewCache {
    /// 20 GB by default, as the plan describes: a year fits, and older renditions are evicted first.
    pub const DEFAULT_CAP_BYTES: u64 = 20 * 1024 * 1024 * 1024;

    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            cap_bytes: Self::DEFAULT_CAP_BYTES,
            quality: 88,
        }
    }

    #[must_use]
    pub fn with_cap(mut self, cap_bytes: u64) -> Self {
        self.cap_bytes = cap_bytes;
        self
    }

    #[must_use]
    pub fn with_quality(mut self, quality: u8) -> Self {
        self.quality = quality;
        self
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where a preview lives. Fingerprint-based, so a renamed file keeps its preview.
    #[must_use]
    pub fn path_for(&self, photo: &Photo, size: PreviewSize) -> PathBuf {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&photo.fingerprint);
        hasher.update(size.as_str().as_bytes());
        hasher.update(&PIPELINE_VERSION.to_le_bytes());
        let digest = hasher.finalize().to_hex().to_string();
        self.root
            .join(&digest[0..2])
            .join(format!("{}-{}.jpg", &digest[2..18], size.as_str()))
    }

    /// The cached preview, if there is one. Never touches the library.
    ///
    /// A row whose file has vanished is dropped rather than returned, so an emptied cache directory
    /// repairs itself instead of handing back paths that do not exist.
    pub fn get(
        &self,
        index: &mut Index,
        photo: &Photo,
        size: PreviewSize,
        now: i64,
    ) -> Option<PathBuf> {
        let row = index.preview(photo.id, size.as_str()).ok()??;
        let path = PathBuf::from(&row.path);
        if !path.exists() {
            let _ = index.delete_preview(photo.id, size.as_str());
            return None;
        }
        let _ = index.touch_preview(photo.id, size.as_str(), now);
        Some(path)
    }

    /// Return the preview, producing it if it is not cached.
    pub fn ensure(
        &self,
        source: &dyn Source,
        index: &mut Index,
        photo: &Photo,
        size: PreviewSize,
        chain: &DecoderChain,
        now: i64,
    ) -> Result<PreviewOutcome> {
        if let Some(path) = self.get(index, photo, size, now) {
            return Ok(PreviewOutcome::Hit(path));
        }

        let (jpeg, origin) = self.produce(source, photo, size, chain)?;
        let path = self.path_for(photo, size);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        fs::write(&path, &jpeg).with_context(|| format!("writing {}", path.display()))?;

        index.put_preview(
            photo.id,
            size.as_str(),
            &path.to_string_lossy(),
            u64::try_from(jpeg.len()).unwrap_or(u64::MAX),
            origin.as_str(),
            now,
        )?;

        if size == PreviewSize::Grid {
            if let Some(hash) = thumbhash(&jpeg)? {
                index.set_thumbhash(photo.id, &hash)?;
            }
        }

        self.evict(index)?;
        Ok(PreviewOutcome::Produced {
            path,
            source: origin,
        })
    }

    fn produce(
        &self,
        source: &dyn Source,
        photo: &Photo,
        size: PreviewSize,
        chain: &DecoderChain,
    ) -> Result<(Vec<u8>, PreviewOrigin)> {
        let target = size.long_edge();
        let reference = FileRef::new(photo.path.clone(), photo.size);
        let head_len = u32::try_from(photo.size.min(u64::from(picker_core::sync::HEAD_BYTES)))
            .unwrap_or(picker_core::sync::HEAD_BYTES);
        let head = if head_len == 0 {
            Vec::new()
        } else {
            source.read_range(&reference, 0, head_len)?
        };

        // An embedded preview is the cheapest thing that can satisfy the request, but only when it
        // is actually big enough: upscaling a 160 px thumbnail to a working preview would be worse
        // than decoding.
        if let Some(embedded_jpeg) = embedded_preview(&photo.kind, &head, source, &reference)? {
            if let Ok(image) = decode::decode_jpeg(&embedded_jpeg) {
                let (width, height) = image.dimensions();
                if width.max(height) >= target {
                    let resized = decode::resize_to_fit(image, target);
                    return Ok((
                        decode::encode_jpeg(&resized, self.quality)?,
                        PreviewOrigin::Embedded,
                    ));
                }
            }
        }

        let mut reader = SourceReader::new(source, reference, head);
        let decoded = chain.decode(photo.kind, &mut reader, target)?;
        // Embedded previews are written upright by the camera; a decoded original is not.
        let upright = orientation::apply(decoded, photo.orientation);
        let resized = decode::resize_to_fit(upright, target);
        Ok((
            decode::encode_jpeg(&resized, self.quality)?,
            PreviewOrigin::Decoded,
        ))
    }

    /// Drop least recently used previews until the cache is inside its cap.
    ///
    /// This is the only place in the project that deletes a file, so it refuses to touch anything
    /// that is not inside the cache directory. A row that somehow points elsewhere — a hand-edited
    /// catalog, a moved cache root — is dropped from the catalog and its file is left alone. The
    /// library itself can therefore never be affected by eviction, however wrong the catalog is.
    fn evict(&self, index: &mut Index) -> Result<()> {
        let mut total = index.preview_bytes()?;
        if total <= self.cap_bytes {
            return Ok(());
        }
        // If the cache root cannot be resolved, delete nothing at all.
        let Ok(root) = fs::canonicalize(&self.root) else {
            return Ok(());
        };
        for row in index.previews_by_last_used()? {
            if total <= self.cap_bytes {
                break;
            }
            if let Ok(target) = fs::canonicalize(&row.path) {
                if target.starts_with(&root) {
                    let _ = fs::remove_file(&target);
                }
            }
            index.delete_preview(row.photo_id, &row.size)?;
            total = total.saturating_sub(row.bytes);
        }
        Ok(())
    }
}

fn embedded_preview(
    kind: &MediaKind,
    head: &[u8],
    source: &dyn Source,
    reference: &FileRef,
) -> Result<Option<Vec<u8>>> {
    match kind {
        MediaKind::Jpeg => Ok(embedded::jpeg_thumbnail(head)),
        MediaKind::Raw => {
            // The preview of a RAW is somewhere in the middle, so this needs the whole file.
            if reference.size > u64::from(u32::MAX) {
                bail!(
                    "{} is larger than 4 GB; RAW previews are read whole",
                    reference.rel.display()
                );
            }
            let mut reader = source.open(reference)?;
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut reader, &mut bytes)?;
            Ok(embedded::largest_jpeg(&bytes))
        }
        _ => Ok(None),
    }
}

/// A ThumbHash: about 25 bytes that decode to a blurred stand-in, so a grid can paint before any
/// thumbnail arrives.
fn thumbhash(jpeg: &[u8]) -> Result<Option<Vec<u8>>> {
    let Ok(image) = decode::decode_jpeg(jpeg) else {
        return Ok(None);
    };
    let small = decode::resize_to_fit(image, 100);
    let rgba = image::DynamicImage::ImageRgb8(small).to_rgba8();
    Ok(Some(thumbhash::rgba_to_thumb_hash(
        rgba.width() as usize,
        rgba.height() as usize,
        rgba.as_raw(),
    )))
}
