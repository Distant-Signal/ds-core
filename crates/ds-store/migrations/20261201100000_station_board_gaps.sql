SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Labelled LDBWS board gaps (DS-638). Expand-only.
--
-- station_samples.truncated_to: the numRows poller-ldbws actually used when
-- it retried a failed GetDepBoardWithDetails with a smaller request (10 ->
-- 5 -> 2 -> 1). NULL = a full board (every row written before this column,
-- and every row from a writer that does not know it). Set by
-- upsert_station_samples_on from StationSample.truncated_to on every write,
-- so a later full board clears it.
--
-- station_sample_failures: one row per station whose latest LDBWS fetch
-- failed, written by the ingest-writer from a station-sample-failures/1
-- snapshot. It is a separate table so a failure never touches
-- station_samples: the last good board and its polled_at stay as they were.
-- A failure counts as current only while last_failed_at > the sample's
-- polled_at (readers compare); record_sample_failure_on restarts the run
-- (first_failed_at, consecutive_failures = 1) when a good sample landed
-- since the previous failure, so no write is needed on success. At most one
-- row per sampled station (~560); no prune.
--
-- ADD COLUMN without a default is catalog-only; the new table is empty.
-- -------------------------------------------------------------------------
ALTER TABLE station_samples ADD COLUMN truncated_to SMALLINT;

CREATE TABLE station_sample_failures (
    crs                  CHAR(3)     PRIMARY KEY,
    first_failed_at      TIMESTAMPTZ NOT NULL,
    last_failed_at       TIMESTAMPTZ NOT NULL,
    consecutive_failures INTEGER     NOT NULL DEFAULT 1,
    last_reason          TEXT        NOT NULL
);
