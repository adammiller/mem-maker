//! M1 acceptance: the catalog stays in sync without re-reading what has not changed.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use picker_core::source::{DirEntry, EntryMeta, FileRef, ReadSeek};
use picker_core::{Index, LocalFs, MediaKind, Source, SyncOpts, SyncOutcome, TimeSource, sync};

const HEAD: u64 = 64 * 1024;
const TAIL: u64 = 64 * 1024;

/// A source that counts what a sync actually asks for.
struct Counting {
    inner: LocalFs,
    reads: Mutex<Vec<Read>>,
    in_flight: AtomicUsize,
    peak: AtomicUsize,
    opens: AtomicUsize,
    latency: Duration,
}

#[derive(Debug, Clone)]
struct Read {
    rel: String,
    offset: u64,
    len: u32,
}

impl Counting {
    fn new(root: &Path) -> Self {
        Self::with_latency(root, Duration::ZERO)
    }

    fn with_latency(root: &Path, latency: Duration) -> Self {
        Self {
            inner: LocalFs::new(root),
            reads: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            opens: AtomicUsize::new(0),
            latency,
        }
    }

    fn reads(&self) -> Vec<Read> {
        self.reads.lock().expect("reads").clone()
    }

    fn clear(&self) {
        self.reads.lock().expect("reads").clear();
        self.peak.store(0, Ordering::SeqCst);
    }

    fn peak_in_flight(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn opens(&self) -> usize {
        self.opens.load(Ordering::SeqCst)
    }
}

impl Source for Counting {
    fn probe(&self, timeout: Duration) -> bool {
        self.inner.probe(timeout)
    }

    fn stat(&self, rel: &Path) -> anyhow::Result<Option<EntryMeta>> {
        self.inner.stat(rel)
    }

    fn list_dir(&self, rel: &Path) -> anyhow::Result<Vec<DirEntry>> {
        self.inner.list_dir(rel)
    }

    fn read_range(&self, file: &FileRef, offset: u64, len: u32) -> anyhow::Result<Vec<u8>> {
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        if !self.latency.is_zero() {
            std::thread::sleep(self.latency);
        }
        self.reads.lock().expect("reads").push(Read {
            rel: file.rel.to_string_lossy().replace('\\', "/"),
            offset,
            len,
        });
        let outcome = self.inner.read_range(file, offset, len);
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        outcome
    }

    fn open(&self, file: &FileRef) -> anyhow::Result<Box<dyn ReadSeek>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        self.inner.open(file)
    }
}

/// A private copy of the fixture tree, so a test can rename and delete freely.
fn library() -> tempfile::TempDir {
    let temp = tempfile::tempdir().expect("temp dir");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    copy_tree(&fixtures, temp.path());
    temp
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

fn sizes(root: &Path) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    fn walk(root: &Path, base: &Path, map: &mut HashMap<String, u64>) {
        for entry in fs::read_dir(base).expect("read") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, map);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("relative")
                    .to_string_lossy()
                    .replace('\\', "/");
                map.insert(rel, entry.metadata().expect("meta").len());
            }
        }
    }
    walk(root, root, &mut map);
    map
}

fn complete(outcome: SyncOutcome) -> picker_core::SyncStats {
    match outcome {
        SyncOutcome::Complete(stats) => stats,
        SyncOutcome::Offline(reason) => panic!("expected a complete sync, got offline: {reason}"),
    }
}

#[test]
fn a_first_sync_reads_only_the_head_and_tail_of_each_file() {
    let library = library();
    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");

    let stats = complete(sync(&source, &mut index, &SyncOpts::default()).expect("sync"));
    assert!(
        stats.added > 30,
        "expected most fixtures indexed, got {}",
        stats.added
    );

    let sizes = sizes(library.path());
    for read in source.reads() {
        let size = sizes
            .get(&read.rel)
            .copied()
            .unwrap_or_else(|| panic!("{} was read but is not a file", read.rel));
        let start = read.offset;
        let end = (start + u64::from(read.len)).min(size);
        let in_head = end <= HEAD;
        let in_tail = start + u64::from(read.len) >= size.saturating_sub(TAIL)
            && start >= size.saturating_sub(TAIL);
        assert!(
            in_head || in_tail,
            "{} read {start}..{end} of {size}, which is the middle of the file",
            read.rel
        );
        assert!(
            !(start == 0 && end >= size && size > HEAD + TAIL),
            "{} was read in full",
            read.rel
        );
    }
    assert_eq!(
        source.opens(),
        0,
        "a sync must not open whole files unless two fingerprints collide"
    );
}

