# mem-maker

Tooling for turning raw photo archives into printed books.

The current work is a photo picker: given a date range, narrow a year of family photos into a
reviewable contact sheet of picks and rejects. The plan, decisions and milestone list live in
[`plans/photo-picker-poc.md`](plans/photo-picker-poc.md).

## Layout

```
crates/
  picker-core/     # catalog, bucketing, stacking, quality, picking, evaluation
  picker-decode/   # preview sources and decoder backends
  picker-vision/   # Picker trait: AI Gateway, local VLM, heuristic and mock implementations
  picker-synology/ # read-only client for the unofficial Synology Photos API
  picker-report/   # HTML contact sheet and evaluation page
  picker-cli/      # the `picker` binary
xtask/             # repo tasks: fixture generation
fixtures/          # generated test images + their ground truth
```

## The picker CLI

The catalog is a SQLite file on the Mac. It is built once from the mounted share and then kept in
sync, so every later stage reads local disk and touches the NAS only for changes.

```console
# Build or update the catalog. Reads only the head and tail of each new or changed file.
cargo run -p picker-cli -- index sync --root /Volumes/photo

# What is in it.
cargo run -p picker-cli -- index status --root /Volumes/photo
cargo run -p picker-cli -- index status --root /Volumes/photo --json
```

The index defaults to `~/Library/Application Support/PhotoPicker/<library>/index.sqlite`; pass
`--index` to put it somewhere else. `--exclude` leaves a library-relative folder alone entirely,
which is how the answer-key exports stay out of the catalog.

## Previews

Preview files live in a `cache` directory beside the index and are addressed by fingerprint, so a
renamed original keeps its rendition.

```console
# Produce the grid and working previews a review screen needs.
cargo run -p picker-cli -- previews warm --root /Volumes/photo \
    --from 2026-01-01 --to 2027-01-01 --size grid --size working
```

Each preview comes from the cheapest source that can satisfy it: the cache, a preview embedded in
the file, or a full decode. Cached previews are capped at 20 GB, evicting least recently used first.

> **HEIC is not decoded yet.** iPhone originals need a platform decoder (ImageIO on macOS, or
> libheif); this build has neither, so those files report `no decoder for heic files in this build`
> and produce no preview. Everything else — JPEG, PNG, TIFF, WebP — works.

## Tasks

```console
cargo xtask gen-fixtures          # regenerate fixtures/, expected.json and manifest.json
cargo xtask gen-fixtures --check  # fail if the committed set no longer matches a fresh run
cargo xtask gen-fixtures --heic   # rebuild the committed HEIC assets (macOS, run rarely)
```

Fixtures are committed rather than built on the fly: snapshot tests and hash thresholds depend on
encoder output, so `fixtures/manifest.json` records a checksum for every file and CI fails when a
dependency bump changes the bytes.

Everything in the test suite runs offline — no NAS, no network, no API key.
