//! Bringing the catalog up to date with the library.
//!
//! The shape of a sync is dictated by the network: a listing costs one round trip per entry and a
//! file open costs another, so the walk lists (cheap, stat only), compares against the index
//! (free), and only the files whose size or modification time changed are opened at all. A second
//! sync of an unchanged tree therefore opens no files, which is the property the tests assert.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};

use crate::exifread;
use crate::index::{Folder, Index};
use crate::model::{MediaKind, Photo};
use crate::scan::{self, FileKind, TimeInfo};
use crate::source::{EntryKind, FileRef, Source, SourceReader};

/// How much of a file is read for the fingerprint: the head, and enough of the tail to notice an
/// edit at the end. Neither of these is the middle of the file.
pub const HEAD_BYTES: u32 = 64 * 1024;
pub const TAIL_BYTES: u32 = 64 * 1024;

/// Reads in flight. Enough to hide wifi latency without burying a small NAS.
pub const DEFAULT_WORKERS: usize = 16;

/// A week. Editing a file in place does not change its folder's modification time, so the folder
/// shortcut is periodically overridden by a full check.
pub const DEFAULT_FULL_CHECK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Debug, Clone)]
pub struct SyncOpts {
    /// Library-relative path prefixes to leave alone entirely, such as the answer-key folders.
    pub exclude: Vec<String>,
    pub full_check_interval: Duration,
    pub workers: usize,
    pub probe_timeout: Duration,
    pub now: DateTime<Utc>,
}

