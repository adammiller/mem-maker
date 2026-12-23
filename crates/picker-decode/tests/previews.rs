//! M2 acceptance: previews come from the cheapest source, are cached, and stay upright.

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use image::RgbImage;
use picker_core::source::{DirEntry, EntryMeta, FileRef, ReadSeek};
use picker_core::{Index, LocalFs, MediaKind, Photo, Source, SyncOpts, SyncOutcome, sync};
use picker_decode::decode::{self, Decoder, DecoderChain};
use picker_decode::{
    PreviewCache, PreviewOrigin, PreviewOutcome, PreviewSize, Priority, WarmingQueue,
};

const GRID: PreviewSize = PreviewSize::Grid;
const WORKING: PreviewSize = PreviewSize::Working;

/// A source that counts reads and opens.
struct Counting {
    inner: LocalFs,
    reads: Mutex<Vec<(String, u64, u32)>>,
    opens: AtomicUsize,
}

impl Counting {
    fn new(root: &Path) -> Self {
        Self {
            inner: LocalFs::new(root),
            reads: Mutex::new(Vec::new()),
            opens: AtomicUsize::new(0),
        }
    }

    fn clear(&self) {
        self.reads.lock().expect("reads").clear();
        self.opens.store(0, Ordering::SeqCst);
    }

    fn read_count(&self) -> usize {
        self.reads.lock().expect("reads").len()
    }

    fn opens(&self) -> usize {
        self.opens.load(Ordering::SeqCst)
    }
}

impl Source for Counting {
    fn probe(&self, timeout: Duration) -> bool {
        self.inner.probe(timeout)
    }

    fn stat(&self, rel: &Path) -> Result<Option<EntryMeta>> {
        self.inner.stat(rel)
    }

    fn list_dir(&self, rel: &Path) -> Result<Vec<DirEntry>> {
        self.inner.list_dir(rel)
    }

    fn read_range(&self, file: &FileRef, offset: u64, len: u32) -> Result<Vec<u8>> {
        self.reads.lock().expect("reads").push((
            file.rel.to_string_lossy().replace('\\', "/"),
            offset,
            len,
        ));
        self.inner.read_range(file, offset, len)
    }

    fn open(&self, file: &FileRef) -> Result<Box<dyn ReadSeek>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        self.inner.open(file)
    }
}

/// A decoder that records whether it was needed.
struct Recording {
    calls: AtomicUsize,
}

impl Recording {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Decoder for Recording {
    fn supports(&self, kind: MediaKind) -> bool {
        matches!(
            kind,
            MediaKind::Jpeg | MediaKind::Png | MediaKind::Tiff | MediaKind::Webp
        )
    }

    fn decode(&self, source: &mut dyn ReadSeek, max_edge: u32) -> Result<RgbImage> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        decode::ImageDecoder.decode(source, max_edge)
    }
}

struct Harness {
    _temp: tempfile::TempDir,
    library: std::path::PathBuf,
    cache_root: std::path::PathBuf,
}

impl Harness {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp dir");
        let library = temp.path().join("library");
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        copy_tree(&fixtures, &library);
        Self {
            cache_root: temp.path().join("cache"),
            library,
            _temp: temp,
        }
    }

    fn source(&self) -> Counting {
        Counting::new(&self.library)
    }

    fn index(&self) -> Index {
        let mut index = Index::open_in_memory().expect("index");
        match sync(&self.source(), &mut index, &SyncOpts::default()).expect("sync") {
            SyncOutcome::Complete(_) => {}
            SyncOutcome::Offline(reason) => panic!("offline: {reason}"),
        }
        index
    }

    fn cache(&self) -> PreviewCache {
        PreviewCache::new(&self.cache_root)
    }

    fn photo(&self, index: &Index, path: &str) -> Photo {
        index
            .photo_at(path)
            .expect("query")
            .unwrap_or_else(|| panic!("{path} is not indexed"))
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create dir");
    for entry in fs::read_dir(from).expect("read fixtures") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy fixture");
        }
    }
}

#[test]
fn an_embedded_preview_is_used_before_a_full_decode() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let cache = harness.cache();
    let decoder = std::sync::Arc::new(Recording::new());
    let chain = DecoderChain::new(vec![Box::new(RecordingProxy(decoder.clone()))]);

    let with_thumbnail = harness.photo(&index, "jpeg/embedded_thumb.jpg");
    let outcome = cache
        .ensure(&source, &mut index, &with_thumbnail, GRID, &chain, 1)
        .expect("preview");
    assert!(
        matches!(
            outcome,
            PreviewOutcome::Produced {
                source: PreviewOrigin::Embedded,
                ..
            }
        ),
        "a file with a 480x360 thumbnail should not be decoded, got {outcome:?}"
    );
    assert_eq!(
        decoder.calls(),
        0,
        "the full decoder must not be used when the file carries a preview"
    );

    let without = harness.photo(&index, "jpeg/harbor_01.jpg");
    let outcome = cache
        .ensure(&source, &mut index, &without, GRID, &chain, 2)
        .expect("preview");
    assert!(matches!(
        outcome,
        PreviewOutcome::Produced {
            source: PreviewOrigin::Decoded,
            ..
        }
    ));
    assert_eq!(decoder.calls(), 1, "and it is used when there is none");
}

