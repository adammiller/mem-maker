-- M1: the local catalog.
--
-- Every later stage reads this and only this, so the shape here is what the pipeline is built on.
-- `captured_at_utc` is epoch seconds because bucketing compares instants; `captured_local` keeps the
-- wall clock for the files whose EXIF carries no offset, which is a different fact from "we know the
-- instant" and must not be silently conflated.

CREATE TABLE folder (
    path            TEXT PRIMARY KEY,
    parent          TEXT,
    mtime           INTEGER NOT NULL,
    last_full_check INTEGER NOT NULL
);

CREATE INDEX folder_parent ON folder (parent);

CREATE TABLE photo (
    id                 INTEGER PRIMARY KEY,
    fingerprint        BLOB    NOT NULL,
    full_hash          BLOB,
    path               TEXT    NOT NULL UNIQUE,
    dir                TEXT    NOT NULL,
    size               INTEGER NOT NULL,
    mtime              INTEGER NOT NULL,
    kind               TEXT    NOT NULL,
    captured_at_utc    INTEGER,
    captured_local     TEXT,
    utc_offset_min     INTEGER,
    time_source        TEXT    NOT NULL,
    width              INTEGER NOT NULL DEFAULT 0,
    height             INTEGER NOT NULL DEFAULT 0,
    orientation        INTEGER NOT NULL DEFAULT 1,
    camera_make        TEXT,
    camera_model       TEXT,
    gps_lat            REAL,
    gps_lon            REAL,
    screenshot_suspect INTEGER NOT NULL DEFAULT 0,
    is_screenshot      INTEGER NOT NULL DEFAULT 0,
    thumbhash          BLOB,
    indexed_at         INTEGER NOT NULL,
    missing_since      INTEGER
);

CREATE INDEX photo_dir ON photo (dir);
CREATE INDEX photo_fingerprint ON photo (fingerprint);
