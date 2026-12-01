# Labelled LDBWS board gaps

poller-ldbws used to hide two gaps: a station whose fetch failed was skipped
(its previous board stayed in `station_samples` and aged silently), and a
board fetched after a 503 with a smaller `numRows` (10, 5, 2, 1) was stored
as if complete. Both are now data (DS-638). Nothing here hides a board: the
last good sample is always kept and the gap is labelled next to it.

## Wire

- `common::StationSample.truncated_to: Option<u16>`: the `numRows` actually
  used when the poller fell back below its normal request. `None` (key
  absent) is a full board and what every older poller means. Same
  `station-samples/1` schema; serde `default` and `skip_serializing_if`, so
  old readers ignore it and old writers' rows read as full.
- `common::StationSampleFailure { crs, failed_at, reason }` with
  `reason: StationFetchFailure` (`network`, `timeout`, `rate_limited`,
  `upstream_error`, `other`; an unknown word reads as `other`). New schema
  `station-sample-failures/1` (`common::STATION_SAMPLE_FAILURES_SCHEMA`) on
  the same `ds:ingest:station-samples` stream, so no ACL change. The poller
  sends one per station it could not fetch instead of skipping silently.

## Storage

- `station_samples.truncated_to SMALLINT NULL`: written with every sample by
  `upsert_station_samples_on`; a later full board clears it.
- `station_sample_failures(crs, first_failed_at, last_failed_at,
  consecutive_failures, last_reason)`: one row per station, written only by
  `ds_store::samples::record_sample_failure_on` (writer role: SELECT, INSERT,
  UPDATE; api: SELECT). A failure never touches `station_samples`, so the
  last good `departures` and `polled_at` survive. A failure newer than the
  stored one extends the run; if a good sample landed since the previous
  failure the run restarts at 1. Older or repeated failures are no-ops.

## Reading

`ds_store::samples::station_board_gaps_on(conn, &[crs])` returns
`StationBoardGaps { crs, polled_at, truncated_to, failure }`. `failure` is
set only while `last_failed_at > polled_at` (or the station has no sample),
so a successful sample supersedes it with no success-side write. The api
reads the same two tables in its own queries with that rule. Staleness of
the board itself stays `now - polled_at`.

## Rollout order

ds-core (this) then ds-ingest (apply the new schema, write `truncated_to`),
ds-api (board fields), the frontend note, and poller-ldbws last (it starts
sending `truncated_to` and failures). Every step tolerates the others being
older: absent key or empty table means no gap is reported.