/// Lets a test hold an `Arc` to the recording decoder while the chain owns it.
struct RecordingProxy(std::sync::Arc<Recording>);

impl Decoder for RecordingProxy {
    fn supports(&self, kind: MediaKind) -> bool {
        self.0.supports(kind)
    }

    fn decode(&self, source: &mut dyn ReadSeek, max_edge: u32) -> Result<RgbImage> {
        self.0.decode(source, max_edge)
    }
}

#[test]
fn a_cache_hit_makes_no_reads() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let cache = harness.cache();
    let chain = DecoderChain::standard();
    let photo = harness.photo(&index, "jpeg/harbor_01.jpg");

    let first = cache
        .ensure(&source, &mut index, &photo, GRID, &chain, 1)
        .expect("first");
    assert!(!first.is_hit());

    source.clear();
    let second = cache
        .ensure(&source, &mut index, &photo, GRID, &chain, 2)
        .expect("second");
    assert!(second.is_hit(), "the second call is served from the cache");
    assert_eq!(second.path(), first.path());
    assert_eq!(source.read_count(), 0, "a hit must read nothing");
    assert_eq!(source.opens(), 0);
}

#[test]
fn the_rotated_fixture_comes_out_upright() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let cache = harness.cache();
    let chain = DecoderChain::standard();

    let photo = harness.photo(&index, "jpeg/rotated_iphone.jpg");
    assert_eq!(photo.orientation, 6);
    assert_eq!((photo.width, photo.height), (640, 480), "stored landscape");

    let outcome = cache
        .ensure(&source, &mut index, &photo, WORKING, &chain, 1)
        .expect("preview");
    let preview = image::ImageReader::open(outcome.path())
        .expect("open preview")
        .with_guessed_format()
        .expect("format")
        .decode()
        .expect("decode");
    assert_eq!(
        (preview.width(), preview.height()),
        (480, 640),
        "orientation 6 means the stored frame is turned 90 degrees on display"
    );
}

#[test]
fn raising_a_queued_photo_moves_it_ahead() {
    let mut queue = WarmingQueue::new();
    queue.push(1, GRID, Priority::Warm);
    queue.push(2, GRID, Priority::Warm);
    queue.push(3, GRID, Priority::Warm);
    assert_eq!(queue.len(), 3);

    assert!(queue.reprioritise(3, GRID, Priority::Visible));
    assert_eq!(queue.pop().map(|job| job.photo_id), Some(3));

    // The rest keep their insertion order.
    assert_eq!(queue.pop().map(|job| job.photo_id), Some(1));
    assert_eq!(queue.pop().map(|job| job.photo_id), Some(2));
    assert!(queue.pop().is_none());
}

#[test]
fn queueing_a_pending_preview_twice_only_raises_its_priority() {
    let mut queue = WarmingQueue::new();
    queue.push(7, GRID, Priority::Warm);
    queue.push(7, GRID, Priority::Visible);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.pop().map(|job| job.priority), Some(Priority::Visible));
}

#[test]
fn a_cancelled_photo_is_dropped_from_the_queue() {
    let mut queue = WarmingQueue::new();
    queue.push(1, GRID, Priority::Warm);
    queue.push(1, WORKING, Priority::Warm);
    queue.push(2, GRID, Priority::Warm);
    assert_eq!(queue.cancel(1), 2, "both renditions of photo 1");
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.pop().map(|job| job.photo_id), Some(2));
}

