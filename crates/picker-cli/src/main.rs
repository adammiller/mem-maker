//! `picker`, the command line front end.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use picker_core::{Index, LocalFs, SyncOpts, SyncOutcome, default_index_path, sync};

#[derive(Parser)]
#[command(
    name = "picker",
    version,
    about = "Turn a year of family photos into a reviewable contact sheet"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Keep the local catalog in sync with the library.
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
}

#[derive(Subcommand)]
enum IndexCommand {
    /// List the library and read only the files that are new or changed.
    Sync {
        /// The mounted photo share, for example /Volumes/photo.
        #[arg(long)]
        root: PathBuf,
        /// Where the catalog lives. Defaults to Application Support for this library.
        #[arg(long)]
        index: Option<PathBuf>,
        /// A library-relative path to leave alone, such as an answer-key folder. Repeatable.
        #[arg(long = "exclude")]
        exclude: Vec<PathBuf>,
        /// Reads in flight.
        #[arg(long, default_value_t = 16)]
        workers: usize,
    },
    /// Report what the catalog holds.
    Status {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        index: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Index { command } => match command {
            IndexCommand::Sync {
                root,
                index,
                exclude,
                workers,
            } => sync_command(&root, index, &exclude, workers),
            IndexCommand::Status { root, index, json } => status_command(&root, index, json),
        },
    }
}

fn index_path(root: &Path, override_path: Option<PathBuf>) -> PathBuf {
    override_path.unwrap_or_else(|| default_index_path(root))
}

fn sync_command(
    root: &Path,
    override_path: Option<PathBuf>,
    exclude: &[PathBuf],
    workers: usize,
) -> Result<()> {
    if !root.is_dir() {
        bail!(
            "{} is not a directory; is the photo share mounted?",
            root.display()
        );
    }

    let path = index_path(root, override_path);
    let mut index = Index::open(&path)?;
    let source = LocalFs::new(root);

    let options = SyncOpts {
        exclude: exclude
            .iter()
            .map(|entry| entry.to_string_lossy().replace('\\', "/"))
            .collect(),
        workers,
        ..SyncOpts::default()
    };

    let started = Instant::now();
    let outcome = sync(&source, &mut index, &options)?;
    let elapsed = started.elapsed();

    match outcome {
        SyncOutcome::Offline(reason) => {
            println!("offline: {reason}");
        }
        SyncOutcome::Complete(stats) => {
            println!(
                "scanned {} director{}, skipped {} unchanged, saw {} files",
                stats.directories_scanned,
                if stats.directories_scanned == 1 {
                    "y"
                } else {
                    "ies"
                },
                stats.directories_skipped,
                stats.files_seen
            );
            println!(
                "{} added, {} changed, {} moved, {} unchanged, {} missing",
                stats.added, stats.changed, stats.moved, stats.unchanged, stats.missing
            );
            println!(
                "skipped {} video{}, {} other file{}, {} range read{}",
                stats.skipped_video,
                plural(stats.skipped_video),
                stats.skipped_other,
                plural(stats.skipped_other),
                stats.reads,
                plural(stats.reads)
            );
            for failure in &stats.failures {
                println!("  could not read: {failure}");
            }
            if stats.failed > 0 {
                println!("{} file(s) could not be read", stats.failed);
            }
        }
    }

    println!("index {} ({:.1}s)", path.display(), elapsed.as_secs_f64());
    Ok(())
}

fn status_command(root: &Path, override_path: Option<PathBuf>, json: bool) -> Result<()> {
    let path = index_path(root, override_path);
    if !path.exists() {
        bail!(
            "no index at {}; run `picker index sync --root {}` first",
            path.display(),
            root.display()
        );
    }
    let index = Index::open(&path)?;
    let stats = index.stats()?;

    if json {
        println!("{}", serde_json::to_string_pretty(&stats)?);
        return Ok(());
    }

    println!("index      {}", path.display());
    println!("schema     v{}", index.version()?);
    println!("photos     {}", stats.photos);
    println!("missing    {}", stats.missing);
    println!("folders    {}", stats.folders);
    println!(
        "screenshots {} confirmed, {} suspected",
        stats.screenshots, stats.screenshot_suspects
    );
    if stats.without_instant > 0 {
        println!(
            "no instant  {} (a wall clock but no UTC offset; flagged in the report)",
            stats.without_instant
        );
    }
    println!("by kind     {}", format_counts(&stats.by_kind));
    println!("by time     {}", format_counts(&stats.by_time_source));
    if let Some(when) = stats.newest_indexed_at {
        if let Some(instant) = chrono::DateTime::from_timestamp(when, 0) {
            println!("last sync   {}", instant.format("%Y-%m-%d %H:%M:%SZ"));
        }
    }
    Ok(())
}

fn format_counts(counts: &std::collections::BTreeMap<String, usize>) -> String {
    if counts.is_empty() {
        return "-".to_string();
    }
    counts
        .iter()
        .map(|(key, value)| format!("{key} {value}"))
        .collect::<Vec<_>>()
        .join(", ")
}

const fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}
