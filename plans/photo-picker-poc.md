# Photo picker proof of concept: Rust hand-off plan

Drafted Dec 21, 2026 by @Adam. Revised in this repo on 2026-12-21 after review; the decision log is
in section 11.

This plan is for coding agents. Each milestone below is sized as one pull request with its own
acceptance tests. Build milestones in numeric order, keep the core library free of UI code, and stop
at any step marked as needing Adam's decision.

## 1. Goal and success metric

**Goal.** Given a set of parameters (a date range first; later possibly a location or a person), turn
a year of family photos on Adam's Synology NAS (DS220+) into an HTML contact sheet of picks, stacks
(near-duplicates collapsed) and rejects, each with a one-line reason, that Adam can judge in one
sitting.

**Answer key.** Adam makes a yearly photo book with Artifact Uprising from photos on his Synology
NAS. For 2026 he culled several thousand photos in Synology down to 336 selects in a Synology Photos
album, and about 20 of those were cut while he built the final book. Those 2026 selects are the
ground truth.

**Success metric.** Run the picker on all of 2026 and compare its picks with the answer key in two
tiers: book photos (about 316 that made the final book) and cut selects (about 20 that were chosen,
then dropped). Every other 2026 photo counts as not chosen. Some of those are good photos Adam simply
skipped, so the precision figure below is a floor, not an exact number.

- **Stack recall on book photos (headline):** share of book photos whose stack contains a pick. A
  pick of a near-identical frame counts, because Adam would accept it.
- **Strict recall:** share of book photos that were picked exactly.
- **Stack recall at a review budget:** the picker ranks every stack winner, so report recall when
  Adam reviews the top N stacks. Because the tuning and scoring halves of the year are different
  sizes (section below), N is expressed as a multiple of the number of book photos in the half being
  scored: **1×, 1.6× and 3×**. A full-year run also reports the absolute numbers — about 336, 500 and
  1,000 — but only once the prompt and thresholds are frozen, so the headline figure and the tuning
  curve are never compared across different denominators.
- **Precision floor at a rank budget:** share of the top-N picks (same N as above) that are selects
  of either tier. It is budget-relative because the number of event-highlight picks the model returns
  is its own choice, so an unbudgeted precision number isn't stable. Also report the raw pick count
  next to it.
- **Cut selects:** where the picker ranks the about 20 cut selects against the book photos. Ranking
  them lower is a sign it judges the way Adam does, and it leads toward the later step of trimming
  selects down to a book.
- **Loss by stage:** for each missed book photo, which stage dropped it — missing from the index,
  classified as a screenshot, quality reject (and whether its whole stack was rejected), lost inside
  a stack, or not chosen by the model. This tells the next PR what to fix.

**First bar (Adam to confirm):** stack recall of 70% or more on book photos within the top 3× budget,
about three times the selects and a fraction of the several thousand photos Adam culled by hand. M1
reports the year's exact photo count, and the budget can shrink once that's known.

**Tuning and testing stay apart.** Thresholds and prompts are tuned on the odd months of 2026
(January, March, May, July, September, November) and scored on the even months, which stay untouched
until the final score. Alternating months gives each half one of the year's big trips (July for
tuning, April for testing) and a share of the holidays and birthdays spread through the year. Any
album Adam makes for another year later becomes a second test set.

**Out of scope for the proof of concept:** layout, ordering pages, captions, uploading to Artifact
Uprising, face recognition of its own (Synology Photos already groups people), filtering by person or
by location (GPS is captured and used only for event splitting), video.

## 2. Architecture

A Cargo workspace with a Rust core library, a CLI first, and a Mac app later. The workspace root is
this repo:

```
mem-maker/
  crates/
    picker-core/     # pure logic: catalog, bucketing, scoring, stacking, eval, report model
    picker-decode/   # Decoder trait + backends (image crate, HEIC, RAW preview)
    picker-vision/   # Picker trait + AI Gateway, local VLM, heuristic and mock pickers
    picker-synology/ # optional read-only client for the unofficial SYNO.Foto API
    picker-report/   # HTML contact sheet rendering
    picker-cli/      # `picker` binary (clap)
    picker-mac/      # later: Rune app over picker-core (spike first)
  xtask/             # fixture generation, golden updates
  fixtures/          # small generated images + expected outputs
  plans/             # this document
```

**Where it runs.** On Adam's Mac, which reaches the NAS over wifi with the photo share mounted in
Finder (for example `/Volumes/photo`). The Mac keeps a local index and a preview cache, both built
once and then kept in sync, so the CLI and later the app work from the Mac's own disk and touch the
NAS only for changes. Docker on the NAS is possible later, but the DS220+ has a low-power CPU and
little memory, so the Mac does the heavy work.

**Pipeline**, each stage a pure function over the catalog so it can be tested and re-run alone:

1. **Index:** list the library and read each new or changed file's EXIF once, into the local index
   (below).
2. **Preview:** fill the preview cache for the date range, fastest source first (below).
3. **Bucket:** group by time gaps into bursts and events.
4. **Stack:** compute a 64-bit perceptual hash for every photo in range — including frames that
   quality weeding will later reject — and union-find near-duplicates into stacks within an event.