impl Default for SyncOpts {
    fn default() -> Self {
        Self {
            exclude: Vec::new(),
            full_check_interval: DEFAULT_FULL_CHECK,
            workers: DEFAULT_WORKERS,
            probe_timeout: Duration::from_secs(10),
            now: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncStats {
    pub directories_scanned: usize,
    pub directories_skipped: usize,
    pub files_seen: usize,
    pub added: usize,
    pub changed: usize,
    pub moved: usize,
    pub unchanged: usize,
    /// Photos in a folder whose own modification time had not changed, so they were not re-checked.
    pub presumed_unchanged: usize,
    pub missing: usize,
    pub skipped_video: usize,
    pub skipped_other: usize,
    pub failed: usize,
    /// Range reads issued for metadata, which is the number a slow share makes expensive.
    pub reads: usize,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOutcome {
    Complete(SyncStats),
    /// The library could not be reached. The catalog stays as it was and the app runs from cache.
    Offline(String),
}

#[derive(Debug)]
struct PendingFile {
    rel: String,
    path: std::path::PathBuf,
    size: u64,
    mtime: i64,
    kind: MediaKind,
}

#[derive(Debug)]
struct ScannedFile {
    rel: String,
    size: u64,
    mtime: i64,
    kind: MediaKind,
    fingerprint: [u8; 16],
    time: TimeInfo,
    width: u32,
    height: u32,
    orientation: u16,
    make: Option<String>,
    model: Option<String>,
    gps: Option<(f64, f64)>,
    suspect: bool,
    screenshot: bool,
    reads: usize,
}

impl ScannedFile {
    fn into_photo(self, id: i64, dir: String, indexed_at: i64) -> Photo {
        Photo {
            id,
            fingerprint: self.fingerprint,
            full_hash: None,
            path: self.rel,
            dir,
            size: self.size,
            mtime: self.mtime,
            kind: self.kind,
            captured_at_utc: self.time.utc,
            captured_local: self.time.local,
            utc_offset_min: self.time.offset_min,
            time_source: self.time.source,
            width: self.width,
            height: self.height,
            orientation: self.orientation,
            camera_make: self.make,
            camera_model: self.model,
            gps: self.gps,
            screenshot_suspect: self.suspect,
            is_screenshot: self.screenshot,
            indexed_at,
            missing_since: None,
        }
    }
}

/// Walk the library and update the catalog.
pub fn sync(source: &dyn Source, index: &mut Index, opts: &SyncOpts) -> Result<SyncOutcome> {
    if !source.probe(opts.probe_timeout) {
        return Ok(SyncOutcome::Offline(
            "the photo library is not reachable; working from the local index".to_string(),
        ));
    }

    let root = source
        .stat(Path::new(""))?
        .context("the library root disappeared mid-sync")?;
    if root.kind != EntryKind::Dir {
        bail!("the library root is not a directory");
    }

    let mut stats = SyncStats::default();
    let mut pending = Vec::new();
    let mut seen = HashSet::new();
    let mut visited = HashSet::new();
    let mut scanned_dirs = Vec::new();
    let mut stack: Vec<(String, i64)> = vec![(String::new(), root.mtime)];

    while let Some((dir, dir_mtime)) = stack.pop() {
        // Visiting a directory twice would mean the folder graph has a cycle, which should be
        // impossible; ignoring the second visit keeps a corrupted catalog from hanging a sync.
        if !visited.insert(dir.clone()) {
            continue;
        }
        if is_excluded(&dir, &opts.exclude) {
            continue;
        }

        let stored = index.folder(&dir)?;
        let shortcut = stored.as_ref().is_some_and(|folder| {
            folder.mtime == dir_mtime
                && opts.now.timestamp() - folder.last_full_check
                    < i64::try_from(opts.full_check_interval.as_secs()).unwrap_or(i64::MAX)
        });
        if shortcut {
            stats.directories_skipped += 1;
            stats.presumed_unchanged += index.photos_in_dir(&dir)?.len();
            // The folder itself is unchanged, but a change inside a child folder does not touch its
            // parent's modification time, so the known children are still walked — with a fresh
            // stat each. Pushing the stored mtime instead would match trivially and skip the child
            // as well, which would hide every change below the first unchanged level.
            for child in index.child_folders(&dir)? {
                let current = source
                    .stat(Path::new(&child.path))?
                    .map_or(child.mtime, |meta| meta.mtime);
                stack.push((child.path, current));
            }
            continue;
        }

        let entries = source
            .list_dir(Path::new(&dir))
            .with_context(|| format!("listing {dir}"))?;
        stats.directories_scanned += 1;
        scanned_dirs.push(dir.clone());

        for entry in entries {
            let rel = rel_string(&entry.rel);
            if entry.kind == EntryKind::Dir {
                stack.push((rel, entry.mtime));
                continue;
            }
            seen.insert(rel.clone());
            stats.files_seen += 1;
            match scan::classify(&entry.rel) {
                None => stats.skipped_other += 1,
                Some(FileKind::Video) => stats.skipped_video += 1,
                Some(FileKind::Photo(kind)) => pending.push(PendingFile {
                    rel,
                    path: entry.rel.clone(),
                    size: entry.size,
                    mtime: entry.mtime,
                    kind,
                }),
            }
        }

        index.put_folder(&Folder {
            path: dir.clone(),
            parent: parent_of(&dir),
            mtime: dir_mtime,
            last_full_check: opts.now.timestamp(),
        })?;
    }

    // Compare against the catalog before opening anything: an unchanged file costs no reads at all.
    let mut to_scan = Vec::new();
    for file in pending {
        match index.photo_at(&file.rel)? {
            Some(existing) if existing.size == file.size && existing.mtime == file.mtime => {
                if existing.missing_since.is_some() {
                    index.clear_missing(existing.id)?;
                }
                stats.unchanged += 1;
            }
            _ => to_scan.push(file),
        }
    }

    let (scanned, failures) = scan_parallel(source, &to_scan, opts.workers);
    stats.failed = failures.len();
    stats.failures = failures;
    stats.reads = scanned.iter().map(|item| item.reads).sum();

    for item in scanned {
        let dir = parent_of(&item.rel);
        let existing = index.photo_at(&item.rel)?;
        if let Some(row) = existing {
            index.put(&item.into_photo(row.id, dir, opts.now.timestamp()))?;
            stats.changed += 1;
            continue;
        }

        // A path we have never seen may be a file that moved or was renamed: the fingerprint is
        // what carries its history across.
        let candidates = index.photos_with_fingerprint(&item.fingerprint)?;
        let moved = candidates
            .into_iter()
            .find(|candidate| candidate.path != item.rel && !seen.contains(&candidate.path));
        match moved {
            Some(previous) => {
                index.put(&item.into_photo(previous.id, dir, opts.now.timestamp()))?;
                stats.moved += 1;
            }
            None => {
                index.put(&item.into_photo(0, dir, opts.now.timestamp()))?;
                stats.added += 1;
            }
        }
    }

    // Anything the listing no longer contains, in a directory that was actually re-listed, is gone.
    for dir in &scanned_dirs {
        for row in index.photos_in_dir(dir)? {
            if !seen.contains(&row.path) && row.missing_since.is_none() {
                index.set_missing(row.id, Some(opts.now.timestamp()))?;
                stats.missing += 1;
            }
        }
    }

    // A directory that disappeared takes its subtree with it.
    for folder in index.all_folders()? {
        if visited.contains(&folder.path) || is_excluded(&folder.path, &opts.exclude) {
            continue;
        }
        for row in index.photos_in_dir(&folder.path)? {
            if row.missing_since.is_none() {
                index.set_missing(row.id, Some(opts.now.timestamp()))?;
                stats.missing += 1;
            }
        }
        index.remove_folder(&folder.path)?;
    }

    Ok(SyncOutcome::Complete(stats))
}

fn scan_parallel(
    source: &dyn Source,
    pending: &[PendingFile],
    workers: usize,
) -> (Vec<ScannedFile>, Vec<String>) {
    if pending.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let workers = workers.clamp(1, pending.len());
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Result<ScannedFile>>> = Mutex::new(Vec::with_capacity(pending.len()));

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = pending.get(index) else {
                        break;
                    };
                    let outcome = scan_one(source, file);
                    results.lock().expect("scan results").push(outcome);
                }
            });
        }
    });

    let mut scanned = Vec::new();
    let mut failures = Vec::new();
    for outcome in results.into_inner().expect("scan results") {
        match outcome {
            Ok(item) => scanned.push(item),
            Err(error) => failures.push(format!("{error:#}")),
        }
    }
    scanned.sort_by(|left, right| left.rel.cmp(&right.rel));
    (scanned, failures)
}

