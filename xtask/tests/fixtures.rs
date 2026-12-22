//! Tests over the committed fixture set.
//!
//! These are the M0 acceptance tests: fixtures regenerate deterministically, `expected.json` lists
//! each image's true group, quality and time, and the manifest catches an encoder change. They need
//! no NAS, no network and no API key.

use std::fs;
use std::path::{Path, PathBuf};

use xtask::{GenerateOptions, expected_json_bytes, generate_all, manifest_json_bytes};

fn fixtures() -> PathBuf {
    xtask::fixtures_dir()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mem-maker-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn manifest_checksums_match_the_committed_files() {
    let root = fixtures();
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("manifest.json")).expect("manifest.json"))
            .expect("manifest.json parses");

    let files = manifest["files"]
        .as_array()
        .expect("manifest has a files array");
    assert!(
        files.len() >= 40,
        "expected the full fixture set, got {}",
        files.len()
    );

    for entry in files {
        let path = entry["path"].as_str().expect("path");
        let bytes = fs::read(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        let expected_bytes = entry["bytes"].as_u64().expect("bytes");
        assert_eq!(
            u64::try_from(bytes.len()).expect("len"),
            expected_bytes,
            "{path}: size differs from the manifest"
        );
        let hash = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(
            hash,
            entry["blake3"].as_str().expect("checksum"),
            "{path}: contents differ from the manifest. If this is a deliberate regeneration, \
             re-run `cargo xtask gen-fixtures`; if not, an encoder dependency changed."
        );
    }
}

#[test]
fn expected_json_matches_a_fresh_run() {
    let scratch = temp_dir("expected");
    let generation = generate_all(
        &scratch,
        &GenerateOptions {
            require_committed: false,
        },
    )
    .expect("generation succeeds");
    let fresh = expected_json_bytes(&generation.expected).expect("serialize");
    let committed = fs::read(fixtures().join("expected.json")).expect("expected.json");
    let _ = fs::remove_dir_all(&scratch);

    assert_eq!(
        String::from_utf8_lossy(&fresh),
        String::from_utf8_lossy(&committed),
        "expected.json is stale: re-run `cargo xtask gen-fixtures`"
    );
}

#[test]
fn generated_files_are_byte_identical_across_runs() {
    let first = temp_dir("determinism-a");
    let second = temp_dir("determinism-b");
    let a = generate_all(
        &first,
        &GenerateOptions {
            require_committed: false,
        },
    )
    .expect("first generation");
    let b = generate_all(
        &second,
        &GenerateOptions {
            require_committed: false,
        },
    )
    .expect("second generation");

    let names: Vec<_> = a.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        names,
        b.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>()
    );

    for (left, right) in a.files.iter().zip(b.files.iter()) {
        assert_eq!(
            left.bytes, right.bytes,
            "{} is not deterministic",
            left.path
        );
    }

    // And the committed copies match what a run produces today.
    for file in &a.files {
        if file.committed || file.bytes.is_empty() {
            continue;
        }
        let committed = fs::read(fixtures().join(&file.path)).expect("committed fixture");
        assert!(
            committed == file.bytes,
            "{} on disk differs from a fresh run",
            file.path
        );
    }

    let _ = fs::remove_dir_all(&first);
    let _ = fs::remove_dir_all(&second);
}

#[test]
fn manifest_records_the_versions_that_produced_the_fixtures() {
    let scratch = temp_dir("manifest");
    let generation = generate_all(
        &scratch,
        &GenerateOptions {
            require_committed: false,
        },
    )
    .expect("generation");
    let manifest: serde_json::Value =
        serde_json::from_slice(&manifest_json_bytes(&generation.files).expect("serialize"))
            .expect("parses");
    let _ = fs::remove_dir_all(&scratch);

    for name in ["image", "image_hasher", "blake3"] {
        let version = manifest["dependencies"][name].as_str().unwrap_or("unknown");
        assert_ne!(
            version, "unknown",
            "manifest must record the {name} version"
        );
    }
    assert!(
        manifest["toolchain"]
            .as_str()
            .unwrap_or_default()
            .starts_with("rustc"),
        "manifest must record the toolchain"
    );
}