5. **Weed:** score sharpness and exposure on the working preview and judge each photo relative to
   its stack. Reject a stack only when every member fails; report photo-level reasons.
6. **Pick:** a vision model chooses the best frame of each multi-photo stack, then ranks highlights
   per event.
7. **Report:** write the contact sheet.
8. **Eval:** compare picks with the 2026 answer key and report the metrics above.

Stacking comes before weeding on purpose. A soft frame must not leave the run before its sharper
near-duplicate is known: hashing is robust to blur, so every frame can be hashed cheaply, and the
reject reason then reads "all 3 frames of this stack are soft" instead of an unattributable
photo-level drop. It also makes the loss-by-stage table answer the question it exists to answer.

Every stage after Index reads only the local index and preview cache, never the NAS, so stages are
quick to re-run and testable without a network. Each stage stores its results in the same index, so
runs are resumable.

### Local index and sync

Photo metadata is read once into a SQLite index on the Mac, and every later run reads the index, not
the files. Re-reading EXIF on each run would be slow over wifi, because every file open costs a
network round trip.

- **Where it lives:** `~/Library/Application Support/PhotoPicker/<library>/index.sqlite`, created on
  first launch and shared by the CLI and the app through `picker-core`. It isn't shipped prebuilt,
  since it describes Adam's own library. The schema is versioned with migrations, so an app update
  never forces a rebuild.
- **First build:** reads only the head of each file, where EXIF usually lives (usually the first
  64 KB; the reader seeks further when a HEIC file stores it later), plus the tail for the
  fingerprint — never the middle and never the whole file. 16 reads in flight hide wifi latency.
  Rough estimate: a few minutes for a year of about 15,000 photos. M1 measures it.
- **Faster first build:** Synology Photos has already indexed every photo (capture time, size,
  place, people), and its item list returns hundreds of photos per request, so a year can load in
  seconds. Because that API is unofficial, it only speeds things up; the file-based path stays the
  source of truth and the fallback.
- **Staying in sync:** a sync lists folders and compares each file's size and modified time with the
  index, and reads only new or changed files. Folders whose own modified time hasn't changed are
  skipped, with a full check weekly or on demand, since editing a file in place doesn't change its
  folder's time. Sync runs at app launch, before each run, and from a button. macOS file-change
  notifications aren't reliable on network shares, so the plan doesn't depend on them.
- **Reachability first.** An SMB mount that has gone away hangs rather than erroring, so sync starts
  with a cheap probe of the root (short timeout) and treats a failed probe as offline mode rather
  than a hung run. Every NAS call carries a timeout and a bounded retry.
- **Identity without reading whole files:** a quick fingerprint (size plus a hash of the first and
  last 64 KB) identifies each photo, so a moved or renamed file keeps its scores and picks. A
  full-file hash is computed only when two fingerprints match.
- **Deletions:** a file that disappears is marked missing rather than removed, so its history
  survives a reorganization on the NAS.
- **Offline:** with the NAS out of reach, the app still opens, browses and reviews from the index and
  cache. Only new photos wait.
- **Excluded paths:** the config takes a list of paths to skip, and the answer-key folders (section
  8) are always in it. Otherwise Adam's downloaded selects would be indexed as new 2026 photos and
  count against precision.

### Fast photos over wifi

Photos appear quickly because the app never waits for an original. It shows small previews already
on the Mac and fetches larger ones in the background.

| Layer | Size | Where it lives | Used for |
| --- | --- | --- | --- |
| Placeholder | about 25 bytes (ThumbHash) | the photo's index row | a blurred colour block drawn instantly while the thumbnail loads |
| Grid thumbnail | about 320 px, 20 to 40 KB | Mac cache | contact sheet and scrolling grids |
| Working preview | about 1,280 px, a few hundred KB | Mac cache | scoring, the model's images, full-screen review |
| Original | full size | NAS only | zooming to 100%, and later the print step |

ThumbHash needs decoded RGBA, so placeholders are written during the preview pass in M2, not during
the header-only index build in M1.

- **Fill order, fastest first:** (1) already in the Mac cache; (2) Synology Photos' own server-made
  thumbnails (sizes `sm`, `m` and `xl`, already generated, fetched over HTTP with no decoding on the
  Mac); (3) a preview embedded in the file (JPEG EXIF thumbnails, HEIC thumbnail images, the large
  JPEG inside RAW files), read without decoding the full image; (4) a full decode of the original, as
  a last resort.
- **Background warming:** when Adam picks a date range, a queue fetches grid thumbnails for the whole
  range first, then working previews. Rows on screen jump the queue and rows scrolled past are
  dropped. About 12 to 16 requests at once keeps a wifi link busy.
- **Cache size:** a year's grid thumbnails take a few hundred MB and its working previews a few GB,
  so a year fits on the Mac. Past a set cap (20 GB by default), the least recently used previews are
  evicted first.
- **First-time speed,** rough estimate to be measured in M2 and M3: on typical home wifi, a year's
  grid thumbnails from Synology should take a minute or two and its working previews several
  minutes. After that, opening the year is instant.
- **Spike:** Synology also keeps its thumbnails on disk in hidden `@eaDir` folders. If those are
  visible over the SMB share, the cache can copy them straight from the share without the API. M3
  checks this.

## 3. Crates