fn scan_one(source: &dyn Source, file: &PendingFile) -> Result<ScannedFile> {
    let reference = FileRef::new(file.path.clone(), file.size);

    let head_len = u32::try_from(file.size.min(u64::from(HEAD_BYTES))).unwrap_or(HEAD_BYTES);
    let head = if head_len == 0 {
        Vec::new()
    } else {
        source.read_range(&reference, 0, head_len)?
    };
    let mut reads = 1;

    let mut hasher = blake3::Hasher::new();
    hasher.update(&file.size.to_le_bytes());
    hasher.update(&head);
    if file.size > u64::from(HEAD_BYTES) {
        let start = file.size.saturating_sub(u64::from(TAIL_BYTES));
        let tail = source.read_range(&reference, start, TAIL_BYTES)?;
        hasher.update(&tail);
        reads += 1;
    }
    let mut fingerprint = [0_u8; 16];
    fingerprint.copy_from_slice(&hasher.finalize().as_bytes()[..16]);

    let mut reader = SourceReader::new(source, reference, head.clone());
    let exif = exifread::read(&mut reader);
    reads += reader.extra_reads();

    let make = exif.as_ref().and_then(|summary| summary.make.clone());
    let model = exif.as_ref().and_then(|summary| summary.model.clone());
    let orientation = exif
        .as_ref()
        .map(|summary| summary.orientation)
        .filter(|value| *value != 0)
        .unwrap_or(1);
    let gps = exif.as_ref().and_then(|summary| summary.gps);
    let (width, height) = scan::image_size(&head).unwrap_or((0, 0));
    let (suspect, screenshot) =
        scan::screenshot_flags(file.kind, width, height, make.as_deref(), model.as_deref());
    let time = scan::resolve_time(exif.as_ref(), file_name(&file.rel), file.mtime);

    Ok(ScannedFile {
        rel: file.rel.clone(),
        size: file.size,
        mtime: file.mtime,
        kind: file.kind,
        fingerprint,
        time,
        width,
        height,
        orientation,
        make,
        model,
        gps,
        suspect,
        screenshot,
        reads,
    })
}

fn rel_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn parent_of(rel: &str) -> String {
    rel.rsplit_once('/')
        .map_or_else(String::new, |(head, _)| head.to_string())
}

fn is_excluded(path: &str, excludes: &[String]) -> bool {
    excludes.iter().any(|exclude| {
        let exclude = exclude.trim_matches('/');
        !exclude.is_empty() && (path == exclude || path.starts_with(&format!("{exclude}/")))
    })
}