#[test]
fn passing_the_cap_evicts_the_least_recently_used() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let chain = DecoderChain::standard();

    let first = harness.photo(&index, "jpeg/harbor_01.jpg");
    let second = harness.photo(&index, "jpeg/harbor_02.jpg");
    let third = harness.photo(&index, "jpeg/harbor_03.jpg");
    let fourth = harness.photo(&index, "jpeg/harbor_04.jpg");

    // Fill with the default cap, then come back with one that holds two and a half.
    let roomy = harness.cache();
    let one = roomy
        .ensure(&source, &mut index, &first, GRID, &chain, 10)
        .expect("first");
    let two = roomy
        .ensure(&source, &mut index, &second, GRID, &chain, 20)
        .expect("second");
    let three = roomy
        .ensure(&source, &mut index, &third, GRID, &chain, 30)
        .expect("third");
    // A cap that fits two previews comfortably and three not at all.
    let preview_bytes = [&one, &two, &three]
        .iter()
        .map(|outcome| fs::metadata(outcome.path()).expect("stat").len())
        .max()
        .expect("three previews");

    let tight = harness.cache().with_cap(preview_bytes * 5 / 2);
    let four = tight
        .ensure(&source, &mut index, &fourth, GRID, &chain, 40)
        .expect("fourth");

    assert!(!one.path().exists(), "the oldest preview goes first");
    assert!(!two.path().exists(), "then the next oldest");
    assert!(three.path().exists(), "the recently used ones stay");
    assert!(four.path().exists());
    assert!(index.preview_bytes().expect("bytes") <= preview_bytes * 5 / 2);
}

/// The cache evicts, and eviction is the only deletion in the project. A catalog row pointing
/// outside the cache root must lose its row but not its file — the library is never a target.
#[test]
fn eviction_never_deletes_a_file_outside_the_cache() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let chain = DecoderChain::standard();

    let victim = harness.photo(&index, "jpeg/harbor_01.jpg");
    let other = harness.photo(&index, "jpeg/harbor_02.jpg");

    let outside = harness.library.join("precious.txt");
    fs::write(&outside, b"do not delete me").expect("write a file outside the cache");

    // A row claiming a huge preview outside the cache, older than anything else.
    index
        .put_preview(
            victim.id,
            "grid",
            &outside.to_string_lossy(),
            5_000_000,
            "decoded",
            0,
        )
        .expect("a poisoned row");

    let cache = harness.cache().with_cap(20_000);
    cache
        .ensure(&source, &mut index, &other, GRID, &chain, 10)
        .expect("preview");

    assert!(outside.exists(), "a file outside the cache was deleted");
    assert_eq!(
        fs::read(&outside).expect("read"),
        b"do not delete me",
        "and it was not modified"
    );
    assert!(
        index.preview(victim.id, "grid").expect("query").is_none(),
        "the bad row is dropped from the catalog"
    );
}

#[test]
fn the_grid_preview_is_thumbhashed_so_a_grid_can_paint_first() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let cache = harness.cache();
    let chain = DecoderChain::standard();
    let photo = harness.photo(&index, "jpeg/harbor_01.jpg");

    assert!(index.thumbhash(photo.id).expect("query").is_none());
    cache
        .ensure(&source, &mut index, &photo, GRID, &chain, 1)
        .expect("preview");
    let hash = index
        .thumbhash(photo.id)
        .expect("query")
        .expect("a placeholder is stored");
    assert!(
        (20..=60).contains(&hash.len()),
        "a ThumbHash is about 25 bytes, got {}",
        hash.len()
    );
}

#[test]
fn a_preview_is_no_wider_than_the_size_it_was_asked_for() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let cache = harness.cache();
    let chain = DecoderChain::standard();
    let photo = harness.photo(&index, "jpeg/uni_01.jpg");

    for (size, edge) in [(GRID, 320), (WORKING, 1280)] {
        let outcome = cache
            .ensure(&source, &mut index, &photo, size, &chain, 1)
            .expect("preview");
        let preview = image::ImageReader::open(outcome.path())
            .expect("open")
            .with_guessed_format()
            .expect("format")
            .decode()
            .expect("decode");
        assert!(
            preview.width().max(preview.height()) <= edge,
            "{size:?} preview is {}x{}",
            preview.width(),
            preview.height()
        );
    }
}

#[test]
fn a_working_preview_falls_back_to_the_original_when_the_thumbnail_is_too_small() {
    let harness = Harness::new();
    let mut index = harness.index();
    let source = harness.source();
    let cache = harness.cache();
    let chain = DecoderChain::standard();
    let photo = harness.photo(&index, "jpeg/embedded_thumb.jpg");

    // The embedded thumbnail is 480x360: enough for a grid, not for a working preview.
    let grid = cache
        .ensure(&source, &mut index, &photo, GRID, &chain, 1)
        .expect("grid");
    assert!(matches!(
        grid,
        PreviewOutcome::Produced {
            source: PreviewOrigin::Embedded,
            ..
        }
    ));

    let working = cache
        .ensure(&source, &mut index, &photo, WORKING, &chain, 2)
        .expect("working");
    assert!(
        matches!(
            working,
            PreviewOutcome::Produced {
                source: PreviewOrigin::Decoded,
                ..
            }
        ),
        "a 480px thumbnail must not be stretched into a 1280px preview"
    );
}