Checked on Dec 20 to 21, 2026. Agents should confirm current versions when they add each one.

| Need | Crate | Notes |
| --- | --- | --- |
| EXIF and capture time | `nom-exif` (3.8.0) | Pure Rust, MIT. Reads JPEG, HEIC/HEIF, AVIF, PNG, WebP, TIFF, CR3, RAF and MOV/MP4. NEF, ARW and DNG aren't listed, so fall back to `kamadak-exif` (TIFF-based RAW) for those. |
| Decode JPEG/PNG/WebP | `image` (0.25) | The baseline. `image_hasher` depends on 0.25, so stay on it. Pin the exact version and record it in the fixture manifest (M0). |
| Decode HEIC on macOS | Apple ImageIO through `objc2` bindings | No install needed, handles every iPhone variant. macOS only, behind a feature. |
| Decode HEIC elsewhere | `libheif-rs` | Needs the system libheif 1.16 or newer (Homebrew on a Mac, apt in Docker). Optional feature. |
| Decode HEIC, pure Rust | `heic` (imazen) | Not recommended: AGPL or paid license, which matters if this becomes a product, and its README notes much of the code is AI-written and not fully reviewed. |
| RAW | `rawler` (0.7.x, LGPL-2.1, from dnglab) | Gives raw sensor data, not an RGB image. RAW files are rare in this library, so the proof of concept reads only the JPEG preview embedded in them; full RAW decoding is out of scope. |
| Perceptual hash | `image_hasher` (3.x; 3.1.1 released Feb 2026) | pHash (DCT), dHash, aHash and blockhash. Use dHash or pHash at 64 bits. |
| Sharpness, exposure | `imageproc` (0.27) | Laplacian filter for variance-of-Laplacian sharpness; histograms for clipping. |
| Parallelism | `rayon` | Thumbnailing and scoring per photo. |
| Catalog | `rusqlite` (bundled SQLite) | One file per library. |
| Content hash | `blake3` | Photo identity survives renames and moves. |
| CLI, config | `clap`, `serde`, `toml`, `serde_json` | Parameters in a `picker.toml` plus flags. |
| Time | `chrono` (or `jiff`) | Capture times carry a local offset; store UTC plus offset. |
| HTTP to Synology | `reqwest` (rustls) | Read-only calls; record fixtures for tests. |
| Vision model API | `reqwest` + `serde`, against Vercel AI Gateway | The gateway speaks the OpenAI Chat Completions format at `https://ai-gateway.vercel.sh/v1`, with images as base64 data URLs and JSON-schema structured output. A few hand-written request and response types are enough; no SDK needed. Swapping models is a config change. |
| Local vision model | the same `reqwest` client, pointed at a local OpenAI-compatible server | Ollama, LM Studio and `mlx_lm.server` all expose `/v1/chat/completions`, so the local picker reuses the gateway's types and changes only the base URL. No extra Rust dependency, no model code in the build. |
| HTML | `askama` or `maud` | Compile-time templates; the report is static files plus thumbnails. |
| SMB | none needed | The Finder mount is enough. Pure-Rust clients exist (`smb` 0.12, `smb2` 0.20) if a later version must run without a mount. |
| Tests | `insta` (snapshots), `proptest`, `wiremock` | Snapshots for report HTML and JSON output. |
| Placeholder previews | `thumbhash` (0.1) | A tiny blurred stand-in for each photo, stored in its index row, so a grid paints instantly before thumbnails arrive. |

### What Rune is

Rune (github.com/anomalyco/rune, MIT, by Anomaly) is a native Rust UI framework with its own GPU
renderer, text engine and layout system (Taffy for flexbox layout, Parley for text, a Metal backend
on macOS by default, wgpu otherwise). It targets macOS, Windows, Linux and the web, and uses
CoreText and VoiceOver on the Mac. Views are plain functions that take state and return an element
tree (`row()`, `col()`, `el()`, `text()`), with handlers such as `on_press` that change state.

It fits a Mac app in principle, with caveats agents must plan around:

- It is pre-release. The README says to pin a git revision on its dev branch, and the workspace root
  needs a `[patch.crates-io]` block for several of its dependencies (winit, wgpu-hal, naga, parley
  and accesskit crates) at that same revision.
- That patch block is workspace-wide, so it would apply the pinned revisions to every crate. If it
  upsets `picker-core`'s build, move `picker-mac` into its own nested workspace rather than letting
  the spike dictate the core's dependencies.
- It doesn't take pull requests, only issues, so a missing feature can't be fixed upstream by Adam's
  agents.
- Large image grids aren't documented. It can draw RGBA images, but nothing says how it handles
  thousands of thumbnails or scrolling virtualization, which a contact sheet needs.
- Headless mode is a real plus for agents: every Rune app can run headless, render to PNG, dump its
  element tree and take scripted input, so an agent can test the UI without a screen.

Adam has heard good things about Rune, including teams moving Electron apps to it, and prefers it if
it holds up, while staying open to a better choice. So the plan keeps Rune out of the critical path:
the CLI and HTML report prove the idea, and a time-boxed spike (M10) decides whether Rune can carry
the review screen. Fallbacks if it can't: Iced, egui or Slint in Rust, or a SwiftUI shell calling
`picker-core` through UniFFI.

