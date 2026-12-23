//! Making recorded Synology responses safe to commit.
//!
//! A recording is real: it carries the family's file names, capture times, album names and small
//! thumbnails of their photos. None of that needs to be in the repository for a test to work — the
//! tests care about the *shape* of the data, not the people in it. This pass keeps every key and
//! every value type, and replaces the identifying values with deterministic placeholders.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use image::RgbImage;
use serde_json::Value;

/// The most recent recorded time is moved to this instant, so the set still ends "now" while
/// keeping every relative gap — which is what bucketing actually depends on. Anchoring on the
/// earliest instead would push recent photos decades into the future.
const SYNTHETIC_LATEST: i64 = 1_766_966_400; // 2026-12-22T00:00:00Z

/// Below this, a number is a count rather than a timestamp.
const MIN_EPOCH_SECONDS: i64 = 1_000_000_000;
/// Above this, a timestamp is in milliseconds. Synology uses both units.
const MILLISECOND_FLOOR: i64 = 1_000_000_000_000;

#[derive(Debug, Default)]
pub struct Summary {
    pub files_rewritten: usize,
    pub names_replaced: usize,
    pub timestamps_shifted: usize,
    pub thumbnails_replaced: usize,
}

/// Rewrite every recording in `dir` in place.
pub fn sanitize_dir(dir: &Path) -> Result<Summary> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .with_context(|| format!("listing {}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();

    // One offset for the whole set, so ids and times stay consistent between files.
    let mut latest = 0_i64;
    let mut documents: Vec<(std::path::PathBuf, Value)> = Vec::new();
    for path in entries
        .iter()
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
    {
        let bytes = std::fs::read(path)?;
        let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        visit(&document, &mut |key, value| {
            if is_timestamp(key) {
                if let Some(seconds) = as_epoch_seconds(value) {
                    latest = latest.max(seconds);
                }
            }
        });
        documents.push((path.clone(), document));
    }

    let delta = if latest == 0 {
        0
    } else {
        SYNTHETIC_LATEST - latest
    };

    let mut summary = Summary::default();
    for (path, mut document) in documents {
        rewrite(&mut document, delta, &mut summary);
        let bytes = serde_json::to_vec_pretty(&document)?;
        std::fs::write(&path, bytes)?;
        summary.files_rewritten += 1;
    }

    // Thumbnails are photographs. Replace the pixels, keep the dimensions and the fact that it is a
    // JPEG, which is all a preview test needs.
    for path in entries
        .iter()
        .filter(|path| path.extension().is_some_and(|e| e == "bin"))
    {
        if replace_image(path)? {
            summary.thumbnails_replaced += 1;
        }
    }

    Ok(summary)
}

fn is_timestamp(key: &str) -> bool {
    key == "time" || key.ends_with("_time")
}

/// Epoch seconds for a value in either unit, so both can be compared on one scale.
fn as_epoch_seconds(value: &Value) -> Option<i64> {
    let raw = value.as_i64()?;
    if raw >= MILLISECOND_FLOOR {
        Some(raw / 1000)
    } else if raw >= MIN_EPOCH_SECONDS {
        Some(raw)
    } else {
        None
    }
}

/// Shift a timestamp by `delta` seconds, in its own unit. `None` when the value is not a timestamp,
/// so counters that happen to end in `_time` are left alone.
fn shift_timestamp(value: &Value, delta: i64) -> Option<Value> {
    let raw = value.as_i64()?;
    if raw >= MILLISECOND_FLOOR {
        Some(Value::from(raw + delta.saturating_mul(1000)))
    } else if raw >= MIN_EPOCH_SECONDS {
        Some(Value::from(raw + delta))
    } else {
        None
    }
}

fn rewrite(value: &mut Value, delta: i64, summary: &mut Summary) {
    match value {
        Value::Object(map) => {
            // Items carry an id and a file name; albums carry an id, a name and a count.
            let id = map.get("id").and_then(Value::as_i64);
            let is_album = map.contains_key("item_count") && map.contains_key("name");

            if let Some(id) = id {
                if let Some(Value::String(filename)) = map.get("filename").cloned() {
                    let replacement = match filename.rsplit_once('.') {
                        Some((_, extension)) => format!("IMG_{id}.{extension}"),
                        None => format!("IMG_{id}.jpg"),
                    };
                    map.insert("filename".to_string(), Value::String(replacement));
                    summary.names_replaced += 1;
                }
            }

            if is_album {
                if let Some(id) = id {
                    if let Some(slot) = map.get_mut("name") {
                        *slot = Value::String(format!("Album {id}"));
                        summary.names_replaced += 1;
                    }
                }
                for key in ["passphrase", "shared"] {
                    if let Some(slot) = map.get_mut(key) {
                        *slot = Value::String(format!("<{key}>"));
                    }
                }
            }

            if let Some(slot) = map.get_mut("owner_user_id") {
                *slot = Value::from(1);
            }

            for (key, child) in map.iter_mut() {
                if is_timestamp(key) {
                    if let Some(shifted) = shift_timestamp(child, delta) {
                        *child = shifted;
                        summary.timestamps_shifted += 1;
                        continue;
                    }
                }
                rewrite(child, delta, summary);
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite(item, delta, summary);
            }
        }
        _ => {}
    }
}

fn visit(value: &Value, f: &mut impl FnMut(&str, &Value)) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                f(key, child);
                visit(child, f);
            }
        }
        Value::Array(items) => {
            for item in items {
                visit(item, f);
            }
        }
        _ => {}
    }
}

/// Replace a recorded thumbnail's pixels with generated content of the same size.
fn replace_image(path: &Path) -> Result<bool> {
    let bytes = std::fs::read(path)?;
    let Ok(decoded) = image::load_from_memory(&bytes) else {
        return Ok(false); // an error body, not an image
    };
    let (width, height) = (decoded.width(), decoded.height());
    let scene: RgbImage = crate::scene::render(crate::scene::Style::Harbor, 7, width, height);
    let mut buffer = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, 80);
    encoder.encode(
        scene.as_raw(),
        scene.width(),
        scene.height(),
        image::ExtendedColorType::Rgb8,
    )?;
    std::fs::write(path, buffer)?;
    Ok(true)
}

/// Counts, for the summary printed to the user.
#[must_use]
pub fn describe(summary: &Summary) -> BTreeMap<&'static str, usize> {
    BTreeMap::from([
        ("files rewritten", summary.files_rewritten),
        ("names replaced", summary.names_replaced),
        ("timestamps shifted", summary.timestamps_shifted),
        ("thumbnails replaced", summary.thumbnails_replaced),
    ])
}
