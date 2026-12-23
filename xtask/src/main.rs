//! Repo tasks. Run with `cargo xtask <task>`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use xtask::{GenerateOptions, expected_json_bytes, generate_all, manifest_json_bytes};

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  gen-fixtures [--check] [--out DIR] [--heic]
      Regenerate fixtures/ (images, expected.json, manifest.json).
      --check   compare the committed set against a fresh run and fail on any difference
      --out     write somewhere other than fixtures/
      --heic    rebuild the committed HEIC assets with sips (macOS only)

  sanitize-synology [--dir DIR]
      Replace the identifying values in fixtures/synology/ with placeholders, in place.
      Run this before committing a recording.

  record-synology --host HOST [--user NAME] [--out DIR] [--https] [--limit N]
      Record real Synology Photos responses into fixtures/synology/.
      Reads the password from PICKER_NAS_PASSWORD. Every call is a GET; nothing on the NAS changes.";

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    let Some(task) = args.next() else {
        println!("{USAGE}");
        return Ok(());
    };
    match task.as_str() {
        "gen-fixtures" => gen_fixtures(args.collect()),
        "record-synology" => record_synology(args.collect()),
        "sanitize-synology" => sanitize_synology(args.collect()),
        "-h" | "--help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => bail!("unknown task {other:?}\n\n{USAGE}"),
    }
}

fn gen_fixtures(args: Vec<String>) -> Result<()> {
    let mut check = false;
    let mut heic = false;
    let mut out = None;
    let mut args = args.into_iter();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--heic" => heic = true,
            "--out" => {
                out = Some(PathBuf::from(
                    args.next().ok_or_else(|| anyhow!("--out needs a path"))?,
                ));
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }

    let dir = out.unwrap_or_else(xtask::fixtures_dir);
    if heic {
        xtask::render_committed_assets(&dir)?;
    }
    if check {
        return check_against(&dir);
    }

    let generation = generate_all(
        &dir,
        &GenerateOptions {
            require_committed: true,
        },
    )?;
    fs::write(
        dir.join("expected.json"),
        expected_json_bytes(&generation.expected)?,
    )?;
    fs::write(
        dir.join("manifest.json"),
        manifest_json_bytes(&generation.files)?,
    )?;
    println!(
        "wrote {} fixtures ({} bytes) to {}",
        generation.files.len(),
        generation
            .files
            .iter()
            .map(|f| f.bytes.len())
            .sum::<usize>(),
        dir.display()
    );
    Ok(())
}

fn sanitize_synology(args: Vec<String>) -> Result<()> {
    let mut dir = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => {
                dir = Some(PathBuf::from(
                    args.next().ok_or_else(|| anyhow!("--dir needs a path"))?,
                ))
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }
    let dir = dir.unwrap_or_else(|| xtask::fixtures_dir().join("synology"));
    let summary = xtask::sanitize::sanitize_dir(&dir)?;
    for (label, count) in xtask::sanitize::describe(&summary) {
        println!("{label}: {count}");
    }
    println!("sanitised {}", dir.display());
    Ok(())
}

fn record_synology(args: Vec<String>) -> Result<()> {
    let mut host = None;
    let mut user = None;
    let mut out = None;
    let mut limit = 10;
    let mut https = false;
    let mut args = args.into_iter();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--host" => {
                host = Some(
                    args.next()
                        .ok_or_else(|| anyhow!("--host needs host:port"))?,
                );
            }
            "--user" => user = Some(args.next().ok_or_else(|| anyhow!("--user needs a name"))?),
            "--out" => {
                out = Some(PathBuf::from(
                    args.next().ok_or_else(|| anyhow!("--out needs a path"))?,
                ))
            }
            "--limit" => {
                limit = args
                    .next()
                    .ok_or_else(|| anyhow!("--limit needs a number"))?
                    .parse()
                    .context("parsing --limit")?;
            }
            "--https" => https = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }

    let host =
        host.ok_or_else(|| anyhow!("--host is required, for example --host camel.local:5000"))?;
    let user = user.ok_or_else(|| anyhow!("--user is required"))?;
    let password = env::var("PICKER_NAS_PASSWORD").map_err(|_| {
        anyhow!(
            "set PICKER_NAS_PASSWORD to the NAS password for {user}; it is never written anywhere"
        )
    })?;
    let out = out.unwrap_or_else(|| xtask::fixtures_dir().join("synology"));

    let summary = xtask::synology::record(&xtask::synology::RecordOpts {
        host,
        user,
        password,
        https,
        out: out.clone(),
        limit,
    })?;

    println!(
        "recorded {} files into {}",
        summary.files.len(),
        out.display()
    );
    for note in &summary.notes {
        println!("  note: {note}");
    }
    if !summary.personal_fields.is_empty() {
        println!("\nThis recording contains personal data:");
        for field in &summary.personal_fields {
            println!("  - {field}");
        }
        println!("Review it before committing. Session ids and passwords are already scrubbed.");
    }
    Ok(())
}

/// Regenerate into a scratch directory and compare with what is committed.
fn check_against(dir: &Path) -> Result<()> {
    let scratch = env::temp_dir().join(format!("mem-maker-fixtures-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);

    let generation = generate_all(
        &scratch,
        &GenerateOptions {
            require_committed: false,
        },
    )?;

    let mut problems = Vec::new();
    for file in &generation.files {
        if file.committed || file.bytes.is_empty() {
            continue;
        }
        match fs::read(dir.join(&file.path)) {
            Ok(committed) if committed == file.bytes => {}
            Ok(_) => problems.push(format!("{} differs from a fresh run", file.path)),
            Err(_) => problems.push(format!("{} is missing", file.path)),
        }
    }

    let fresh_expected = expected_json_bytes(&generation.expected)?;
    match fs::read(dir.join("expected.json")) {
        Ok(committed) if committed == fresh_expected => {}
        Ok(_) => problems.push("expected.json differs from a fresh run".to_string()),
        Err(_) => problems.push("expected.json is missing".to_string()),
    }

    let _ = fs::remove_dir_all(&scratch);

    if problems.is_empty() {
        println!("fixtures match a fresh run");
        return Ok(());
    }
    for problem in &problems {
        println!("- {problem}");
    }
    bail!("{} fixture problem(s)", problems.len())
}