## 4. Data model

Stored in SQLite; every table also exports to JSON for tests and the report.

```rust
struct Photo {
    id: i64,                      // stable index row id
    fingerprint: [u8; 16],        // blake3 of size + first and last 64 KB
    full_hash: Option<[u8; 32]>,  // only when two fingerprints match
    path: PathBuf,                // relative to library root
    size: u64, mtime: i64,
    synology_id: Option<u64>,     // item id in Synology Photos, when matched
    kind: MediaKind,              // Jpeg, Heic, Raw(fmt), Png, Other
    captured_at_utc: Option<DateTime<Utc>>,
    utc_offset_min: Option<i16>,
    time_source: TimeSource,      // ExifOriginal, ExifCreate, Synology, Filename, Mtime
    width: u32, height: u32, orientation: u8,
    camera: Option<String>, lens: Option<String>,
    gps: Option<(f64, f64)>,
    screenshot_suspect: bool,     // PNG + no camera + screen-like size; flagged, not dropped
    is_screenshot: bool,          // confirmed; excluded from picks, still visible in the loss table
    thumbhash: Option<Vec<u8>>,   // placeholder drawn before any thumbnail loads
    indexed_at: i64,
    missing_since: Option<i64>,   // set when the file disappears; row kept
}

struct Folder { path: PathBuf, mtime: i64, last_full_check: i64 }

struct Preview {
    photo_id: i64, size: PreviewSize,   // Grid, Working
    path: PathBuf, bytes: u32,
    source: PreviewSource,              // Synology, Embedded, Decoded
    last_used: i64,                     // for least-recently-used eviction
}

struct Burst { id: u32, event_id: u32, photo_ids: Vec<i64> }
struct Event { id: u32, start: DateTime<Utc>, end: DateTime<Utc>, burst_ids: Vec<u32> }

struct Quality {
    photo_id: i64, stack_id: u32,       // scoring is relative to the stack, not the burst
    sharpness: f32, sharpness_rel: f32, // absolute, and relative to its stack median
    clip_dark: f32, clip_bright: f32, mean_luma: f32,
    verdict: Verdict,                   // Keep, Reject
    reasons: Vec<String>,               // "blurry (12% of stack median)"
}

struct Stack {
    id: u32, event_id: u32,
    members: Vec<i64>, hashes: Vec<u64>,
    verdict: Verdict,                   // Reject only when every member fails
    reason: Option<String>,             // "all 3 frames are soft", when a whole stack goes
    rank: Option<u32>,                  // filled by the pick stage
}

struct Pick {
    stack_id: u32, photo_id: i64,
    level: PickLevel,                   // BestOfStack, EventHighlight
    source: PickSource,                 // Gateway{model, prompt_version}, Local{model}, Heuristic, Manual
    score: f32, rank: u32,              // rank across the run, for recall at a review budget
    reason: String,
}

struct Run {
    id: u32, params: RunParams, started_at: DateTime<Utc>,
    tokens_in: u64, tokens_out: u64, est_cost_usd: f64,
}

struct TruthItem {
    label: String,
    tier: TruthTier,                    // Book, CutSelect
    matched: Option<i64>,
    match_method: MatchMethod,          // Path, FilenameAndTime, Fingerprint, PerceptualHash
}
```

**Capture-time fallback order:** EXIF `DateTimeOriginal` with `OffsetTimeOriginal`, then
`CreateDate`, then a date in the filename, then file mtime. Anything not from EXIF is flagged in the
report, because a wrong time breaks bucketing.

## 5. Module interfaces

Agents may refine signatures, but keep the seams: each stage is swappable and testable without the
NAS or the network. Note that `stack` now sees every photo in the event and `weed` consumes stacks.

```rust
// picker-core
pub trait Source {                       // LocalFs (mounted share) now
    fn list_dir(&self, dir: &Path) -> Result<Vec<DirEntry>>;              // name, size, mtime; no file reads
    fn read_range(&self, f: &FileRef, offset: u64, len: u32) -> Result<Vec<u8>>; // headers, fingerprints
    fn open(&self, f: &FileRef) -> Result<Box<dyn ReadSeek>>;             // whole file, last resort
}
pub fn sync(src: &dyn Source, idx: &mut Index, opts: &SyncOpts) -> Result<SyncStats>; // new, changed, moved, missing
pub fn bucket(photos: &[Photo], cfg: &BucketCfg) -> (Vec<Event>, Vec<Burst>);
pub fn stack(event: &Event, members: &[i64], hashes: &HashMap<i64, u64>, cfg: &StackCfg) -> Vec<Stack>;
pub fn score(preview: &GrayImage, cfg: &QualityCfg) -> QualityRaw;
pub fn weed(stacks: &[Stack], raw: &HashMap<i64, QualityRaw>, cfg: &QualityCfg)
    -> (Vec<Stack>, Vec<Quality>);        // stack verdicts, plus per-photo detail
pub fn evaluate(idx: &Index, truth: &[TruthItem], split: &EvalSplit) -> EvalReport;

// picker-decode
pub trait PreviewSource: Send + Sync {   // Synology thumbnails (M3), embedded preview, full decode
    fn try_get(&self, p: &Photo, size: PreviewSize) -> Result<Option<Vec<u8>>>; // JPEG bytes, or None to fall through
}
pub trait Decoder: Send + Sync {         // used by the full-decode source
    fn supports(&self, kind: MediaKind) -> bool;
    fn decode(&self, src: &mut dyn ReadSeek, max_edge: u32, orientation: u8) -> Result<RgbImage>;
}
pub struct PreviewCache { /* content-addressed files, LRU cap, warming queue */ }
impl PreviewCache {
    pub fn get(&self, p: &Photo, size: PreviewSize) -> Option<PathBuf>;      // never blocks on the network
    pub fn warm(&self, photos: &[Photo], size: PreviewSize, prio: Priority); // background, cancellable
}

// picker-vision
#[async_trait]
pub trait Picker {
    async fn best_of_stack(&self, s: &StackInput) -> Result<StackDecision>;      // index + per-frame reason
    async fn event_highlights(&self, e: &EventInput) -> Result<HighlightDecision>; // ranked, book-worthy winners
}
// impls: GatewayPicker (Vercel AI Gateway), LocalPicker (local OpenAI-compatible server),
//        HeuristicPicker (sharpest, best-exposed frame; no network), MockPicker

// picker-report
pub fn render(idx: &Index, run: RunId, out_dir: &Path) -> Result<PathBuf>; // index.html
```