#[test]
fn a_second_sync_of_an_unchanged_tree_opens_no_files() {
    let library = library();
    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");

    let first = complete(sync(&source, &mut index, &SyncOpts::default()).expect("first sync"));
    assert!(first.added > 30);

    source.clear();
    let second = complete(sync(&source, &mut index, &SyncOpts::default()).expect("second sync"));

    assert_eq!(second.added, 0, "nothing new");
    assert_eq!(second.changed, 0, "nothing changed");
    assert_eq!(
        second.unchanged + second.presumed_unchanged,
        first.added,
        "every photo is accounted for, either re-checked or in an unchanged folder"
    );
    assert!(
        source.reads().is_empty(),
        "an unchanged tree must cost no reads, but {:?} were issued",
        source.reads()
    );
    assert_eq!(source.opens(), 0);
}

#[test]
fn a_renamed_file_keeps_its_row() {
    let library = library();
    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");
    complete(sync(&source, &mut index, &SyncOpts::default()).expect("first sync"));

    let before = index
        .photo_at("jpeg/harbor_01.jpg")
        .expect("query")
        .expect("the fixture is indexed");

    fs::rename(
        library.path().join("jpeg/harbor_01.jpg"),
        library.path().join("jpeg/harbor_renamed.jpg"),
    )
    .expect("rename");

    let stats = complete(sync(&source, &mut index, &SyncOpts::default()).expect("second sync"));
    assert_eq!(
        stats.moved, 1,
        "a rename is a move, not a delete plus an add"
    );
    assert_eq!(stats.added, 0);
    assert_eq!(stats.missing, 0);

    assert!(
        index
            .photo_at("jpeg/harbor_01.jpg")
            .expect("query")
            .is_none()
    );
    let after = index
        .photo_at("jpeg/harbor_renamed.jpg")
        .expect("query")
        .expect("the renamed file is indexed");
    assert_eq!(after.id, before.id, "the row id survives the rename");
    assert_eq!(after.captured_at_utc, before.captured_at_utc);
    assert_eq!(after.fingerprint, before.fingerprint);
}

#[test]
fn a_deleted_file_is_marked_missing_and_kept() {
    let library = library();
    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");
    complete(sync(&source, &mut index, &SyncOpts::default()).expect("first sync"));

    let before = index
        .photo_at("jpeg/harbor_02.jpg")
        .expect("query")
        .expect("indexed");

    fs::remove_file(library.path().join("jpeg/harbor_02.jpg")).expect("delete");
    let stats = complete(sync(&source, &mut index, &SyncOpts::default()).expect("second sync"));

    assert_eq!(stats.missing, 1);
    let after = index
        .photo_at("jpeg/harbor_02.jpg")
        .expect("query")
        .expect("the row is kept, not removed");
    assert_eq!(after.id, before.id);
    assert!(after.missing_since.is_some(), "and it is flagged");
}

#[test]
fn videos_are_skipped_and_screenshots_are_classified() {
    let library = library();
    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");
    complete(sync(&source, &mut index, &SyncOpts::default()).expect("sync"));

    assert!(
        index.photo_at("mov/IMG_0002.MOV").expect("query").is_none(),
        "the movie half of a Live Photo must not be indexed"
    );
    assert!(
        index
            .photo_at("heic/IMG_0002.HEIC")
            .expect("query")
            .is_some(),
        "the still half is an ordinary photo"
    );

    let confirmed = index
        .photo_at("png/Screenshot_2026-06-01_10.20.30.png")
        .expect("query")
        .expect("indexed");
    assert_eq!(confirmed.kind, MediaKind::Png);
    assert!(confirmed.is_screenshot);
    assert_eq!((confirmed.width, confirmed.height), (1179, 2556));

    let suspect = index
        .photo_at("png/2026-06-02_190500_received.png")
        .expect("query")
        .expect("a PNG with no camera is flagged, not dropped");
    assert!(suspect.screenshot_suspect);
    assert!(!suspect.is_screenshot);
}

#[test]
fn metadata_reads_run_in_parallel() {
    let library = library();
    let source = Counting::with_latency(library.path(), Duration::from_millis(10));
    let mut index = Index::open_in_memory().expect("index");

    let options = SyncOpts {
        workers: 16,
        ..SyncOpts::default()
    };
    let started = std::time::Instant::now();
    complete(sync(&source, &mut index, &options).expect("sync"));

    assert!(
        source.peak_in_flight() >= 8,
        "expected at least 8 concurrent reads with 16 workers, saw {}",
        source.peak_in_flight()
    );
    // A serial run would need at least 40 files x 2 reads x 10 ms = 800 ms.
    assert!(
        started.elapsed() < Duration::from_millis(800),
        "the sync serialised: {:?}",
        started.elapsed()
    );
}

