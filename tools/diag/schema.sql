-- The statistics receiver's tables (tools/diag/worker.js): the record as sent, its day and
-- format version; nothing about who sent it or when within the day.
CREATE TABLE IF NOT EXISTS shots (id INTEGER PRIMARY KEY, day TEXT NOT NULL, v INTEGER NOT NULL, record TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS runs (run TEXT PRIMARY KEY, day TEXT NOT NULL, v INTEGER NOT NULL, record TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS shots_day ON shots (day);
CREATE INDEX IF NOT EXISTS runs_day ON runs (day);
-- The released builds' files, by their SHA-256: whose records are taken. A version has a row for each
-- file it is released as, entered before it is published.
CREATE TABLE IF NOT EXISTS builds (sha256 TEXT PRIMARY KEY, version TEXT NOT NULL, file TEXT NOT NULL);