**CLI shape:**

```console
picker index sync     --root /Volumes/photo [--synology <nas address>]
picker index status
picker previews warm  --from 2026-01-01 --to 2026-12-31
picker analyze        --from 2026-01-01 --to 2026-12-31   # bucket + stack + weed
picker pick           --picker gateway --dry-run         # estimated tokens and cost, sends nothing
picker pick           --picker local --dry-run           # no egress at all
picker pick           --picker gateway --max-stacks 50
picker report         --open
picker eval           --selects ./selects-2026/ --book ./book-2026/ --tune-months 1,3,5,7,9,11
picker eval           ... --final                         # scores the held-out months
picker run            --from ... --to ...                 # all of the above
```

## 6. Inputs only Adam can supply

These block real (not fixture-backed) verification. The PRs that use them can merge against recorded
fixtures, but nothing is proven until these land. They are listed here so they don't surface as
surprises mid-milestone.

| Input | Needed by | Notes |
| --- | --- | --- |
| The photo share mounted, plus a small read-only NAS account | M1 (timing), M3 | Credentials go in the Keychain or an environment variable. |
| Recorded Synology API responses | M3 | Recording needs a live NAS and a logged-in session; ship a one-off `xtask record-synology` that Adam runs, then commit the fixtures. |
| Gateway key with a spend limit set in Vercel | M7 (real runs) | `AI_GATEWAY_API_KEY` or the Keychain. |
| One tiny real HEIC and one iPhone-rotated JPEG | M0 | Committed to `fixtures/`, freely licensed or Adam's own. |
| The 336-select folder and the ~316 book folder | M9 | Both read-only; also added to the sync exclusion list. |
| Confirmation of the 70% bar | M9 | Section 1. |

## 7. Milestones (one agent PR each)

Milestones are numbered in build order. Every PR runs `cargo fmt --check`,
`cargo clippy -D warnings` and `cargo test` in CI. CI runs on macOS (needed for the ImageIO backend)
and on Linux (default features only). No test may need the NAS, the network or an API key.

### M0. Workspace and fixtures

Create the workspace at the repo root, CI, and an `xtask gen-fixtures` that builds about 40 small
synthetic images with known properties: sharp and blurred versions of the same scene, under- and
over-exposed frames, near-duplicates (small crops, recompression, slight shifts), unrelated scenes,
and EXIF capture times across two days and two time zones (write EXIF with `exiftool` in CI or a Rust
EXIF writer). Include one tiny real HEIC and one iPhone-style rotated JPEG from Adam or a freely
licensed source.

Fixtures are committed, not regenerated on the fly, and `fixtures/manifest.json` records the exact
`image`/`image_hasher` versions and a checksum per file. Snapshot tests and hash thresholds depend on
encoder output, so a dependency bump that changes bytes should fail loudly rather than quietly churn
every golden.

**Accept:** fixtures regenerate deterministically on the pinned versions; `fixtures/expected.json`
lists each image's true group, quality and time; a checksum mismatch is a test failure.

### M1. Local index and sync

`Source` for the mounted share; SQLite index with versioned migrations; head-and-tail EXIF reads with
`nom-exif` and the capture-time fallback order; fingerprints instead of full-file hashes; 16 reads in
flight; reachability probe and per-call timeouts; folder-time skipping with a periodic full check;
moved, renamed and missing files; configurable excluded paths; `picker index status`. Only still
photos are indexed: video files, including the movie half of iPhone Live Photos, are skipped.

Screenshots are detected conservatively, because a false positive silently removes a possible book
photo: a PNG whose dimensions match a known screen size and whose EXIF has no camera make and model
is confirmed (`is_screenshot`), while a PNG with no camera make is only flagged
(`screenshot_suspect`). Flagged photos take part in runs and appear in the report's needs-a-look
filter; confirmed ones are excluded from picks but still show in the loss-by-stage table, so a
misclassification is visible rather than invisible.

