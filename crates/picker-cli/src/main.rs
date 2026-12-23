//! `picker`, the command line front end.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use picker_core::{Index, LocalFs, SyncOpts, SyncOutcome, default_index_path, sync};
use picker_decode::decode::DecoderChain;
use picker_decode::{PreviewCache, PreviewSize, Priority, WarmingQueue};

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
    /// Fill the preview cache.
    Previews {
        #[command(subcommand)]
        command: PreviewsCommand,
    },
}

#[derive(Subcommand)]
enum PreviewsCommand {
    /// Produce the cached previews a review screen would need.
    Warm {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        index: Option<PathBuf>,
        /// Where previews are cached. Defaults to a `cache` directory beside the index.
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Only photos captured on or after this date, YYYY-MM-DD.
        #[arg(long)]
        from: Option<String>,
        /// Only photos captured before this date, YYYY-MM-DD.
        #[arg(long)]
        to: Option<String>,
        /// Which rendition to produce: grid or working, or both, repeated.
        #[arg(long = "size", default_value = "grid")]
        sizes: Vec<String>,
        /// Stop after this many photos.
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, default_value_t = 8)]
        workers: usize,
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
        Command::Previews { command } => match command {
            PreviewsCommand::Warm {
                root,
                index,
                cache,
                from,
                to,
                sizes,
                limit,
                workers,
            } => warm_command(&WarmArgs {
                root: &root,
                index,
                cache,
                from,
                to,
                sizes: &sizes,
                limit,
                workers,
            }),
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

/// The arguments to `previews warm`, grouped so the signature stays readable.
struct WarmArgs<'a> {
    root: &'a Path,
    index: Option<PathBuf>,
    cache: Option<PathBuf>,
    from: Option<String>,
    to: Option<String>,
    sizes: &'a [String],
    limit: Option<usize>,
    workers: usize,
}

fn warm_command(args: &WarmArgs<'_>) -> Result<()> {
    let WarmArgs {
        root,
        index: override_index,
        cache: override_cache,
        from,
        to,
        sizes,
        limit,
        workers,
    } = args;
    let root = *root;
    let limit = *limit;
    let workers = *workers;
    if !root.is_dir() {
        bail!(
            "{} is not a directory; is the photo share mounted?",
            root.display()
        );
    }
    let index_path = index_path(root, override_index.clone());
    if !index_path.exists() {
        bail!(
            "no index at {}; run `picker index sync --root {}` first",
            index_path.display(),
            root.display()
        );
    }
    let cache_root = override_cache.clone().unwrap_or_else(|| {
        index_path
            .parent()
            .map_or_else(|| PathBuf::from("cache"), |parent| parent.join("cache"))
    });

    let mut wanted = Vec::new();
    for size in *sizes {
        let size = PreviewSize::parse(size)
            .with_context(|| format!("unknown preview size {size:?} (grid or working)"))?;
        if !wanted.contains(&size) {
            wanted.push(size);
        }
    }

    let start = boundary(from.as_deref())?.map(|naive| naive.and_utc().timestamp());
    let end = boundary(to.as_deref())?.map(|naive| naive.and_utc().timestamp());

    let photos = Index::open(&index_path)?.photos_between(start, end, limit)?;
    if photos.is_empty() {
        println!("no photos in that range; run `picker index sync` first");
        return Ok(());
    }

    let queue = Mutex::new(WarmingQueue::new());
    {
        let mut queue = queue.lock().expect("queue");
        for photo in &photos {
            for size in &wanted {
                queue.push(photo.id, *size, Priority::Warm);
            }
        }
    }

    let cache = PreviewCache::new(&cache_root);
    let done = AtomicUsize::new(0);
    let failures: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let now = chrono::Utc::now().timestamp();
    let started = Instant::now();

    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, photos.len().max(1)) {
            let queue = &queue;
            let done = &done;
            let failures = &failures;
            let cache = &cache;
            let index_path = &index_path;
            scope.spawn(move || {
                // Each worker opens its own connection: SQLite serialises writes, and WAL lets the
                // reads proceed meanwhile.
                let mut index = match Index::open(index_path) {
                    Ok(index) => index,
                    Err(error) => {
                        failures
                            .lock()
                            .expect("failures")
                            .push(format!("{error:#}"));
                        return;
                    }
                };
                let source = LocalFs::new(root);
                let chain = DecoderChain::standard();
                loop {
                    let job = queue.lock().expect("queue").pop();
                    let Some(job) = job else {
                        break;
                    };
                    let photo = match index.photo_by_id(job.photo_id) {
                        Ok(Some(photo)) => photo,
                        _ => continue,
                    };
                    match cache.ensure(&source, &mut index, &photo, job.size, &chain, now) {
                        Ok(_) => {
                            done.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(error) => failures.lock().expect("failures").push(format!(
                            "{} ({}): {error:#}",
                            photo.path,
                            job.size.as_str()
                        )),
                    }
                }
            });
        }
    });

    let produced = done.load(Ordering::Relaxed);
    let failed = failures.into_inner().expect("failures");
    println!(
        "{produced} preview{} for {} photo{} in {:.1}s",
        plural(produced),
        photos.len(),
        plural(photos.len()),
        started.elapsed().as_secs_f64()
    );
    for failure in failed.iter().take(10) {
        println!("  {failure}");
    }
    if failed.len() > 10 {
        println!("  ... and {} more", failed.len() - 10);
    }
    println!("cache {}", cache_root.display());
    Ok(())
}

fn boundary(value: Option<&str>) -> Result<Option<chrono::NaiveDateTime>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let date = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .with_context(|| format!("{value:?} is not a date; use YYYY-MM-DD"))?;
    Ok(Some(date.and_hms_opt(0, 0, 0).context("midnight")?))
}

const fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}
