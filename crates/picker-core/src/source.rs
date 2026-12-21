//! Where bytes come from.
//!
//! Everything downstream talks to the library through [`Source`], never through `std::fs`, so the
//! same pipeline can be pointed at a mounted SMB share, a local directory, or a counting fake in a
//! test. `read_range` exists because the mounted share is reached over wifi: opening a file and
//! reading 200 KB when 8 KB decides the metadata turns a two-minute sync into a long one.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};

/// A reader that can also seek, so EXIF parsers can be handed a stream rather than a path.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek + ?Sized> ReadSeek for T {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
}

/// One entry of a directory listing. Sizes and times come from the listing's own stat, so building a
/// listing costs one round trip per entry and no file reads at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub rel: PathBuf,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: i64,
}

/// Metadata for a single path, used for the root and for the reachability probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryMeta {
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: i64,
}

/// A file to read. Only the relative path and the size, which the caller already has from the
/// listing, so no extra round trip is needed to open it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRef {
    pub rel: PathBuf,
    pub size: u64,
}

impl FileRef {
    #[must_use]
    pub fn new(rel: impl Into<PathBuf>, size: u64) -> Self {
        Self {
            rel: rel.into(),
            size,
        }
    }
}

/// A photo library, wherever it lives.
pub trait Source: Send + Sync {
    /// Whether the library is reachable at all.
    ///
    /// Defaults to a plain stat; a source that can hang (an SMB mount that has gone away) overrides
    /// this with a watchdog so an unreachable NAS reports as offline instead of stalling a run.
    fn probe(&self, _timeout: Duration) -> bool {
        self.stat(Path::new("")).is_ok_and(|meta| meta.is_some())
    }

    /// Stat one path. `None` when it does not exist.
    fn stat(&self, rel: &Path) -> Result<Option<EntryMeta>>;

    /// List a directory. Never reads file contents.
    fn list_dir(&self, rel: &Path) -> Result<Vec<DirEntry>>;

    /// Read at most `len` bytes at `offset`, fewer at end of file.
    fn read_range(&self, file: &FileRef, offset: u64, len: u32) -> Result<Vec<u8>>;

    /// Open the whole file. A last resort: only for disambiguating a fingerprint collision.
    fn open(&self, file: &FileRef) -> Result<Box<dyn ReadSeek>>;
}

/// A directory on the machine, typically a mounted share.
#[derive(Debug, Clone)]
pub struct LocalFs {
    root: PathBuf,
}

impl LocalFs {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn full(&self, rel: &Path) -> PathBuf {
        if rel.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }
}

impl Source for LocalFs {
    fn probe(&self, timeout: Duration) -> bool {
        // A stale SMB mount blocks in the syscall rather than failing, so the stat runs on a
        // detached thread and the caller only waits as long as it said it would. If the mount is
        // truly wedged, the thread stays blocked and the run reports offline, which is the outcome
        // that lets the app open and browse from the cache.
        let root = self.root.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let reachable = fs::metadata(&root).is_ok();
            let _ = sender.send(reachable);
        });
        receiver.recv_timeout(timeout).unwrap_or(false)
    }

    fn stat(&self, rel: &Path) -> Result<Option<EntryMeta>> {
        let path = self.full(rel);
        match fs::metadata(&path) {
            Ok(meta) => Ok(Some(EntryMeta {
                kind: if meta.is_dir() {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                },
                size: meta.len(),
                mtime: mtime_of(&meta),
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("stat {}", path.display())),
        }
    }

    fn list_dir(&self, rel: &Path) -> Result<Vec<DirEntry>> {
        let dir = self.full(rel);
        let reader = fs::read_dir(&dir).with_context(|| format!("listing {}", dir.display()))?;
        let mut entries = Vec::new();
        for entry in reader {
            let entry = entry.with_context(|| format!("listing {}", dir.display()))?;
            let meta = entry
                .metadata()
                .with_context(|| format!("stat {}", entry.path().display()))?;
            entries.push(DirEntry {
                rel: rel.join(entry.file_name()),
                kind: if meta.is_dir() {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                },
                size: meta.len(),
                mtime: mtime_of(&meta),
            });
        }
        Ok(entries)
    }

    fn read_range(&self, file: &FileRef, offset: u64, len: u32) -> Result<Vec<u8>> {
        let path = self.full(&file.rel);
        let mut handle =
            fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?;
        handle
            .seek(SeekFrom::Start(offset))
            .with_context(|| format!("seeking {}", path.display()))?;
        let mut buffer = Vec::with_capacity(len as usize);
        handle
            .take(u64::from(len))
            .read_to_end(&mut buffer)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(buffer)
    }

    fn open(&self, file: &FileRef) -> Result<Box<dyn ReadSeek>> {
        let path = self.full(&file.rel);
        let handle =
            fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?;
        Ok(Box::new(handle))
    }
}

/// Modification time in nanoseconds.
///
/// Seconds are not enough: two syncs a moment apart would compare equal, and a file replaced in
/// that window would look untouched. Nanoseconds keeps whatever precision the filesystem reports
/// (APFS has it; SMB usually does) and still fits an i64 until 2262.
fn mtime_of(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| {
            i64::try_from(since.as_nanos()).unwrap_or(i64::MAX)
        })
}