**Accept:** a counting test `Source` shows a first sync never reads the middle of a file (only the
head and tail ranges) and no full-file read, and a second sync of an unchanged tree opens no files; a
renamed fixture keeps its row and a deleted one is marked missing; screenshot and video fixtures are
handled as above; with 10 ms of synthetic latency the measured maximum in-flight reads is at least
8 (a concurrency assertion, not a wall-clock one, so the test isn't flaky on shared CI runners);
fixture times parse to the expected UTC values across time zones; a vanished mount yields offline
status rather than a hang.

### M2. Preview cache

Grid and working preview sizes; ThumbHash placeholders written to the index; the `PreviewSource`
chain with embedded previews (JPEG, HEIC, RAW) and full decode through the `Decoder` backends
(`image`, macOS ImageIO for HEIC, optional `libheif-rs`); orientation applied; the background warming
queue with on-screen priority and cancellation; the size cap with least-recently-used eviction. The
Synology thumbnail source plugs into the same chain in M3.

**Accept:** a counting test shows sources are tried in order and a cache hit makes no reads; an
embedded preview is used when present and a full decode only when it isn't; the rotated fixture comes
out upright; raising a queued photo's priority moves it ahead; passing the cap evicts the least
recently used previews.

### M3. Synology Photos client (read-only)

It is the fastest first-time path for both metadata and previews. Login (`SYNO.API.Auth`); item
listing (`SYNO.Foto.Browse.Item`, sorted by taken time and paged) to fill the index and attach
`synology_id`; albums and album items (`SYNO.Foto.Browse.Album`) for the answer key; thumbnails
(`SYNO.Foto.Thumbnail`, sizes `sm`, `m` and `xl`, `xl` being 1,280 px on the short side) as the first
`PreviewSource`; Personal Space (`SYNO.Foto`) and Shared Space (`SYNO.FotoTeam`), deduplicated by
fingerprint because a photo can appear in both. Also a spike: are the `@eaDir` thumbnail folders
visible over the SMB share? The API is unofficial and can change with a DSM update, so every caller
falls back to the file-based path when a call fails.

Credentials come from the macOS Keychain or an environment variable, never config or the repo.
Recording the response fixtures needs the live NAS (section 6), so `xtask record-synology` is a
one-off Adam runs; the tests themselves stay offline.

**Accept:** tests run against recorded responses with `wiremock`; index rows built from the API match
rows built from the files for the fixtures; a failing call falls through to the next preview source;
an unexpected response shape fails with a clear message, not a crash.

### M4. Bursts and events

Defaults: a new burst after a 90-second gap; a new event after a 3-hour gap or overnight; optional
split on a GPS jump over 25 km. All thresholds in config. "Overnight" is evaluated in the photo's own
local offset, so a 00:30 frame at a party belongs to the previous evening's event rather than opening
a new one.

**Accept:** fixture groups match `expected.json`; property test that every photo lands in exactly one
burst and one event and events don't overlap; a post-midnight fixture stays in its evening's event.

### M5. Near-duplicate stacks

64-bit dHash (or pHash) for every photo in range — including frames weeding will later reject — and
union-find into stacks within an event, linking photos whose hashes differ by 10 bits or fewer
(configurable) and that are within 10 minutes of each other. Union-find chains (A~B, B~C, A≁C), so a
candidate must also stay within the threshold of the stack's medoid, and a stack is capped in size
(configurable, default 12) so a long event can't collapse into one giant stack. A stack of one
member is still a stack; that's what makes "singleton" well defined for the pick stage and for stack
recall.

**Accept:** fixture near-duplicates share a stack; unrelated scenes don't; changing the threshold
changes stack counts as expected; a chain fixture that would merge three unrelated scenes without the
medoid rule produces two stacks, not one.

### M6. Quality weeding

Variance of Laplacian on a 512px grayscale image, taken as the maximum over a 3x3 tile grid so a
sharp subject on a soft background isn't rejected; exposure from clipped-pixel share and mean
luminance. Weeding consumes stacks and judges each photo relative to its stack's median, so one dim
party doesn't lose every frame. A stack is rejected only when every member fails; a singleton needs
to clear a higher absolute bar to be rejected, and is never rejected because of its neighbours
(there are none).

**Accept:** blurred and badly exposed fixtures are rejected with a readable reason; their sharp twins
are kept; a dark-but-sharp fixture is kept; a stack of one soft plus two sharp frames keeps the stack
and rejects only the soft frame; a stack where all frames are soft is rejected as a unit with a
reason naming the stack.

### M7. Vision picking

Three `Picker` implementations, sharing one set of request and response types:

- `GatewayPicker` — Vercel AI Gateway with Adam's dedicated key.
- `LocalPicker` — any local OpenAI-compatible server (Ollama, LM Studio, `mlx_lm.server`) at a
  configurable base URL, default `http://127.0.0.1:11434/v1`. It reuses the gateway's wire types, so
  it is a small impl and needs no new dependency. Local servers vary in structured-output support, so
  the parser repairs or rejects non-strict JSON and falls back to the heuristic pick when it can't
  parse. Nothing leaves the machine; a test asserts the base URL is loopback unless explicitly
  overridden. Suggested starting models: Qwen3-VL or Qwen2.5-VL at 7–8B, Q4, which wants roughly
  6–8 GB of RAM; a 4B model if the Mac is tight.
- `HeuristicPicker` — sharpest, best-exposed frame; the no-cost baseline and the fallback.

The prototype gateway model is `deepseek/deepseek-v4-flash-vision-exp`, set in `picker.toml`, so any
other vision model on the gateway can be tried by changing one line. Two calls:

- **Best of stack:** only for stacks of 2 or more; up to 8 frames at 768px long edge, labeled 1 to
  n; returns the chosen index and a short reason per frame. Singletons skip this call.
- **Event highlights:** the event's stack winners tiled into one or more contact-grid images (for
  example 4x6 tiles of 256px, each numbered), plus the event's date and size; returns the tile
  numbers worth a book page and a reason for each, capped at a configurable number of highlights per
  event so the precision metric has a stable denominator. Grids cut tokens per photo several times
  over compared with sending each photo.

