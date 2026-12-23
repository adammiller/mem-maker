//! The local catalog: one SQLite file per library.
//!
//! Every stage after the index reads this and only this. The schema is versioned with
//! `PRAGMA user_version` so an app update migrates in place rather than forcing a rebuild of a
//! catalog that describes a year of photos.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use chrono::DateTime;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::model::{MediaKind, Photo, TimeSource};

/// Applied in order; each entry moves the database one version forward.
const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_previews.sql"),
];

/// One cached rendition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRow {
    pub photo_id: i64,
    pub size: String,
    pub path: String,
    pub bytes: u64,
    pub source: String,
    pub last_used: i64,
}

/// A directory the sync has visited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub path: String,
    pub parent: String,
    pub mtime: i64,
    pub last_full_check: i64,
}

/// What `picker index status` reports.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct IndexStats {
    pub photos: usize,
    pub missing: usize,
    pub screenshots: usize,
    pub screenshot_suspects: usize,
    pub folders: usize,
    pub without_instant: usize,
    pub by_kind: BTreeMap<String, usize>,
    pub by_time_source: BTreeMap<String, usize>,
    pub newest_indexed_at: Option<i64>,
}

/// The catalog.
pub struct Index {
    conn: Connection,
}

impl std::fmt::Debug for Index {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Index").finish_non_exhaustive()
    }
}