/// A `Read + Seek` view over a [`Source`], so a parser that wants a stream still goes through the
/// source's byte accounting. The head of the file is pre-loaded because the caller had to read it
/// for the fingerprint anyway; anything beyond it costs a real read.
pub struct SourceReader<'a> {
    source: &'a dyn Source,
    file: FileRef,
    head: Vec<u8>,
    pos: u64,
    reads: std::cell::Cell<usize>,
}

impl<'a> SourceReader<'a> {
    #[must_use]
    pub fn new(source: &'a dyn Source, file: FileRef, head: Vec<u8>) -> Self {
        Self {
            source,
            file,
            head,
            pos: 0,
            reads: std::cell::Cell::new(0),
        }
    }

    /// How many range reads this reader had to make beyond the pre-loaded head.
    #[must_use]
    pub fn extra_reads(&self) -> usize {
        self.reads.get()
    }
}

impl std::fmt::Debug for SourceReader<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SourceReader")
            .field("rel", &self.file.rel)
            .field("size", &self.file.size)
            .field("pos", &self.pos)
            .field("head", &self.head.len())
            .finish_non_exhaustive()
    }
}

impl Read for SourceReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() || self.pos >= self.file.size {
            return Ok(0);
        }
        let remaining = self.file.size - self.pos;
        let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(0);

        if self.pos < self.head.len() as u64 {
            let start = usize::try_from(self.pos).unwrap_or(0);
            let count = want.min(self.head.len() - start);
            buf[..count].copy_from_slice(&self.head[start..start + count]);
            self.pos += count as u64;
            return Ok(count);
        }

        let chunk = self
            .source
            .read_range(
                &self.file,
                self.pos,
                u32::try_from(want).unwrap_or(u32::MAX),
            )
            .map_err(std::io::Error::other)?;
        self.reads.set(self.reads.get() + 1);
        let count = chunk.len().min(want);
        buf[..count].copy_from_slice(&chunk[..count]);
        self.pos += count as u64;
        Ok(count)
    }
}

impl Seek for SourceReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => i128::from(self.file.size) + i128::from(offset),
            SeekFrom::Current(offset) => i128::from(self.pos) + i128::from(offset),
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                anyhow!("seek before start"),
            ));
        }
        self.pos = u64::try_from(target).unwrap_or(u64::MAX);
        Ok(self.pos)
    }
}

/// A source over a real directory tree, for tests and for reading fixtures.
#[must_use]
pub fn local(root: impl Into<PathBuf>) -> LocalFs {
    LocalFs::new(root)
}

/// The default location of a library's index.
///
/// The path is derived from the library root so that pointing the CLI at two different shares does
/// not mix their catalogs.
#[must_use]
pub fn default_index_path(root: &Path) -> PathBuf {
    let slug: String = root
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    let slug = if slug.is_empty() {
        "library".to_string()
    } else {
        slug
    };
    let base = std::env::var_os("HOME").map_or_else(
        || PathBuf::from("."),
        |home| PathBuf::from(home).join("Library/Application Support"),
    );
    base.join("PhotoPicker").join(slug).join("index.sqlite")
}