Requests set temperature 0 and start reasoning effort at low (the gateway model also accepts none,
medium and high; M9 compares them). Every response is cached in SQLite under a key of the member
fingerprints, prompt version, provider, model id, temperature, reasoning effort and image long edge —
so a re-run costs nothing, switching models never reuses another model's answers, and a config change
that alters the images can't silently reuse a stale pick. Read the key from the macOS Keychain or
`AI_GATEWAY_API_KEY`, never config or the repo. Requests run 4 to 8 at a time with bounded retry and
backoff on 429 and 5xx; the cache write is idempotent, so a crashed run resumes without repaying.
See section 8 for cost controls.

**Accept:** tests use recorded gateway responses with `wiremock`; a malformed, refused or failed
response falls back to the heuristic pick and is flagged; `--dry-run` sends nothing and prints an
estimate; a spend-limit refusal from the gateway stops sending, keeps the cached answers and is
reported; a cached re-run makes zero API calls; changing the model id, temperature, reasoning effort
or image size in config changes the cache key; the local picker's tests make no non-loopback
connection.

### M8. Contact sheet

Static `report/index.html` plus thumbnails, opened with `--open`. One section per event (date, place
if known, counts). Highlights large; other stack winners medium; each stack expandable to its members
with the model's reason per frame; rejects greyed with their reason; filters for "time came from
mtime" and "screenshot suspected". Works offline with no JavaScript framework.

**Accept:** snapshot test of the HTML for the fixture run; page under 2 MB for the fixtures apart from
thumbnails.

### M9. Evaluation against the 2026 selects