impl Index {
    /// Open (creating if necessary) the catalog at `path`, applying migrations.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening the index at {}", path.display()))?;
        Self::from_connection(conn)
    }

    /// An in-memory catalog, for tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(mut conn: Connection) -> Result<Self> {
        // WAL keeps a long sync from blocking a status read in another process. Failure is not
        // fatal (an in-memory database refuses it), so the result is deliberately ignored.
        let _ = conn.execute_batch("PRAGMA journal_mode=WAL;");
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// The schema version the database is at.
    pub fn version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    /// Look up a photo by its library-relative path.
    pub fn photo_at(&self, rel: &str) -> Result<Option<Photo>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM photo WHERE path = ?1"),
                params![rel],
                row_to_photo,
            )
            .optional()?)
    }

    /// One row by id.
    pub fn photo_by_id(&self, id: i64) -> Result<Option<Photo>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM photo WHERE id = ?1"),
                params![id],
                row_to_photo,
            )
            .optional()
            .context("reading a photo by id")
    }

    /// Rows sharing a fingerprint, used to recognise a moved or renamed file.
    pub fn photos_with_fingerprint(&self, fingerprint: &[u8; 16]) -> Result<Vec<Photo>> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM photo WHERE fingerprint = ?1 ORDER BY id"
        ))?;
        let rows = statement.query_map(params![&fingerprint[..]], row_to_photo)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Photos whose parent directory is `dir`.
    pub fn photos_in_dir(&self, dir: &str) -> Result<Vec<Photo>> {
        let mut statement = self
            .conn
            .prepare(&format!("SELECT {COLUMNS} FROM photo WHERE dir = ?1"))?;
        let rows = statement.query_map(params![dir], row_to_photo)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Insert a new photo, or update the row it already owns. Returns the row id.
    pub fn put(&mut self, photo: &Photo) -> Result<i64> {
        if photo.id == 0 {
            self.conn.execute(
                "INSERT INTO photo (
                    fingerprint, full_hash, path, dir, size, mtime, kind, captured_at_utc,
                    captured_local, utc_offset_min, time_source, width, height, orientation,
                    camera_make, camera_model, gps_lat, gps_lon, screenshot_suspect,
                    is_screenshot, indexed_at, missing_since
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                    ?17, ?18, ?19, ?20, ?21, ?22
                 )",
                params![
                    &photo.fingerprint[..],
                    photo.full_hash.as_ref().map(|hash| &hash[..]),
                    photo.path,
                    photo.dir,
                    i64::try_from(photo.size).unwrap_or(i64::MAX),
                    photo.mtime,
                    photo.kind.as_str(),
                    photo.captured_at_utc.map(|value| value.timestamp()),
                    photo.captured_local,
                    photo.utc_offset_min,
                    photo.time_source.as_str(),
                    photo.width,
                    photo.height,
                    photo.orientation,
                    photo.camera_make,
                    photo.camera_model,
                    photo.gps.map(|(lat, _)| lat),
                    photo.gps.map(|(_, lon)| lon),
                    photo.screenshot_suspect,
                    photo.is_screenshot,
                    photo.indexed_at,
                    photo.missing_since,
                ],
            )?;
            Ok(self.conn.last_insert_rowid())
        } else {
            self.conn.execute(
                "UPDATE photo SET
                    fingerprint = ?2, full_hash = ?3, path = ?4, dir = ?5, size = ?6, mtime = ?7,
                    kind = ?8, captured_at_utc = ?9, captured_local = ?10, utc_offset_min = ?11,
                    time_source = ?12, width = ?13, height = ?14, orientation = ?15,
                    camera_make = ?16, camera_model = ?17, gps_lat = ?18, gps_lon = ?19,
                    screenshot_suspect = ?20, is_screenshot = ?21, indexed_at = ?22,
                    missing_since = ?23
                 WHERE id = ?1",
                params![
                    photo.id,
                    &photo.fingerprint[..],
                    photo.full_hash.as_ref().map(|hash| &hash[..]),
                    photo.path,
                    photo.dir,
                    i64::try_from(photo.size).unwrap_or(i64::MAX),
                    photo.mtime,
                    photo.kind.as_str(),
                    photo.captured_at_utc.map(|value| value.timestamp()),
                    photo.captured_local,
                    photo.utc_offset_min,
                    photo.time_source.as_str(),
                    photo.width,
                    photo.height,
                    photo.orientation,
                    photo.camera_make,
                    photo.camera_model,
                    photo.gps.map(|(lat, _)| lat),
                    photo.gps.map(|(_, lon)| lon),
                    photo.screenshot_suspect,
                    photo.is_screenshot,
                    photo.indexed_at,
                    photo.missing_since,
                ],
            )?;
            Ok(photo.id)
        }
    }

    /// Mark a photo as gone. The row is kept so its history survives a reorganization.
    pub fn set_missing(&mut self, id: i64, when: Option<i64>) -> Result<()> {
        self.conn.execute(
            "UPDATE photo SET missing_since = ?2 WHERE id = ?1",
            params![id, when],
        )?;
        Ok(())
    }

    /// Clear the missing flag, for a file that came back.
    pub fn clear_missing(&mut self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE photo SET missing_since = NULL WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn folder(&self, path: &str) -> Result<Option<Folder>> {
        Ok(self
            .conn
            .query_row(
                "SELECT path, parent, mtime, last_full_check FROM folder WHERE path = ?1",
                params![path],
                row_to_folder,
            )
            .optional()?)
    }

    pub fn child_folders(&self, parent: &str) -> Result<Vec<Folder>> {
        let mut statement = self.conn.prepare(
            // `path <> ?1` matters: the root folder's parent is the root itself, and without this
            // guard a skipped root would re-list itself as its own child forever.
            "SELECT path, parent, mtime, last_full_check FROM folder \
             WHERE parent = ?1 AND path <> ?1 ORDER BY path",
        )?;
        let rows = statement.query_map(params![parent], row_to_folder)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn all_folders(&self) -> Result<Vec<Folder>> {
        let mut statement = self
            .conn
            .prepare("SELECT path, parent, mtime, last_full_check FROM folder ORDER BY path")?;
        let rows = statement.query_map([], row_to_folder)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn put_folder(&mut self, folder: &Folder) -> Result<()> {
        self.conn.execute(
            "INSERT INTO folder (path, parent, mtime, last_full_check) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET mtime = ?3, last_full_check = ?4, parent = ?2",
            params![
                folder.path,
                folder.parent,
                folder.mtime,
                folder.last_full_check
            ],
        )?;
        Ok(())
    }

    pub fn remove_folder(&mut self, path: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM folder WHERE path = ?1", params![path])?;
        Ok(())
    }

    /// Photos with a known instant inside `[start, end)`, oldest first.
    pub fn photos_between(
        &self,
        start: Option<i64>,
        end: Option<i64>,
        limit: Option<usize>,
    ) -> Result<Vec<Photo>> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM photo
             WHERE missing_since IS NULL
               AND captured_at_utc IS NOT NULL
               AND (?1 IS NULL OR captured_at_utc >= ?1)
               AND (?2 IS NULL OR captured_at_utc < ?2)
             ORDER BY captured_at_utc, id
             LIMIT ?3"
        ))?;
        // `LIMIT NULL` raises a datatype error in SQLite, so "no limit" is -1.
        let limit = limit.map_or(-1, |value| i64::try_from(value).unwrap_or(-1));
        let rows = statement
            .query_map(params![start, end, limit], row_to_photo)
            .context("listing photos in a date range")?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// A cached preview, if the catalog has one.
    pub fn preview(&self, photo_id: i64, size: &str) -> Result<Option<PreviewRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT photo_id, size, path, bytes, source, last_used
                 FROM preview WHERE photo_id = ?1 AND size = ?2",
                params![photo_id, size],
                row_to_preview,
            )
            .optional()?)
    }

    pub fn put_preview(
        &mut self,
        photo_id: i64,
        size: &str,
        path: &str,
        bytes: u64,
        source: &str,
        last_used: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO preview (photo_id, size, path, bytes, source, last_used)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(photo_id, size) DO UPDATE SET
                path = ?3, bytes = ?4, source = ?5, last_used = ?6",
            params![
                photo_id,
                size,
                path,
                i64::try_from(bytes).unwrap_or(i64::MAX),
                source,
                last_used
            ],
        )?;
        Ok(())
    }

    pub fn touch_preview(&mut self, photo_id: i64, size: &str, when: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE preview SET last_used = ?3 WHERE photo_id = ?1 AND size = ?2",
            params![photo_id, size, when],
        )?;
        Ok(())
    }

    pub fn delete_preview(&mut self, photo_id: i64, size: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM preview WHERE photo_id = ?1 AND size = ?2",
            params![photo_id, size],
        )?;
        Ok(())
    }

    /// Total size of the cache, in bytes.
    pub fn preview_bytes(&self) -> Result<u64> {
        let total: i64 =
            self.conn
                .query_row("SELECT COALESCE(SUM(bytes), 0) FROM preview", [], |row| {
                    row.get(0)
                })?;
        Ok(u64::try_from(total).unwrap_or(0))
    }

    /// Every cached rendition, least recently used first: the order eviction consumes.
    pub fn previews_by_last_used(&self) -> Result<Vec<PreviewRow>> {
        let mut statement = self.conn.prepare(
            "SELECT photo_id, size, path, bytes, source, last_used
             FROM preview ORDER BY last_used, photo_id",
        )?;
        let rows = statement.query_map([], row_to_preview)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_thumbhash(&mut self, photo_id: i64, hash: &[u8]) -> Result<()> {
        self.conn.execute(
            "UPDATE photo SET thumbhash = ?2 WHERE id = ?1",
            params![photo_id, hash],
        )?;
        Ok(())
    }

    pub fn thumbhash(&self, photo_id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT thumbhash FROM photo WHERE id = ?1",
                params![photo_id],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn stats(&self) -> Result<IndexStats> {
        let mut stats = IndexStats {
            photos: count(
                &self.conn,
                "SELECT COUNT(*) FROM photo WHERE missing_since IS NULL",
            )?,
            missing: count(
                &self.conn,
                "SELECT COUNT(*) FROM photo WHERE missing_since IS NOT NULL",
            )?,
            screenshots: count(
                &self.conn,
                "SELECT COUNT(*) FROM photo WHERE is_screenshot = 1",
            )?,
            screenshot_suspects: count(
                &self.conn,
                "SELECT COUNT(*) FROM photo WHERE screenshot_suspect = 1 AND is_screenshot = 0",
            )?,
            folders: count(&self.conn, "SELECT COUNT(*) FROM folder")?,
            without_instant: count(
                &self.conn,
                "SELECT COUNT(*) FROM photo WHERE captured_at_utc IS NULL AND captured_local IS NOT NULL",
            )?,
            newest_indexed_at: self.conn.query_row(
                "SELECT MAX(indexed_at) FROM photo",
                [],
                |row| row.get::<_, Option<i64>>(0),
            )?,
            ..IndexStats::default()
        };

        for (key, value) in grouped(&self.conn, "SELECT kind, COUNT(*) FROM photo GROUP BY kind")? {
            stats.by_kind.insert(key, value);
        }
        for (key, value) in grouped(
            &self.conn,
            "SELECT time_source, COUNT(*) FROM photo GROUP BY time_source",
        )? {
            stats.by_time_source.insert(key, value);
        }
        Ok(stats)
    }
}

fn count(conn: &Connection, sql: &str) -> Result<usize> {
    let value: i64 = conn.query_row(sql, [], |row| row.get(0))?;
    Ok(usize::try_from(value).unwrap_or(0))
}

fn grouped(conn: &Connection, sql: &str) -> Result<Vec<(String, usize)>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([], |row| {
        let key: String = row.get(0)?;
        let value: i64 = row.get(1)?;
        Ok((key, usize::try_from(value).unwrap_or(0)))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let version = usize::try_from(version).unwrap_or(0);
    if version > MIGRATIONS.len() {
        bail!(
            "the index was written by a newer build (schema {version}, this build knows {})",
            MIGRATIONS.len()
        );
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version) {
        let transaction = conn.transaction()?;
        transaction.execute_batch(sql)?;
        transaction.pragma_update(None, "user_version", (index + 1) as i64)?;
        transaction.commit()?;
    }
    Ok(())
}

const COLUMNS: &str = "id, fingerprint, full_hash, path, dir, size, mtime, kind, \
     captured_at_utc, captured_local, utc_offset_min, time_source, width, height, orientation, \
     camera_make, camera_model, gps_lat, gps_lon, screenshot_suspect, is_screenshot, indexed_at, \
     missing_since";

fn row_to_photo(row: &Row<'_>) -> rusqlite::Result<Photo> {
    let fingerprint: Vec<u8> = row.get(1)?;
    let mut bytes = [0_u8; 16];
    if fingerprint.len() == bytes.len() {
        bytes.copy_from_slice(&fingerprint);
    }
    let full_hash: Option<Vec<u8>> = row.get(2)?;
    let kind: String = row.get(7)?;
    let captured_at: Option<i64> = row.get(8)?;
    let time_source: String = row.get(11)?;
    let lat: Option<f64> = row.get(17)?;
    let lon: Option<f64> = row.get(18)?;
    let size: i64 = row.get(5)?;

    Ok(Photo {
        id: row.get(0)?,
        fingerprint: bytes,
        full_hash: full_hash.and_then(|value| <[u8; 32]>::try_from(value.as_slice()).ok()),
        path: row.get(3)?,
        dir: row.get(4)?,
        size: u64::try_from(size).unwrap_or(0),
        mtime: row.get(6)?,
        kind: MediaKind::parse(&kind).unwrap_or(MediaKind::Other),
        captured_at_utc: captured_at.and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
        captured_local: row.get(9)?,
        utc_offset_min: row.get(10)?,
        time_source: TimeSource::parse(&time_source).unwrap_or(TimeSource::Mtime),
        width: row.get(12)?,
        height: row.get(13)?,
        orientation: row.get(14)?,
        camera_make: row.get(15)?,
        camera_model: row.get(16)?,
        gps: lat.zip(lon),
        screenshot_suspect: row.get(19)?,
        is_screenshot: row.get(20)?,
        indexed_at: row.get(21)?,
        missing_since: row.get(22)?,
    })
}

fn row_to_preview(row: &Row<'_>) -> rusqlite::Result<PreviewRow> {
    let bytes: i64 = row.get(3)?;
    Ok(PreviewRow {
        photo_id: row.get(0)?,
        size: row.get(1)?,
        path: row.get(2)?,
        bytes: u64::try_from(bytes).unwrap_or(0),
        source: row.get(4)?,
        last_used: row.get(5)?,
    })
}

fn row_to_folder(row: &Row<'_>) -> rusqlite::Result<Folder> {
    Ok(Folder {
        path: row.get(0)?,
        parent: row.get(1)?,
        mtime: row.get(2)?,
        last_full_check: row.get(3)?,
    })
}
