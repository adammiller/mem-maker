-- M2: the preview cache catalog.
--
-- The files themselves live under the cache root, content-addressed by fingerprint; this table is
-- the bookkeeping that makes a hit synchronous (no stat of the cache tree) and eviction possible
-- (least recently used first).

CREATE TABLE preview (
    photo_id  INTEGER NOT NULL REFERENCES photo (id) ON DELETE CASCADE,
    size      TEXT    NOT NULL,
    path      TEXT    NOT NULL,
    bytes     INTEGER NOT NULL,
    source    TEXT    NOT NULL,
    last_used INTEGER NOT NULL,
    PRIMARY KEY (photo_id, size)
);

CREATE INDEX preview_last_used ON preview (last_used);