`picker eval` takes two folders: the 336 selects (the album downloaded from Synology Photos or, after
M3, the album's name) and the about 316 photos of the final book. Cut selects are the ones in the
first folder but not the second. Match by path or filename plus capture time, then by fingerprint or
perceptual hash for renamed or recompressed copies. Report the section 1 metrics for the tuning
months and the held-out months separately — using the normalized 1×/1.6×/3× budgets — plus where the
cut selects rank, and the loss-by-stage table. The report gains an eval page showing each missed book
photo beside what the picker chose from its stack or event instead. Held-out scores print only with
`--final`, so tuning never sees them. Because every pick records its source, the same run can compare
gateway, local and heuristic pickers stack for stack.

**Accept:** a fixture answer key with known misses gives the expected numbers for both tiers; book
photos missing from the selects folder are flagged; unmatched answer-key items are listed, not
dropped; held-out scores never appear without `--final`; a book photo classified as a screenshot
appears in the loss table rather than vanishing.

### M10. Rune spike (time-boxed)

A Mac window over `picker-core` that scrolls a year of grid thumbnails from the preview cache, with
ThumbHash placeholders while they load, opens one event's stacks, and lets Adam promote, demote and
swap picks by keyboard, writing Manual picks to the index. Test it through Rune's headless mode
(render to PNG, scripted input). Deliverable is the spike plus a one-page memo: does Rune scroll
15,000 thumbnails smoothly, how long the first screen takes over wifi with a cold and a warm cache,
how painful the pinned revision and patch block are, and a recommendation (Rune, another Rust UI
framework, or SwiftUI over UniFFI).

**Accept:** a headless PNG of the fixture event matches a snapshot; the memo answers the four
questions.

After M9 the proof of concept is complete. M10 can run alongside M8 and M9 because it touches its own
crate.

## 8. Model cost controls

- **Local stages first.** Stacking and weeding run before any API call, so the model sees stack
  members and winners, not the whole library.
- **A free baseline.** `HeuristicPicker` produces a full run with no network, and `LocalPicker`
  produces a full run with no egress; both are the comparison points for whether the gateway is worth
  its cost.
- **Small images.** 768px for best-of-stack and 256px grid tiles for highlights, sent as JPEG data
  URLs.
- **Response cache** keyed by fingerprints, prompt version, provider, model id, temperature,
  reasoning effort and image size.
- **Dry run and calibration.** `--dry-run` sends nothing and prints the number of requests and
  images. `--sample 10` makes ten real requests and reads the token counts the gateway reports to
  estimate the full run, because this model's per-image token count isn't published.
- **Spend limit in Vercel.** Adam sets a spend limit on the dedicated gateway key when he creates it,
  and the CLI doesn't track spend against it. The client does know the limit exists: when the gateway
  refuses a call because the limit is reached, it stops sending, keeps every answer cached so far,
  uses heuristic picks for the rest, and says so in the terminal and the report. `--max-stacks` keeps
  test runs small.
- **Model.** `deepseek/deepseek-v4-flash-vision-exp` through the gateway, at low reasoning effort. It
  is an experimental model and may change or disappear, so the model id is recorded with every pick,
  and `picker.toml` can name a second vision model to fall back to when calls fail.

Rough estimate for one year, to be replaced by the calibration run. Assuming up to about 15,000
photos (2026 holds several thousand; M1 gives the real count): about 5 to 6 million input tokens and
1 to 2 million output and reasoning tokens. At the gateway's listed price for this model on Dec 21,
2026 (about $0.22 per million input tokens and $0.65 per million output tokens, served by DeepInfra),
that is roughly $1 to $3 for the year. M9's metrics on 2026 will show whether a pricier model — or the
local one — picks better.

**Privacy note.** Thumbnails of family photos, including the kids, go through Vercel to DeepInfra,
the US company that serves this model. Vercel lists that endpoint as not training on requests, but
not as zero data retention. `--picker local` and `--picker heuristic` keep every pixel on the Mac;
the picker's source is recorded per pick, so Adam can run one year locally without losing the
comparison.

## 9. Supplying the 2026 answer key

Adam supplies the answer key as two folders:

1. The 2026 selects (336 photos): the album downloaded from Synology Photos or, once M3 is built,
   just the album's name.
2. The final book (about 316 photos): the photos that made the finished Artifact Uprising book. The
   about 20 cut selects are the difference between the two folders.
3. Nothing else is needed: every other 2026 photo counts as not chosen.

Agents treat the answer key as read-only and never show it to the model: no prompt or example may
include Adam's selects, or the score would measure memory rather than judgment. Both folders are on
the sync exclusion list (section 2), so the downloaded copies are never indexed as library photos.
Every stage reads from the NAS and writes only to the Mac's index, cache and report folder.

## 10. Rules for agents

- Read-only against the NAS and Synology Photos. No deletes, moves, tags or album changes.
- No secrets in the repo, config or logs; API keys and NAS passwords come from the Keychain or
  environment.
- No API calls in tests; use `wiremock` with recorded fixtures, and a stub server for the local
  picker.
- Any run that calls the vision model on real photos waits for Adam's go-ahead and relies on the
  spend limit he sets on the gateway key.
- Keep each PR to one milestone, with its acceptance tests passing in CI.

## 11. Decision log

Settled on 2026-12-21 during review:

- **Workspace layout:** crates at the repo root of `mem-maker`, not in a `photo-picker/`
  subdirectory.
- **Pipeline order:** stack before weed. Hashing is cheap and blur-tolerant, so every frame is
  stacked, and weeding rejects whole stacks rather than individual frames that had no near-duplicate
  to be rescued by.
- **Review budgets:** normalized to the scored set (1×, 1.6×, 3× the book photos in the half under
  test); the absolute full-year curve is reported only after the prompt is frozen.
- **Local vision model:** in scope as a third `Picker` implementation behind the trait, reusing the
  gateway's OpenAI-compatible types against a local server. This gives a no-egress path for the
  kids' photos from the start and a head-to-head comparison at M9.

Earlier decisions, carried forward:

- **Synology Photos API:** using Synology's unofficial API for speed is fine, with the file-based
  path as the source of truth and the fallback.
- **Vision model and spend:** DeepSeek V4 Flash Vision through Adam's Vercel AI Gateway account, on a
  dedicated key whose spend limit Adam sets in Vercel. The CLI handles hitting that limit but doesn't
  track spend itself.
- **Answer key:** the 336 selects and the about 316 final-book photos, both supplied as folders.
- **Tuning split:** odd months for tuning, even months for the final score (section 1).
- **Library:** still photos only. Live Photo videos are dropped, screenshots are excluded, and RAW
  files are rare, so only their embedded previews are read. The index and the Synology client cover
  both Personal Space and Shared Space.
- **Mac app:** Rune is the preferred UI framework if the M10 spike shows it can carry the review
  screen; Adam is open to a better choice.

## Sources

- Rune: https://github.com/anomalyco/rune
- nom-exif: https://docs.rs/crate/nom-exif/latest/source/README.md
- image_hasher: https://docs.rs/crate/image_hasher/3.0.0
- imageproc: https://docs.rs/crate/imageproc/0.27.0/source/CHANGELOG.md
- rawler: https://lib.rs/crates/rawler
- libheif-rs: https://github.com/harana-oss/libheif-rs
- heic (imazen): https://docs.rs/crate/heic/0.2.0/source/README.md
- smb: https://docs.rs/crate/smb/latest
- Synology Photos API notes: https://github.com/zeichensatz/SynologyPhotosAPI
- synology-api (Python, for endpoint reference): https://www.github.com/N4S4/synology-api
- Vercel AI Gateway, Chat Completions and structured outputs:
  https://vercel.com/docs/ai-gateway/sdks-and-apis/openai-chat-completions/structured-outputs
- Vercel AI Gateway, images in Chat Completions:
  https://vercel.com/docs/ai-gateway/sdks-and-apis/openai-chat-completions/images