#[test]
fn times_match_the_recorded_ground_truth() {
    let library = library();
    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");
    complete(sync(&source, &mut index, &SyncOpts::default()).expect("sync"));

    let expected: serde_json::Value = serde_json::from_slice(
        &fs::read(library.path().join("expected.json")).expect("expected.json"),
    )
    .expect("expected.json parses");
    let images = expected["images"].as_array().expect("images");

    for image in images {
        let file = image["file"].as_str().expect("file");
        if image["kind"].as_str() == Some("mov") {
            continue;
        }
        let row = index
            .photo_at(file)
            .expect("query")
            .unwrap_or_else(|| panic!("{file} is not in the index"));

        let expected_source = image["time_source"].as_str().expect("time_source");
        assert_eq!(row.time_source.as_str(), expected_source, "{file}");

        if let Some(local) = image["captured_at"].as_str() {
            // The catalog keeps the wall clock and the offset as separate facts, so compare the
            // clock and leave the offset to its own assertion.
            assert_eq!(
                row.captured_local.as_deref(),
                Some(&local[..local.len().min(19)]),
                "{file}: the wall clock"
            );
        }
        if let Some(utc) = image["captured_at_utc"].as_str() {
            let actual = row
                .captured_at_utc
                .unwrap_or_else(|| panic!("{file} has no UTC instant"))
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string();
            assert_eq!(actual, utc, "{file}: the instant");
        }
        if expected_source == "mtime" {
            assert!(
                row.captured_at_utc.is_some(),
                "{file}: a modification time is still an instant"
            );
        }
        assert_eq!(
            image["utc_offset_min"].as_i64().map(|value| value as i16),
            row.utc_offset_min,
            "{file}: the offset"
        );
    }
}

#[test]
fn an_unreachable_library_reports_offline_instead_of_failing() {
    let mut index = Index::open_in_memory().expect("index");
    let source = LocalFs::new("/nonexistent/library/for/tests");
    let options = SyncOpts {
        probe_timeout: Duration::from_millis(200),
        ..SyncOpts::default()
    };

    match sync(&source, &mut index, &options).expect("sync does not error") {
        SyncOutcome::Offline(_) => {}
        SyncOutcome::Complete(stats) => panic!("expected offline, got a sync of {stats:?}"),
    }
    assert_eq!(index.stats().expect("stats").photos, 0);
}

#[test]
fn excluded_paths_are_left_alone() {
    let library = library();
    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");

    let options = SyncOpts {
        exclude: vec!["jpeg".to_string()],
        ..SyncOpts::default()
    };
    complete(sync(&source, &mut index, &options).expect("sync"));

    assert!(
        index
            .photo_at("jpeg/harbor_01.jpg")
            .expect("query")
            .is_none(),
        "an excluded folder must not be indexed"
    );
    assert!(
        index
            .photo_at("png/Screenshot_2026-06-01_10.20.30.png")
            .expect("query")
            .is_some(),
        "everything outside the exclusion is still indexed"
    );
}

#[test]
fn a_photo_with_no_time_at_all_falls_back_to_its_modification_time() {
    let library = library();
    let untimed = library.path().join("jpeg/no_date_no_exif.jpg");
    let stamp = std::time::UNIX_EPOCH + Duration::from_secs(1_780_000_000);
    fs::File::options()
        .write(true)
        .open(&untimed)
        .expect("open for a timestamp")
        .set_times(std::fs::FileTimes::new().set_modified(stamp))
        .expect("set mtime");

    let source = Counting::new(library.path());
    let mut index = Index::open_in_memory().expect("index");
    complete(sync(&source, &mut index, &SyncOpts::default()).expect("sync"));

    let row = index
        .photo_at("jpeg/no_date_no_exif.jpg")
        .expect("query")
        .expect("indexed");
    assert_eq!(row.time_source, TimeSource::Mtime);
    assert_eq!(
        row.captured_at_utc.expect("an instant").timestamp(),
        1_780_000_000
    );
    assert_eq!(row.utc_offset_min, None);
}

#[test]
fn the_catalog_reports_its_schema_version() {
    let index = Index::open_in_memory().expect("index");
    assert_eq!(index.version().expect("version"), 1);
    assert_eq!(
        index.version().expect("version"),
        i64::from(picker_core::SCHEMA_VERSION)
    );
}