#[test]
fn exif_round_trips_through_an_independent_reader() {
    let path = fixtures().join("jpeg/party_01.jpg");
    let exif = read_exif(&path);

    assert_eq!(text_of(&exif, exif::Tag::Make), Some("Fixture".to_string()));
    assert_eq!(
        text_of(&exif, exif::Tag::Model),
        Some("SceneCam 1".to_string())
    );
    assert_eq!(
        text_of(&exif, exif::Tag::DateTimeOriginal),
        Some("2026-07-04 21:30:00".to_string())
    );
    assert_eq!(
        text_of(&exif, exif::Tag::OffsetTimeOriginal),
        Some("+02:00".to_string())
    );
    assert_eq!(
        exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0)),
        Some(1)
    );
}

#[test]
fn a_fixture_can_omit_datetime_original_to_exercise_the_fallback() {
    let exif = read_exif(&fixtures().join("jpeg/create_date_only.jpg"));
    assert!(
        exif.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
            .is_none(),
        "this fixture exists to exercise the CreateDate fallback"
    );
    assert_eq!(
        text_of(&exif, exif::Tag::DateTime),
        Some("2026-07-09 08:30:00".to_string())
    );
}

#[test]
fn the_rotated_fixture_is_stored_landscape_and_flagged_for_rotation() {
    let path = fixtures().join("jpeg/rotated_iphone.jpg");
    let image = image::ImageReader::open(&path)
        .expect("open")
        .with_guessed_format()
        .expect("format")
        .decode()
        .expect("decode");
    assert_eq!(
        (image.width(), image.height()),
        (640, 480),
        "stored dimensions are landscape; upright is 480x640"
    );

    let exif = read_exif(&path);
    assert_eq!(
        exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0)),
        Some(6),
        "orientation 6 means rotate 90 CW on display"
    );
}

