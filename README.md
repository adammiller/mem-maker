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