#[test]
fn expected_json_places_the_time_zone_pairs_on_the_right_utc_day() {
    let expected: serde_json::Value =
        serde_json::from_slice(&fs::read(fixtures().join("expected.json")).expect("expected.json"))
            .expect("parses");
    let images = expected["images"].as_array().expect("images");

    let find = |name: &str| {
        images
            .iter()
            .find(|image| image["file"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} is missing from expected.json"))
    };

    assert_eq!(
        find("jpeg/tz_01.jpg")["captured_at_utc"].as_str(),
        Some("2026-07-06T07:00:00Z")
    );
    assert_eq!(
        find("jpeg/tz_02.jpg")["captured_at_utc"].as_str(),
        Some("2026-07-06T16:00:00Z"),
        "same wall clock as tz_01, nine hours apart in UTC"
    );
    assert_eq!(
        find("jpeg/tz_04.jpg")["captured_at_utc"].as_str(),
        Some("2026-07-08T06:40:00Z"),
        "a late-evening -07:00 frame lands on the next UTC day"
    );

    // A file with no usable time at all.
    let no_time = find("jpeg/no_date_no_exif.jpg");
    assert!(no_time["captured_at"].is_null());
    assert_eq!(no_time["time_source"].as_str(), Some("mtime"));

    // A file whose time comes from the name, with no known offset.
    let from_name = find("jpeg/2026-03-14_091500_garden.jpg");
    assert_eq!(
        from_name["captured_at"].as_str(),
        Some("2026-03-14T09:15:00")
    );
    assert_eq!(from_name["time_source"].as_str(), Some("filename"));
    assert!(from_name["utc_offset_min"].is_null());
}

fn read_exif(path: &Path) -> exif::Exif {
    let file = fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut reader = std::io::BufReader::new(&file);
    exif::Reader::new()
        .read_from_container(&mut reader)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Variance of a 3x3 Laplacian response, the metric M6 scores sharpness with, plus mean luma.
fn laplacian_and_luma(path: &Path) -> (f64, f64) {
    let image = image::ImageReader::open(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .with_guessed_format()
        .expect("format")
        .decode()
        .expect("decode")
        .to_luma8();
    let (w, h) = image.dimensions();

    let (mut sum, mut sum_sq, mut luma, mut count) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let centre = f64::from(image.get_pixel(x, y)[0]);
            let response = f64::from(image.get_pixel(x, y - 1)[0])
                + f64::from(image.get_pixel(x, y + 1)[0])
                + f64::from(image.get_pixel(x - 1, y)[0])
                + f64::from(image.get_pixel(x + 1, y)[0])
                - 4.0 * centre;
            sum += response;
            sum_sq += response * response;
            luma += centre;
            count += 1.0;
        }
    }
    let mean = sum / count;
    (sum_sq / count - mean * mean, luma / count)
}

#[test]
fn sharp_and_blurred_fixtures_separate_by_laplacian_variance() {
    for (sharp, blurred) in [
        ("jpeg/party_01.jpg", "jpeg/party_02.jpg"),
        ("jpeg/hike_01.jpg", "jpeg/hike_02.jpg"),
    ] {
        let (sharp_variance, _) = laplacian_and_luma(&fixtures().join(sharp));
        let (blurred_variance, _) = laplacian_and_luma(&fixtures().join(blurred));
        assert!(
            sharp_variance > blurred_variance * 100.0,
            "{sharp} ({sharp_variance:.1}) should be at least a hundred times sharper than \
             {blurred} ({blurred_variance:.1}); if this fails the blur fixtures no longer test \
             anything"
        );
    }
}

#[test]
fn the_exposure_fixtures_are_extreme_and_the_dim_one_stays_sharp() {
    let (under_variance, under_luma) = laplacian_and_luma(&fixtures().join("jpeg/beach_01.jpg"));
    let (over_variance, over_luma) = laplacian_and_luma(&fixtures().join("jpeg/beach_02.jpg"));
    let (dim_variance, dim_luma) = laplacian_and_luma(&fixtures().join("jpeg/beach_03.jpg"));

    assert!(under_luma < 20.0, "underexposed mean luma {under_luma:.1}");
    assert!(over_luma > 240.0, "overexposed mean luma {over_luma:.1}");
    assert!(
        dim_luma > under_luma && dim_luma < over_luma,
        "the dim frame sits between the two extremes"
    );

    // This is the property M6 depends on: the dim but correctly exposed frame is plainly the
    // sharpest of its stack, so a stack-relative rule keeps it and a naive absolute one does not.
    assert!(
        dim_variance > under_variance * 5.0 && dim_variance > over_variance * 5.0,
        "dim frame {dim_variance:.1} vs underexposed {under_variance:.1} and overexposed \
         {over_variance:.1}"
    );
}

#[test]
fn the_chain_fixture_straddles_the_stack_threshold() {
    let expected: serde_json::Value =
        serde_json::from_slice(&fs::read(fixtures().join("expected.json")).expect("expected.json"))
            .expect("parses");
    let images = expected["images"].as_array().expect("images");
    let hash_of = |name: &str| -> u64 {
        let image = images
            .iter()
            .find(|image| image["file"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} is missing from expected.json"));
        u64::from_str_radix(image["dhash64"].as_str().expect("dhash64"), 16).expect("hex")
    };
    let distance = |a: &str, b: &str| (hash_of(a) ^ hash_of(b)).count_ones();

    // M5's default: two frames stack when their hashes differ by at most 10 bits.
    let threshold = 10;
    let ab = distance("jpeg/chain_a.jpg", "jpeg/chain_b.jpg");
    let bc = distance("jpeg/chain_b.jpg", "jpeg/chain_c.jpg");
    let ac = distance("jpeg/chain_a.jpg", "jpeg/chain_c.jpg");

    assert!(ab <= threshold, "a to b is {ab} bits, should link");
    assert!(bc <= threshold, "b to c is {bc} bits, should link");
    assert!(
        ac > threshold,
        "a to c is {ac} bits and must exceed {threshold}, or union-find chaining has nothing to \
         be tested against"
    );
}

fn text_of(exif: &exif::Exif, tag: exif::Tag) -> Option<String> {
    exif.get_field(tag, exif::In::PRIMARY).map(|field| {
        // kamadak-exif renders ASCII values with their quotes; the fixtures only ever store plain
        // ASCII here, so trim them.
        field
            .display_value()
            .to_string()
            .trim_matches('"')
            .to_string()
    })
}
