# Changelog

## v0.26.0 (2026-12-30)

- Hold the trains of every journey version, not only the current legs' (#210)
- Add a place for when a session's user last authenticated (#212)
- Add a record of what each train of a journey really did (#211)

The schema for keeping a journey's earlier versions with what their trains did, and for when a session's user last authenticated. Users see no change until services use it.

**Migrations** (7, all additive):

- `20261230170000_journey_revision_legs_train_index.sql` and `20261230170030_journey_revision_legs_trains_id_index.sql`: two indexes on `journey_revision_legs`, built `CONCURRENTLY`.
- `20261230170100_journey_version_trains.sql`: the view `journey_version_trains`, each train and its own date in the current or any earlier version of a journey. It names no user or journey and gives no count.
- `20261230180000_sessions_authenticated_at.sql`: `sessions.authenticated_at`, from the ID token's `auth_time`. NULL means not known and must count as not recent. There is no backfill.
- `20261230190000_journey_train_records.sql`: the table `journey_train_records`, what each train of a journey really did. It is deleted with the journey, and refuses station boards as a source.
- `20261230190100_journey_revision_legs_window.sql`: a leg's time window on `journey_revision_legs` (`depart_after`, `depart_before`, `arrive_after`, `arrive_before`). NULL on existing versions means not recorded.
- `20261230190200_tracked_stop_targets_earlier_versions.sql`: `ingest_tracked_stop_targets` and `ingest_tracked_stop_arrival_targets` also list the stops of an earlier version while its record is `following`. Their new last column, `current_journey`, is false for those. They list what they did before until the api writes records.

**Grants** (the roles Job applies them):

- `journey_version_trains`: SELECT for `aggregator` and `writer`, and no other service role.
- `journey_train_records`: SELECT, INSERT, UPDATE and DELETE for `api`, and no other service role.
- The new columns and the two polling views need none: `api` has both tables whole, and `ldbws_ro` keeps SELECT on the views.

**API** (breaking, hence a minor release): `TrackedStopTarget` and `TrackedStopArrivalTarget` gain a field, `current_journey`, and their readers list the stops of current journeys first.

**Behaviour**: `prune_train_history_reporting_forced` and the functions built on it keep the Irish board history of every version's trains, tracked or not, up to the same hard bound.

**Consumers**:

- **`ds-migrate` v0.26.0 must run, and the grants be applied, before any service built on this core.** Services on an older core keep working against the migrated database.
- **ds-pollers** (`poller-ldbws`) moves its tag and keeps current journeys first wherever it sorts the targets again.
- **ds-api must not write `journey_train_records` before that `poller-ldbws` is live.** The poller has a request limit per cycle, and the older one would let trains people have left compete equally with trains they are on.
- **ds-workers** (`aggregator`) needs code to hold these trains. **ds-ingest** (`ingest-writer`) gets the Irish prune with its tag alone.
- **Rolling back** either of those two deletes the data they held past its ordinary window, for good. Fix forward instead.
- **ds-deploy** pins `ds-migrate` v0.26.0 and `core-version`, and vendors the new access files, first.
- **Timing**: five of the files give up after 5 seconds if a table they change is locked. Each can simply be run again.
- **The website** needs nothing: `site-credits.json` is the same.

**No Redis ACL change.**

## v0.25.0 (2026-12-30)

- Fill a train's route into journey legs before subscriptions (#193)
- Add the South Western main line's missing stations (#194)
- Add Southern's missing Sussex and Surrey stations (#195)
- Add the missing stations south of Manchester (#196)
- Correct the station order on four lines (#201)
- Give tram and Tube board times right on the days the clocks change (#198)
- Add the South West Main Line's stopping stations (#202)
- Add missing Lancashire and Merseyside stations (#197)
- Add missing Yorkshire and north-east stations (#199)
- Add missing Midlands, Cheshire and Suffolk stations (#200)
- Regenerate the pass-through stations for the new lines (#204)
- Keep operator-wide notices that name the operator (#206)
- Read a custom line's operators as the catalogue's codes (#207)
- Say that an open Darwin service may have finished (#208)

79 open stations that were on no line now are, on 16 new lines and 12 existing ones. The catalogue goes from 255 lines to 271. No line is removed and no line id changes, so everything saved against a line still resolves.

**New lines**: `greater-anglia-ipswich-peterborough`, `gwr-gloucester-worcester`, `lnwr-birmingham-liverpool`, `northern-brigg-line`, `northern-crewe-manchester`, `northern-ellesmere-port-helsby`, `northern-hull-york`, `northern-liverpool-newton-manchester`, `northern-newcastle-chathill`, `northern-sheffield-doncaster`, `northern-sheffield-york`, `northern-stalybridge-bolton-wigan`, `northern-stoke-manchester`, `northern-styal-line`, `southern-wivelsfield-lewes`, `swr-eastleigh-fareham`.

**Renamed**, as they now go further: `northern-erewash-valley` (to Sheffield), `northern-liverpool-st-helens-wigan` (to Preston), `southern-metro-sutton` (to Epsom).

**API** (breaking, hence a minor release): `ds_store::trains::fill_route_into_subscribers` takes a `&mut PgConnection` instead of any executor. It now fills a train's journey legs before its subscriptions, so it can no longer deadlock with deleting a journey.

**Behaviour**:

- **Incidents** match the new lines and stations. The pass-through file is regenerated, so an incident between two places also reaches more of the lines whose trains pass there.
- **Notices about a whole operator** stay on all of its lines when they use its name (#206). Eleven names are also a line's keyword: LNER, Elizabeth line, Crossrail, Lumo, c2c, Grand Central, Heathrow Express, Hull Trains, Island Line, Gatwick Express and Stansted Express. Naming one used to leave the notice on that line alone. The lines that gain it show Minor Delays at most.
- **Custom lines saved with an operator's own code** are read with the catalogue's code (#207). London Northwestern Railway (`LN`) and West Midlands Railway (`WM`) are `LM` there, so these lines now get their notices, trains and delay figures.
- **Notifications**: the first deploy may send a one-off burst, for notices already running that now reach more lines.
- **Delay figures** change on the day `schedule-reference` first publishes with this catalogue: trains move from the nearest line they touched to their own. The largest moves are off the Buxton, Clitheroe, Alton, Northumberland, Selby, Golden Valley and Euston - Crewe lines. Figures already stored are not recalculated.
- **Tram and Tube boards** show the right times on the days the clocks change, next on 28 March 2027.

**Consumers**, all of which build the catalogue in and so need a new build to see it:

- **ds-workers** needs a code change with the bump: `&mut tx` instead of `&mut *tx` in `crates/notifier/src/queries.rs`.
- **ds-api**, **ds-ingest** and **ds-pollers** move their tag. In ds-api it reaches the api and `schedule-reference`, which are pinned separately.
- **ds-deploy** pins `ds-migrate` v0.25.0 and `core-version` first. The access files are the same.
- **The website** needs nothing: `site-credits.json` is the same.
- **Deploy order**: any is safe. `ds-migrate` goes first, as every image's core must be at most its version. A new line has no trains or delay figures until `schedule-reference` runs this core and then publishes a delivery: restarting it does not publish the last one again.
- **Live status and the archive agree** only once ds-api, ds-ingest, ds-pollers and ds-workers are all on v0.25.0. Until then the same notice can be on different lines in each: ds-workers sets the live status, ds-pollers (`poller-incidents`) stores the archive's lines, ds-ingest recalculates past ones, and ds-api reads custom lines and lists the catalogue.
- **After the deploy**, run ds-ingest's `writer-maintenance backfill-incident-lines` once, from the new image. It gives past incidents the new lines; current ones get them on the next poll.
- **Schema gate**: a service still on v0.22.9 or older also takes up v0.22.10's migrations, so run `ds-migrate` v0.22.10 or later before deploying it on this core.

**No migration. No grants change. No Redis ACL change.**

## v0.24.0 (2026-12-26)

- Pin how a stream entry's time is read and written (#190)
- Move ingest-stream from chrono to ds-time (#191)

`ingest-stream` is the third shared crate to leave chrono. The stream entries on the wire do not change.

**API** (breaking, hence a minor release): every `produced_at` and start-up cursor is a `ds_time::Instant` (`common::time::Instant`) instead of `chrono::DateTime<Utc>`:

- `Envelope::produced_at`, `Envelope::new` and `from_raw`.
- `split_snapshot`, `split_snapshot_capped`, `format_produced_at` and `parse_produced_at`.
- `Snapshot::add` and `add_capped`, `SnapshotStream::publish`.
- `cursor`, `SnapshotProducer::cursor`, `SnapshotStream::last_produced_at` and `last_produced_at`.

`stream_cursor` still gives `common::ingest::CursorSource` chrono's time, until `common` moves.

**Behaviour**: a leap second in a `produced_at` reads as the second before it, not the one after, and a time from 22:00:01Z on 30 December 9999 is refused, so the writer would dead-letter such an entry. No producer writes either: each `produced_at` is a service's own clock.

**Consumers**:

- **ds-ingest** needs a code change with the bump, in `ingest-writer`, `darwin-relay` and `full-coverage-consumer`.
- **ds-pollers** needs one in the seven pollers that write a stream: `poller-tfl`, `poller-tocs`, `poller-ldbws`, `poller-transit-schedule`, `poller-nir-stations`, `poller-irish-rail-live` and `poller-irish-rail-gtfs`.
- **ds-api** and **ds-workers** do not use the crate: only their tag moves.
- **Deploy order**: any. A producer and the writer read each other's entries whichever moves first, and the same on a rollback.
- **Schema gate**: a service still on v0.22.9 or older also takes up v0.22.10's migrations, so run `ds-migrate` v0.22.10 or later before deploying it on this core.

**No migration. No grants change. No Redis ACL change.**

## v0.23.0 (2026-12-25)

- Move trust-schema and ds-lines from chrono to ds-time (#188)

`trust-schema` and `ds-lines` are the first shared crates to leave chrono. Stored dedup keys do not change.

**API** (breaking, hence a minor release):

- `trust_schema::dedup::event_date` and `dedup_key` take and return `ds_time::Day` instead of `chrono::NaiveDate`.
- `ds_lines::embedded_on` and `parse_lines_on` take a `Day`. `ds_lines` still re-exports `catalogue_date`, `open_on` and `next_opening` with chrono's dates, until `common` moves.

**Behaviour**: a TRUST date past the end of `ds_time`'s range (the last days of 9999) now falls back to the rail day, like any other unusable date, and a backlog row with a service date past 9999 is an error in the replay. Neither is a real date.

**Consumers**:

- **ds-ingest** needs a code change with the bump, in `trust-consumer` and `trust-backlog-consumer`. Both build the same keys before and after it, so they can deploy in either order.
- **ds-api**, **ds-pollers** and **ds-workers** need no code change, and none of them has to move for this release.
- **Schema gate**: a service still on v0.22.9 or older also takes up v0.22.10's migrations, so run `ds-migrate` v0.22.10 or later before deploying it on this core.

**No migration. No grants change. No Redis ACL change.**

## v0.22.10 (2026-12-25)

- Add the call a leg was picked for to journey_legs (#184)
- Lock the checksums of the picked call migrations (#186)

Two nullable columns on `journey_legs`, `booked_departure` and `booked_arrival`: the timetabled times of the calls a train leg was picked for, on a train that calls twice at one of its stations. They identify a call and are never live times. NULL means not recorded, and there is no backfill. A CHECK keeps the arrival from being before the departure. No crate code reads or writes them yet, and nothing changes for users.

**Consumers**:

- **ds-api** and **ds-workers** (notifier) bump their ds-core tag for the changes that write and clear the columns. No other service needs to move.
- **Schema gate**: any service built on this core requires the new migrations, so run `ds-migrate` v0.22.10 before deploying one. Services on an older core keep working against the migrated database.
- **Timing**: run the migration away from :12 and :42 past the hour, and from 03:00Z. The first file takes a short exclusive lock on `journey_legs` and gives up after 5 seconds.
- **Do not roll ds-migrate back** to remove the columns: a service built before them ignores them.

**Migrations** (2, expand-only): `20261224200000_journey_legs_booked_call.sql` (two columns and a `NOT VALID` CHECK), `20261224200100_journey_legs_booked_call_validate.sql` (validates it)

**No grants change. No Redis ACL change.**

## v0.22.9 (2026-12-24)

- Read far dates in ds-time without refusing them (#180)
- Count progress beats in the Redis startup wait test (#182)
- Reopen a Darwin service when a newer schedule arrives (#183)

One behaviour fix: Darwin can close a service and then run it after all, and `ds_store::darwin` kept such a service closed for good. A schedule message newer than every message stored for the run now reopens it, unless it deletes the service. An old deactivation replayed no longer closes a service again. Services already closed stay closed until a newer schedule message arrives for them.

Also included: `ds_time::Clamped`, an additive type nothing uses yet, and a less timing-sensitive Redis test.

**Consumers**:

- **ds-ingest** (`ingest-writer`) applies the Darwin batches, so it bumps its ds-core tag to get the fix. Deploy it before or with the ds-api build that keeps late trains on the station board, which reads `deactivated`.
- **Schema gate**: the schema is v0.22.8's. A service moving from an older core needs `ds-migrate` v0.22.8 or later to have run first.
- No other service needs to move.

**No migration. No grants change. No Redis ACL change.**

## v0.22.8 (2026-12-24)

- Compare chrono with jiff, and move log timestamps to jiff (#173)
- Move common::zone and the log timestamps to jiff 1 (#174)
- Remove the rsa advisory ignore, renew chrono's (#171)
- Update rustix to 1.1.6 (#175)
- Check unsound and unmaintained advisories on all dependencies (#178)
- Drop INVALID indexes before every migration retry (#177)
- Add ds-time, the date and time types over jiff (#176)
- Add the Darwin-derived station sample and its indexes (#172)

Two new indexes on `darwin_calls`, a shared Darwin-derived station sample (`ds_store::darwin_samples`; nothing changes for users), and a migration runner fix: a `CREATE INDEX CONCURRENTLY` that timed out on a lock could be recorded as applied with its index INVALID. The runner now drops INVALID indexes before every attempt, and a run whose drop fails does not migrate.

Also included: `common::zone` and the log timestamps on jiff 1.x, the new `ds-time` crate (date and time types over jiff), rustix 1.1.6, and cargo deny now checking unsound and unmaintained advisories on all dependencies.

**Consumers**:

- **Schema gate**: any service built on this core requires the new migrations, so run `ds-migrate` v0.22.8 before deploying one.
- **After deploy**, check `indisvalid` on both indexes: `SELECT indexrelid::regclass, indisvalid FROM pg_index WHERE indexrelid::regclass::text LIKE 'darwin_calls_tiploc%';`
- **Timing**: deploy away from :12 and :42 past the hour, and from 03:00.

**Migrations** (2, expand-only, `CONCURRENTLY`): `20261224120000_darwin_calls_station_index.sql`, `20261224120100_darwin_calls_terminating_index.sql`

**No grants change. No Redis ACL change.**

## v0.22.7 (2026-12-24)

- Rename station code GLT to THN (Thornton) (#169)

The line catalogue and reference data only: Glenrothes with Thornton is now Thornton (GLT to THN), and incident text using the old name still resolves.

**Consumers**: every service that embeds the catalogue bumps its ds-core tag. ds-pollers (`poller-ldbws`) stops the failing GLT calls; ds-api (`schedule-reference`) restores the Levenmouth line's full-coverage stats. Do not delete the old `stations` GLT row until poller-incidents, aggregator, api and the ds-ingest writer maintenance all run this catalogue.

**No migration. No grants change. No Redis ACL change.**

## v0.22.6 (2026-12-18)

- Flag pinned subscriptions in the tracked-trains view; let trust_consumer set raw_body (#167)

(a) Expand-only `pinned` column on `ingest_active_tracked_trains` (true when a journey leg is bound to the subscription; no user id). (b) `trust_consumer` gets column-level SELECT (trains_id, dedup_key, raw_body) and UPDATE (raw_body) on `train_movement_events`; ds-deploy must apply these grants (the postgres-roles-setup hook) BEFORE the ds-ingest image that needs them, because that image's schema gate checks them. (c) `reject_row` empties `raw_body` when a `train_event_outbox` row is rejected and the data-error log line no longer carries it: a ds-store behaviour change whose consumers are the ingest-writer (ds-ingest) and the api's legacy outbox loop (ds-api, only with legacy API_BACKGROUND_LOOPS); the scrub is a no-op for non-object events.

**Migrations** (1): `20261217120000_ingest_tracked_trains_pinned.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.22.5 (2026-12-17)

A patch (DS-947): a Rust behaviour change in `ds-store`'s incident snapshot handling only, no API break (one additive pub constant, `ds_store::incidents::removal::EMPTY_FEED_FRESH_SECS`). **No migration, no grants change, no Redis ACL change**; `tests/migration_checksums.lock` is untouched.

- Keep the incidents marker moving on an empty feed for two hours only (#163): the `incidents` row of `ingest_freshness` is bounded on a complete empty snapshot. A complete EMPTY incidents snapshot now moves the marker only while the last complete non-empty snapshot is at most 2 h old (`EMPTY_FEED_FRESH_SECS`, 7200 s); after that the marker stops, so a feed that has stayed empty for hours reads as stale instead of fresh. A snapshot that lists incidents moves the marker as before, whatever the removal verdict. The docs spell out the empty-feed alert timeline.

**Consumers**: ds-pollers (`poller-incidents`' sink) bumps its ds-core tag to use it. Services that do not call the incident snapshot path see no behaviour change.

**No migration. No grants change. No Redis ACL change.**

## v0.22.4 (2026-12-16)

A patch (DS-946): a grants change and one additive Rust module (`common::trust_feed`, a new pub constant, not a breaking API change). No migration, no Redis ACL change, no roles setup change; `tests/migration_checksums.lock` is untouched.

- Grant trust_consumer a pinned write on ingest_freshness (#164): `ingest_freshness` gains `trust_consumer: SIU` (SELECT, INSERT, UPDATE; no DELETE grant) and a writes-only row policy pinning the role to `source = 'trust-movements'`, so a compromised consumer cannot touch any other feed's row. `common::trust_feed::FRESHNESS_SOURCE` (`"trust-movements"`) names the source for the producer and the reader. This is the first step of the Train movements freshness plan: the trust-consumer will record the time the relay published the newest movement it applied, and the api will show it.
- Bump serde and serde_json in the lockfile for cargo deny (#161)
- Run cargo deny weekly on main (#162): CI only.

**Consumers**: ds-ingest (`trust-consumer` writes the row, using `FRESHNESS_SOURCE`) and ds-api (reads the freshness row) bump their ds-core tag when they use it. The write fails with a permission or row-policy error until the grants below are applied, so ds-deploy must deploy the new grants before the ds-ingest image that writes.

**Grants**: `db-grants.yaml` and `postgres-grants.sql` change (the roles Job applies them): `trust_consumer` SELECT, INSERT and UPDATE on `ingest_freshness`, with the row policy `source = 'trust-movements'` on its writes. **No migration. No Redis ACL change.**

## v0.22.3 (2026-12-04)

A patch (DS-638): a Rust behaviour change only, no API break, no migration, no grants or Redis ACL change; `tests/migration_checksums.lock` is untouched.

- Index crs_aliases in the schedule match line index (#159): `ds_store::sweeps::schedule_matching::crs_to_line_ids` now also maps each line's `crs_aliases` keys (the timetable CRS) to the line, when the alias target is a station on the line, as line membership does. An untargeted pin at a platform-group member CRS (for example PDX, an alias of PAD) is therefore schedule-matched instead of staying pending until the TRUST paths resolve it. EBF, SDI and SPX have no alias on any line and are unchanged. The same PR updates the yanked pin-project-lite in Cargo.lock.

**Consumers**: ds-api (synchronous match at pin creation) and ds-ingest (`ingest-writer`'s periodic sweep) pick this up by bumping their ds-core tag; ds-workers does not use the index.

## v0.22.2 (2026-12-01)

A patch (DS-638): one expand-only migration (a SQL function) and a grant of EXECUTE on it, no Rust API change, no Redis ACL change.

- Truncate the emptied schedule publish key tables after a final chunk (#157): a publish stages hundreds of millions of keys in the two UNLOGGED `*_publish_keys` tables and deletes them again, and DELETE never shrinks a btree, so on 2026-12-01 the `*_publish_keys_probe` indexes grew the database by 3.2 GB while the tables held 0 rows. The new SECURITY DEFINER function `reclaim_publish_keys(text)` takes ACCESS EXCLUSIVE with NOWAIT and truncates the table only if no key of any publish is left (it returns false and touches nothing when a publish chunk holds the table or keys remain). `ds_store::schedule::publish` calls it in its own short transaction after each final chunk commits, best effort (a failure, such as the function not being migrated yet, only logs a warning). The one-off space already held by the two index files is not returned by this: truncate or REINDEX them once.

**Consumers**: schedule-reference (ds-api) picks the behaviour up when ds-api bumps its ds-core tag; it works against a database that has not run the migration yet (warning only), and reclaims once `ds-migrate` v0.22.2 and the grants have been applied.

**Migrations** (1, expand-only): `20261201150000_reclaim_publish_keys_function.sql`.

**Grants**: `db-grants.yaml` and `postgres-grants.sql` change (the roles Job applies them): `reclaim_publish_keys(text)` EXECUTE for `schedule_reference`. No TRUNCATE privilege is granted to any role.

## v0.22.1 (2026-12-01)

A patch: the migration runner retries a lock timeout (DS-638). No migration, grants or Redis ACL change, no Rust API change; `tests/migration_checksums.lock` is untouched and v0.22.0's migrations are byte-identical.

- Retry the migration run when a migration hits a lock timeout (#154): a migration's `SET LOCAL lock_timeout` fails its DDL with SQLSTATE 55P03 when the table's lock cannot be had in time, which happens on a loaded node (Deploy 42a's migrate hook failed once that way and succeeded on the next helm retry). `ds_store::migrate::run` (so `ds-migrate run` and the api's startup migration) now retries the whole run, up to 8 attempts with a jittered 3s to 20s backoff (about 84s of sleeping in all), logging each retry at WARN with the migration version. Only 55P03 is retried: a checksum mismatch or any other error fails at once, and the last error is returned unchanged. `MIGRATION_LOCK_RETRY_ATTEMPTS` overrides the attempts (1 turns it off). A failed migration's transaction rolls back and sqlx records nothing, so a rerun is safe.
- Drop the stale zip 8 osv ignores (#155)

**Consumers**: nothing to change. This release exists so the ds-deploy `ds-migrate` pin can take the retry before v0.22.0's `20261201100000` (an `ALTER TABLE station_samples` under a 5s `lock_timeout`) runs; services may stay on their v0.22.0 labels.

## v0.22.0 (2026-12-01)

A minor: two expand-only migrations (DS-638) and a breaking Rust API change on 0.x, because `common::StationSample` gained the pub field `truncated_to` and the struct is not `non_exhaustive`, so a struct literal of it without the field no longer compiles. #152's additions are not breaking: the existing publish functions keep their signatures, `PublishOptions` is `non_exhaustive` and off by default. Grants change: a new table `station_sample_failures`, read by the api and written by the ingest writer, and a new table `schedule_publish_digests` for schedule-reference. The Redis ACL is unchanged.

- Add labelled LDBWS board gaps (truncated_to, station_sample_failures) (#151): `StationSample.truncated_to: Option<u16>` (the number of rows LDBWS cut the board to; absent on the wire reads as `None`), `common::StationFetchFailure`, `common::StationSampleFailure` with the schema `station-sample-failures/1` (`STATION_SAMPLE_FAILURES_SCHEMA`), `ds_store::samples::record_sample_failure(_on)` and `station_board_gaps_on`. See docs/station-board-gaps.md.
- Add per-date publish digests (skip unchanged dates, off by default) (#152): the `schedule_publish_digests` table and `ds_store::schedule::digests` (`DateDigester`, `digest_rows`, `load_digests`, `store_digest`, `clear_digest(s)`, `prune_digests_before`), the `*_publish_part_with_digests` and `finish_*_without_rows_with_digests` functions returning `PublishPartResult`, the `publish_date` driver with `PublishOptions` (`non_exhaustive`, `skip_unchanged_dates` false by default) and `store_schedule_publish_dates_total{product,outcome}`. With the option off the digest table is never read or written. Any writer other than the publisher that changes a published date's rows must call `clear_digest`.

**Consumers**: every `StationSample {` literal must add `truncated_to: None` when it bumps to this release. Known sites: ds-pollers `crates/poller-ldbws/src/main.rs` (about line 829) and `sink.rs` (about 184); ds-ingest `crates/ingest-writer/tests/snapshot_handlers.rs` (about 162); ds-api `src/data/queries.rs` (about 2628 and 2666), `routes/departures.rs` (about 214), `routes/station_stats.rs` (about 80) and test literals; ds-workers `crates/notifier/src/queries.rs` (about 1778), `crates/aggregator/src/queries.rs` (about 192) and tests (`aggregation.rs`, about 16 literals, and `dedup.rs`). Ordering: this release, then the ds-deploy `ds-migrate` pin (the migrations must run before any service reads or writes the new column or table), then the ds-ingest `ingest-writer` bump (it registers the `station-sample-failures/1` schema and handler, and must deploy before poller-ldbws sends it, or the entries dead-letter as an unknown schema), then ds-api (reads `truncated_to` and the failures table and exposes additive fields), the frontend, ds-workers, and poller-ldbws last. #152 has no consumer change: schedule-reference (ds-api) opts in later with `skip_unchanged_dates`, after the migrate pin.

**Migrations** (2, both expand-only, so no contract header): `20261201100000_station_board_gaps.sql`, which adds the nullable `station_samples.truncated_to` (SMALLINT) and creates `station_sample_failures` (`crs` CHAR(3) primary key, `first_failed_at`, `last_failed_at`, `consecutive_failures`, `last_reason`); and `20261201120000_schedule_publish_digests.sql`, which creates `schedule_publish_digests` (`product`, `service_date`, a 32-byte `digest`, `publish_id`, `published_at`). The production database is still on `ds-migrate` v0.19.0, so v0.20.0's, v0.20.1's and these migrations all arrive with the next migrate pin.

**Grants**: `db-grants.yaml` and `postgres-grants.sql` change (the roles Job applies them): `station_sample_failures` (ingest) is read by `api` and read, inserted and updated by `writer`; `schedule_publish_digests` (internal) gets select, insert, update and delete for `schedule_reference`. No existing grant changes; `station_samples` keeps its grants, which cover the new column. The Redis ACL is unchanged.

## v0.21.0 (2026-12-01)

A minor: a breaking Rust API change on 0.x (DS-638), because `schedule_query::InterchangeData` gained the pub field `station_of_crs` and the struct is all-pub and not `non_exhaustive`, so a struct literal of it without `..Default::default()` no longer compiles. No migration, no grants or Redis ACL change.

- Add station-group support to the planner's interchange layer (#149): `InterchangeData.station_of_crs: HashMap<String, String>` (member CRS to the group's public CRS, empty by default), the new `station_member_crs` and `station_links_from` in `schedule_query::interchange`, and `ds_store::station_groups::station_of_crs_from_groups`, which builds the map from `StationGroups`. `sibling_tiplocs`, `links_in_lookup_order`, `fixed_links_from(_where)` and `fixed_link_between(_where)` are group-aware only when the map is non-empty; with the default empty map they behave exactly as before.

**Consumers**: every `InterchangeData {` literal must add `station_of_crs: HashMap::new()` (or `..Default::default()`) when it bumps to this release. Known ds-api sites: `crates/trip-planner/src` (`access.rs`, `options.rs`, `csa.rs`, `raptor.rs`, `reverse.rs`, `overlay.rs`), `crates/trip-planner/tests` (`operator_links`, `access_links`, `station_to_stop_ride`, `restricted_calls`, `differential` (3 literals), `change_extra`, `fixed_links_both_ways`, `bench_arrive_by`) and the test literals in `crates/api/src/data/trip_plan_live.rs`. ds-api fills the field from `StationGroups` via `station_of_crs_from_groups` behind its `TRIP_PLAN_STATION_GROUPS` flag (default false); `reverse.rs` also needs a change to use `station_links_from`. See docs/trip-planner-station-groups.md.

**Migrations**: none new in v0.21.0. The production database is still on `ds-migrate` v0.19.0, so v0.20.0's Liverpool groups migration (`20261129140000`) and v0.20.1's label migration (`20261129150000`) are not applied yet; the next migrate pin arrives with them.

**Grants**: none. `db-grants.yaml` and `postgres-grants.sql` are unchanged since v0.20.1, and the Redis ACL is unchanged.

## v0.20.1 (2026-12-01)

A patch: one expand-only migration (DS-638) and an additive Rust API, no breaking change. `ds_store::station_groups::StationGroups` gains `label_of` and `from_labelled_rows`; `from_rows`, `from_csv`, `load`, `expand`, `same_station`, `group_of`, `is_group` and `groups` keep their signatures, and `StationGroups`' new field is private. `from_csv` accepts both the three-column and the four-column header, and the line catalogue validator accepts both. No grants or Redis ACL change.

- Add an optional label to station_crs_groups members (#147): a nullable `label` column, seeded for SPL (Thameslink platforms), SPX, SDI and EBF (International platforms) and HII (Overground platforms); RDZ stays NULL. `reference-data/station-crs-groups.csv` has a fourth `label` column, so the text of the public `STATION_CRS_GROUPS_CSV` constant gained a column.

**Consumers**: ds-api can call `StationGroups::label_of` after it bumps to this release. An older loader ignores the new column. A newer loader selecting `label` needs the migration applied first, which the migrate hook does when the `ds-migrate` image is pinned before the service. The production database is still on `ds-migrate` v0.19.0, so v0.20.0's migration (the Liverpool groups, `20261129140000`) and this release's label column both reach it with the next migrate pin.

**Migrations** (1, expand-only, so no contract header): `20261129150000_station_crs_groups_label.sql`, which adds the nullable `station_crs_groups.label` and seeds the five labels (idempotent: an existing label is kept). The next migrate pin also applies v0.20.0's `20261129140000_station_crs_groups_liverpool.sql`.

**Grants**: none. `db-grants.yaml` and `postgres-grants.sql` are unchanged since v0.20.0 (the new column sits on a table that already has read grants), and the Redis ACL is unchanged.

## v0.20.0 (2026-11-29)

A minor: one expand-only seed migration (DS-638) and a breaking Rust API change on 0.x, because `common::StationDeparture` gained a pub field (`mode`) and the struct is not `non_exhaustive`, so a full struct literal of it no longer compiles. No grants or Redis ACL change.

- Group Liverpool's underground platform sets under their stations (#144): three more `station_crs_groups` rows, LIV over LVL, LVC over XLV and MRF over XMR. The catalogue aliases were already correct.
- Add an optional mode to StationDeparture for bus and ferry rows (#145): `StationDeparture.mode: Option<ServiceMode>`, with `ServiceMode { Bus, Ferry, Other }` (`Other` catches any unknown value on the wire). Train rows carry no mode and old rows store no key, so there is no migration: `station_samples.departures` is JSONB.

**Consumers**: every crate that builds a `StationDeparture` literal must add `mode: None` when it bumps to this release. Known sites: ds-ingest `crates/full-coverage-consumer/src/stats.rs` (2 literals); ds-pollers `crates/poller-ldbws/src/schema.rs` (the producer) and `platform_history.rs` (a test); ds-api `crates/api/src/render.rs` (about 7 test literals), `data/station_board.rs`, `eta_blend.rs`, `stop_board.rs` (and its helpers), `queries.rs`, `station_stats.rs`, `station_skip.rs` and `routes/train.rs`; ds-workers `crates/aggregator` (`sample_filter.rs`, `queries.rs`, `dedup.rs`, `aggregation.rs`, about 20 literals). Ordering for bus and ferry rows: ds-ingest's `ingest-writer` must carry the field first (serde does it once it bumps), because an older writer drops `mode` and the rows would look like trains; the ds-workers aggregator must exclude rows with a `mode` from line delay and cancellation stats, and ds-api must keep them out of train matching, before poller-ldbws ships. The poller goes last. The api reads the three new Liverpool groups when it next loads `station_crs_groups` (it refreshes every 5 minutes), so no ds-api change is needed for them.

**Migrations** (1, expand-only, so no contract header): `20261129140000_station_crs_groups_liverpool.sql`, which seeds the three Liverpool groups (LIV over LVL, LVC over XLV, MRF over XMR) in `station_crs_groups`.

**Grants**: none. `db-grants.yaml` and `postgres-grants.sql` are unchanged since v0.19.0, and the Redis ACL is unchanged.

## v0.19.0 (2026-11-29)

A minor: three expand-only migrations (DS-638) and a breaking Rust API change on 0.x, because `common::TrustBacklogEventMessage` gained a pub field (`loc_stanox`), so a struct literal of it no longer compiles. ds-ingest's `trust-backlog-consumer` builds those literals (`labels.rs`, `sink.rs`) and needs `loc_stanox` when it bumps. A new reference table is classified with read grants; no Redis ACL change.

- Add the station_crs_groups reference table and its loader (#140): a public CRS and the member CRS codes it stands for, seeded with STP, SFA and EBD, read through `ds_store::station_groups` and checked by the line catalogue validator.
- Group the platform-set sub-codes under their station's CRS (#141): 11 more groups.
- Store the raw STANOX on trust_event_backlog rows (#142): a nullable `loc_stanox` column, `TrustBacklogEventMessage.loc_stanox` (optional on the wire both ways) and a replay that carries it onto `train_movement_events.loc_stanox`.

**Consumers**: ds-ingest must add `loc_stanox` to its `TrustBacklogEventMessage` struct literals when it bumps to this release; the `trust-backlog-consumer` may write `loc_stanox` only after the `ds-migrate` image v0.19.0 has run (pin the migrate image first, then the consumer). Older consumers and the api are unaffected: the field is optional on the wire and the column is nullable and ignored by old code. The api reads `station_crs_groups` only after a later ds-api change.

**Migrations** (3, all expand-only, so no contract header): `20261129100000_station_crs_groups.sql`, `20261129120000_station_crs_groups_platform_sets.sql`, `20261129130000_trust_event_backlog_loc_stanox.sql`. The first two create and seed the reference table; the third adds the nullable `trust_event_backlog.loc_stanox` (catalog-only `ADD COLUMN`, lock wait bounded by `SET LOCAL lock_timeout`).

**Grants**: `db-grants.yaml` and `postgres-grants.sql` change (the roles Job applies them): the new reference table `station_crs_groups` is classified with read-only grants for `api`, `writer` and `notifier`. No existing grant changes; `trust_event_backlog` already has table-level grants. The Redis ACL is unchanged.

## v0.18.7 (2026-11-29)

A patch: one contract migration (DS-638) and a batch of line catalogue changes; no grants or ACL change, no breaking Rust API.

- Drop users.discord_id and users_discord_id_key (#120)
- Fix Northern and Merseyrail line definitions (#123)
- Fix ScotRail line catalogue stations, aliases and keywords (#125)
- Fix EMR, Greater Anglia and TfW line catalogue gaps (#124)
- Fix GWR catalogue drift: WPH alias, Westbury, Exeter stations (#121)
- Fix Southeastern, Overground, Elizabeth, Chiltern, LNWR and WMR lines (#122)
- Document that Darwin schedule messages carry no platform (#133)
- Fix inter-city line aliases and stations (#127)
- Add the Greater Anglia Hertford East line (#131)
- Fix SWR, Southern and Thameslink line stations and operators (#126)
- Gate pre-opening lines on an opens date at the catalogue loader (#129)
- Add Henbury Loop and Cherwell Valley lines, TfW on south-wales (#136)
- Add gwr-reading-basingstoke line (#132)
- Add Lumo West Coast line and a supplementary operator-code list (#128)
- Add TfW Chester - Liverpool and Chester - Manchester lines (#135)
- Add Northern Doncaster - Hull and Doncaster - Scunthorpe lines (#130)
- Add the Southern Redhill to Tonbridge line (#134)
- Regenerate the pass-through stations for the new catalogue (#137)
- Count crs_aliases as line stations in the pass-through generator (#138)

**Consumers**: the catalogue changes reach a service only when it bumps to this release and restarts; the `opens` date gate in `ds-lines` is evaluated once at each service's startup (lines/SCHEMA.md, "Lines that have not opened"). `reference-data/extra-toc-codes.csv` is the supplementary operator-code list the validator reads. Nothing in the drop touches a consumer's code: the api stopped reading and writing `users.discord_id` in ds-api#138.

**Migrations** (1): `20261128120000_drop_users_discord_id.sql`. A contract migration: it drops `users.discord_id` and its unique partial index `users_discord_id_key` (`DROP INDEX IF EXISTS`, then `ALTER TABLE ... DROP COLUMN IF EXISTS`, both under `SET LOCAL lock_timeout`; idempotent; no table rewrite). Its header's floor is core v0.18.6: `tag.yml` refuses the tag while the deployed chart pins an image built against an older core, since an older api selects the column and every login would fail with 42703. The account export loses its always-null `discord_id` key.

**Grants**: none. The api has table-level access to `users`, and the notifier's column list omits the column. The Redis ACL is unchanged.

## v0.18.6 (2026-11-28)

A patch: two expand-only migrations (DS-638); no grants or ACL change, no Rust API change, nothing breaking.

- Add `users.change_extra_minutes` (#118): `SMALLINT NOT NULL DEFAULT 0`, the extra minutes a user allows to change trains, added to the required change time on their own journeys; a bare number, no stated reason. A `CHECK (change_extra_minutes BETWEEN 0 AND 30)` (`users_change_extra_minutes_check`) is added `NOT VALID` and validated by the second migration.

**Consumers**: none yet. Nothing reads or writes the column until the api and notifier code that uses it lands.

**Migrations** (2): `20261128110000_users_change_extra_minutes.sql`, `20261128110100_users_change_extra_minutes_validate.sql`. Expand-only, so no contract header. The constant default makes the `ADD COLUMN` catalog-only (no table rewrite); the brief `ACCESS EXCLUSIVE` is bounded by `SET LOCAL lock_timeout`. The validate migration takes `SHARE UPDATE EXCLUSIVE`, and every existing row holds 0.

**Grants**: none. The api has table-level access to `users`, which covers the new column; the notifier's column list on `users` is unchanged. The Redis ACL is unchanged.

## v0.18.5 (2026-11-28)

A patch: one data-only migration (DS-638); no grants or ACL change, no Rust API change, nothing breaking.

- Clear the unused users.discord_id values (#116): `UPDATE users SET discord_id = NULL WHERE discord_id IS NOT NULL`. Account continuity is off in production, so the api neither writes nor reads the column; the stored ids are personal data nothing uses. The column and its unique partial index `users_discord_id_key` stay until a later contract migration drops them once the api code that mentions them is gone.

**Consumers**: none. Nothing reads `users.discord_id` for matching any more.

**Migrations** (1): `20261128100000_users_discord_id_clear.sql`. Data only, so no contract header: it takes row locks on the rows it changes (2 of 7 users in production), is idempotent, and `SET LOCAL lock_timeout` guards it.

**Grants**: none. The Redis ACL is unchanged.

## v0.18.4 (2026-11-27)

A patch: the secret box write-format flip (DS-615 stage 2, DS-638); a behaviour change in `ds-runtime` with no migration, grants or ACL change, and no breaking Rust API.

- Write secret box values in the v2 format by default (#114): `DEFAULT_WRITE_FORMAT` is now `Format::V2`, so `KeyRing::seal_in` stores a 13-byte nonce (`0x02` plus the 12-byte nonce) with the AAD bound to table, column and row id. Every `seal_in` caller supplies a `Context`; `KeyRing::seal` takes no row and still writes v1. `open` (v1 only) and `open_in` (both) are unchanged. `KeyRing::with_write_format(Format::Legacy)` restores v1 writes.

**Consumers**: a consumer that bumps to this release writes v2 from then on. Bump only once every reader opens v2 (ds-api and the notifier already call `open_in`) and v0.18.2's migrations are applied (they are in production). ds-api bumps and deploys, then runs its `backfill_secret_box` dry run and real run. The notifier only reads and needs no bump for this.

**Migrations**: none.

**Grants**: none. The Redis ACL is unchanged.

## v0.18.3 (2026-11-25)

A patch: one grants change and one additive Rust function (DS-658, DS-638); no migration, no ACL change, nothing breaking.

- Grant the aggregator the loss alarm's subscription columns (#112): its SELECT on `train_subscriptions` grows from `(id, trains_id)` to `(id, trains_id, service_date, resolution_status)`, for the `bound_legs_without_train` gauges (matched legs whose subscription lost its train). Columns only, no write, nothing of the user or the pins.
- Report forced Irish prunes (#112): `prune_train_history_reporting_forced` returns `TrainHistoryPruned { calls, trains, forced_calls, forced_trains }`, the rows deleted per history table and, of those, the ones a journey leg was still bound to (the hard bound, or a prune with the hold off). `prune_train_history_with_journey_hold` and `prune_train_history` keep their signatures and return the rows deleted.

**Consumers**: ds-workers' aggregator needs this release's grants applied (the chart's roles Job) before it runs the new gauge queries. ds-ingest's ingest-writer may switch to `prune_train_history_reporting_forced` to log and count the forced rows.

**Migrations**: none.

**Grants**: `db-grants.yaml` and `postgres-grants.sql` changed (above); the roles setup Job applies them. The Redis ACL is unchanged.

## v0.18.2 (2026-11-25)

A patch: stage 2 migrations of the secret box AAD rollout (DS-615, docs/secret-box-aad.md); no Rust API, grant or ACL change.

- Let webhook_destinations hold a v2 secret nonce (#110): `webhook_destinations_secret_nonce_check` becomes `octet_length(secret_nonce) IN (12, 13)` (a v2 sealed value stores `0x02` plus the 12-byte nonce), added `NOT VALID` and validated by the second migration. Relaxing only: existing 12-byte rows and v1 writers are unaffected. `DEFAULT_WRITE_FORMAT` is still `Format::Legacy`, so nothing writes a 13-byte nonce yet.

**Consumers**: none need to move for this release. The write-format flip is a later release and must be deployed only after this migration is applied and every reader (ds-api, the notifier) runs code that opens v2.

**Migrations** (2): `20261125100000_webhook_secret_nonce_v2.sql`, `20261125100100_webhook_secret_nonce_v2_validate.sql`

**Grants**: none. The Redis ACL is unchanged.

## v0.18.1 (2026-11-24)

A patch: one additive Rust function and nothing else; no migration, grant or ACL change (DS-638).

- Hold a journey-bound Irish train's history past the tracked cutoff (#108): `prune_train_history_with_journey_hold` keeps the `island_of_ireland_trains` and `island_of_ireland_train_calls` rows of a tracked `ie:` train while a journey leg is bound to it (`trains` -> `train_subscriptions` -> `journey_legs.train_subscription_id`), until a hard bound (`journey_hold_cutoff`), the way the aggregator holds a GB `trains` row. Untracked trains still go at the first cutoff. `prune_train_history` keeps its signature and holds nothing.

**Consumers**: ds-ingest's ingest-writer calls the new function with `IOI_TRAINS_SNAPSHOT_GUARD_MAX_DAYS` (default 600). Nothing else needs to move.

**Migrations**: none.

**Grants**: none. The writer already holds SELECT on `journey_legs (train_subscription_id)` and `train_subscriptions (id, trains_id)`. The Redis ACL is unchanged.

## v0.18.0 (2026-11-22)

A minor release: `JourneyStop` gains two fields, which breaks any struct literal of it (DS-638). No migration, grant or ACL change.

- Add `actual_arrival_is_actual` and `actual_departure_is_actual` to `JourneyStop` (#106): `false` on a freshly built stop; the api's movement overlay sets each `true` exactly when it sets the matching `actual_*` from a TRUST movement report, so a client can tell a recorded actual from an estimate without inferring it from a non-null time. Serialised as `actualArrivalIsActual` and `actualDepartureIsActual`, always present. The same PR lifts `url` to 2.5.9 (RUSTSEC-2026-0592).

**Consumers**: a crate that builds a `JourneyStop` literal adds the two fields (`false`). ds-api sets them in `overlay_movement_events`.

**Migrations**: none.

**Grants**: none. The Redis ACL is unchanged.

## v0.17.6 (2026-11-21)

The aggregator's prune guard may read what it needs of a leg (DS-638). A patch: a grants change and nothing else; no migration, no Rust API change, no ACL change.

- Grant the aggregator the prune guard's `journey_legs` columns (#104): ds-workers' retention must not delete a `trains` row that a leg still needs (a leg with `final_snapshot_at IS NULL`, see v0.17.5). The aggregator gets SELECT on `journey_legs (train_subscription_id, final_snapshot_at)` and its SELECT on `train_subscriptions` goes from `(trains_id)` to `(id, trains_id)`, which covers every column the guard's join and WHERE name. No `final_snapshot` or `final_train_uid`, and no write privilege on `journey_legs`. A narrow-pass DB test runs the guard as the aggregator role and checks it is refused the other columns and every write.

**Consumers**: none to move; ds-workers' aggregator guard needs this release's grants applied first.

**Migrations**: none.

**Grants**: `db-grants.yaml` and `postgres-grants.sql` changed (above). The grants are not in the ds-migrate image; the chart's roles setup Job applies the vendored `postgres-grants.sql`. The Redis ACL is unchanged.

## v0.17.5 (2026-11-21)

A train leg's train and timetable survive `trains` retention (DS-534). A patch: two additive migrations and nothing else; no Rust API change, no contract migration, no grant or ACL change.

- Add `final_train_uid`, `final_snapshot` and `final_snapshot_at` to `journey_legs` (#102): ds-workers' retention deletes a train's `trains` row about 30 days after its service date (`train_subscriptions.trains_id` goes NULL), after which a matched leg kept no train uid and no timetable anywhere. The api snapshots them onto the leg while the train still exists and renders from the snapshot afterwards. Three nullable columns with no default (no rewrite), and `journey_legs_final_snapshot_check` (`final_snapshot IS NULL OR jsonb_typeof(final_snapshot) = 'object'`) added `NOT VALID` under a 5 s `lock_timeout`, then validated. No backfill, no index, no `SET NOT NULL`: the api's hourly leg outcome sweep fills them for every leg whose subscription is resolved and whose `trains` row still exists. A superuser-pass DB test checks the columns, their nullability and the CHECK, and a sqlx test migrates to the v0.17.4 schema, inserts legs, applies the rest and checks they keep their values and get NULL.
- Bump the rust-ci pin (#101): CI only.

**Consumers**: the new columns are `journey_legs.final_train_uid` (text), `journey_legs.final_snapshot` (jsonb, an object when set) and `journey_legs.final_snapshot_at` (timestamptz, NULL until the sweep has written the two others). Old code never names them, so the migrations are safe to apply ahead of any consumer.

**Migrations** (2), in order, both additive and expand-only; they must ship together: `20261121100000_journey_legs_final_snapshot.sql` and `20261121100100_journey_legs_final_snapshot_validate.sql`.

**Grants**: none. `journey_legs` is api SIUD and notifier SIU table-wide, which cover the new columns; the writer's column-limited grant does not need them. `db-grants.yaml`, `postgres-grants.sql` and the Redis ACL are unchanged.

## v0.17.4 (2026-11-20)

Opaque public ids for the last four owner-only tables (DS-534, wave 3 after v0.17.3). A patch: twelve additive migrations and nothing else; no Rust API change, no contract migration, no grant or ACL change.

- Add opaque `public_id` to `delegated_deletions` (`x_`, one id for both a recently deleted journey and a connected app deletion), `personal_api_tokens` (`k_`, distinct from the `dsp_` token secret), `webhook_destinations` (`w_`; the numeric id stays the primary key because it is the sealed secret's AAD, so nothing is re-sealed) and `user_away_periods` (`a_`) (#99): in the journeys pattern, the column is added nullable, its default (`'<p>_' || replace(gen_random_uuid()::text, '-', '')`) is set after it exists (no table rewrite), existing rows are backfilled in one statement, a `CHECK (public_id IS NOT NULL AND public_id ~ '^<p>_[0-9a-f]{32}$')` named `<table>_public_id_format` is added `NOT VALID` under a 5 s `lock_timeout`, a unique index `<table>_public_id` is built concurrently, and the CHECK is validated. `SET NOT NULL` is left out, as before. The current api and notifier never name the column, so their inserts take the default and the migrations are safe to apply ahead of any consumer. The schema-wide guard test now lists 11 tables, and a DB test migrates to the v0.17.3 schema, inserts rows, applies the rest and checks the backfill and the default.

**Consumers**: the new columns are `delegated_deletions.public_id`, `personal_api_tokens.public_id`, `webhook_destinations.public_id` and `user_away_periods.public_id`. Prefixes now taken: `j_ l_ t_ d_ m_ b_ r_ x_ k_ w_ a_`.

**Migrations** (12), in order, all additive and expand-only; they must ship together: for each of `delegated_deletions` (`20261120100000`), `personal_api_tokens` (`20261120110000`), `webhook_destinations` (`20261120120000`) and `user_away_periods` (`20261120130000`), `<ts>_<table>_public_id.sql`, `<ts+100>_<table>_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`) and `<ts+200>_<table>_public_id_validate.sql`.

**Grants**: none. The api has table-level grants on all four tables, which cover the new columns; the notifier's column lists on `personal_api_tokens` and `webhook_destinations` never need them. `db-grants.yaml`, `postgres-grants.sql` and the Redis ACL are unchanged.

## v0.17.3 (2026-11-18)

Opaque public ids for group members, journey breaks and regular journeys, stage 1 (DS-534, wave 2 after v0.17.0). A patch: nine additive migrations and nothing else; no Rust API change, no contract migration, no grant or ACL change.

- Prefix group member ids with `m_` and guard every `public_id` column (#96): `group_members.public_id` (added bare in #79) becomes `m_` plus 32 lowercase hex digits, with a format CHECK (added `NOT VALID`, then validated), like the other tables. A new schema-wide DB test (`every_public_id_column_has_a_prefix_a_check_an_index_and_a_default`) fails when any `public_id` column lacks its own prefix, validated CHECK, unique index or prefixed default.
- Add opaque `public_id` to `journey_breaks` (`b_`) and `journey_templates` (`r_`, a regular journey) (#97): in the journeys pattern, the column is added nullable, its default (`'<p>_' || replace(gen_random_uuid()::text, '-', '')`) is set after it exists (no table rewrite), existing rows are backfilled in one statement, a `CHECK (public_id IS NOT NULL AND public_id ~ '^<p>_[0-9a-f]{32}$')` is added `NOT VALID` under a 5 s `lock_timeout`, a unique index is built concurrently, and the CHECK is validated. `SET NOT NULL` is left out, as before. The current api, writer and notifier never name the column, so their inserts take the default and the migrations are safe to apply ahead of any consumer. A DB test migrates a database to the v0.17.2 schema, inserts rows, applies the rest and checks the backfill and the default.

**Consumers**: the new columns are `journey_breaks.public_id` and `journey_templates.public_id`; `group_members.public_id` now carries `m_`. Existing ids that were handed out bare for group members are rewritten by `20261118130000`, so nothing may cache or store a group member `public_id` across it.

**Migrations** (9), in order, all additive and expand-only; they must ship together:
1. `20261118130000_group_members_public_id_prefix.sql`
2. `20261118130100_group_members_public_id_format.sql`
3. `20261118130200_group_members_public_id_format_validate.sql`
4. `20261118140000_journey_breaks_public_id.sql`
5. `20261118140100_journey_breaks_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`)
6. `20261118140200_journey_breaks_public_id_validate.sql`
7. `20261118150000_journey_templates_public_id.sql`
8. `20261118150100_journey_templates_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`)
9. `20261118150200_journey_templates_public_id_validate.sql`

**Grants**: none. `journey_breaks` and `journey_templates` have table-level grants for the api and notifier, which cover the new column. `db-grants.yaml`, `postgres-grants.sql` and the Redis ACL are unchanged.

## v0.17.2 (2026-11-17)

Drops chrono-tz from ds-core (DS-534, RUSTSEC-2026-0555). A patch: an internal dependency swap behind an unchanged API, no migration, no grant or ACL change. chrono stays.

- Run `common::zone` on jiff and drop chrono-tz (#94): the public API is identical (chrono types in and out, the opaque `Zone`, `Zone::LONDON` and `Zone::DUBLIN`, every function and signature; `Zone` keeps `Copy`, `Eq`, `Hash`, `Debug` and `Display`, and `Debug` now prints `Zone("Europe/London")`). Behaviour is preserved: `Zone::parse` is still exact-case and accepts and refuses the same names (`GB`, `US/Eastern`, `Europe/Kiev`, `Europe/Kyiv`, `UTC` and `Etc/UTC` are accepted; `europe/london`, `utc`, `Z`, offsets, abbreviations, empty and padded input are refused; `Factory`, which only jiff's database has, is refused too), and the clock-change policy is the same, written out with jiff's ambiguity API instead of its default: the earliest reading of a repeated time, none for a skipped time, and for `to_utc_gap_shifted` the earliest reading of the time an hour later. The zone data is now jiff's bundled database (`jiff` 0.2.39 with `tzdb-bundle-always`, `jiff-tzdb` 0.1.9, tzdb 2026e; chrono-tz 0.10.4 had 2025b), with the host's zoneinfo switched off, so behaviour no longer depends on the machine or image. A later tzdb is a `cargo update -p jiff-tzdb` (or a Renovate bump) and a new core release. New `crates/common/tests/zone_python_zoneinfo.rs` checks London, Dublin, New York, Kolkata and Lord Howe against Python's `zoneinfo` for every minute around each 2025 and 2026 clock change and around changes in 1971, 2037, 2038, 2099 and 2100. One difference: chrono-tz stopped listing transitions after 2099, so summer time from 2100 on is now (correctly) applied; instants beyond year 9999 are read at the end of jiff's range.
- deny.toml: removed the RUSTSEC-2026-0555 (chrono-tz) ignore, as Cargo.lock no longer has chrono-tz. The chrono ignore (RUSTSEC-2026-0543) stays.

**Consumers**: no code changes are needed. Bump `core-version` to v0.17.2: chrono-tz is no longer in ds-core's tree, jiff (with jiff-tzdb) enters yours, so expect that Cargo.lock difference. chrono-tz leaves a consumer's own lock only once it has converted all of its direct chrono-tz uses to `common::zone`: ds-workers and ds-ingest are converted; ds-api (about 45 files) still has direct uses and must convert them first; ds-pollers has none. When `cargo tree -i chrono-tz` is empty in a repository, remove its own `chrono-tz` entries in Cargo.toml and its deny.toml ignore for RUSTSEC-2026-0555, and only then.

**Migrations**: none.

**Grants**: none. `db-grants.yaml`, `postgres-grants.sql` and the Redis ACL are unchanged.

## v0.17.1 (2026-11-17)

Groundwork for dropping chrono-tz (DS-534, RUSTSEC-2026-0555). A patch: one additive Rust module, no behaviour change, no migration, no grant or ACL change.

- Move every chrono-tz use in ds-core behind common::zone (#92): `common::zone` is now the only ds-core module that names chrono-tz, and its public API uses only chrono types and an opaque `Zone`. `rail_day`, `trust_timestamp`, `transit`, `incident_validity` (tests) and the ds-store reads, sweeps and tests call it instead of chrono-tz; their public signatures are unchanged. The DST and London pinning tests from #90 (tests only, already in v0.17.0) cover those functions and pass unchanged, and `zone` has its own tables for London, Dublin and a user-supplied zone around the 2025 and 2026 clock changes. The `chrono-tz` entry in ds-store's Cargo.toml is now unused and is left for the replacement step.

**Consumers**: `common::zone` is new and additive. Its API: the opaque `Zone` (consts `Zone::LONDON` and `Zone::DUBLIN`; `Zone::parse`, `name`, `local`, `offset_at`, `naive_local`, `date`, `time`, `resolve`, returning `LocalTime::{Single, Ambiguous { earliest, latest }, Gap}`, `to_utc_earliest` and `to_utc_gap_shifted`) and the free functions `london_local`, `london_date`, `london_time`, `london_naive`, `london_resolve`, `london_to_utc_earliest`, `london_to_utc_gap_shifted`, `dublin_local` and `dublin_to_utc_earliest`. `Zone::parse` is case-sensitive, exactly as chrono-tz's name parsing is today (case variants are rejected). Consumers bump `core-version` to v0.17.1, then convert their direct chrono-tz uses to `common::zone`, as a later mechanical PR per repository; the pinning tests from #90 and each consumer's own tests are the safety net. Nothing forces the bump: v0.17.0 keeps working.

**Migrations**: none.

**Grants**: none. `db-grants.yaml`, `postgres-grants.sql` and the Redis ACL are unchanged.

## v0.17.0 (2026-11-17)

Opaque public ids for journey legs, tracked trains and push devices, stage 1 (DS-534, round 2 after journeys). A minor, as v0.16.0 was for its id wave: nine additive migrations and one additive grant; nothing is removed or changed in place, no Rust API changes and no migration is a contract migration. The grant has an ordering requirement (below).

- Add opaque public_id to journey_legs, train_subscriptions and push_subscriptions (#89): the api serves these tables' global counters (`journey_legs.id`, `train_subscriptions.id`, `push_subscriptions.id`) in the shared journey view, push topics, webhook bodies, URLs and device lists. Each table gets `public_id`, the prefix (`l_`, `t_`, `d_`) plus the 32 hex digits of `gen_random_uuid()` (34 characters, not derived from `id`, so a path segment is a legacy id exactly when it is all digits and each kind has its own prefix), in the journeys pattern: the column is added nullable, its default is set after it exists (no table rewrite), existing rows are backfilled in one statement, and a `CHECK (public_id IS NOT NULL AND public_id ~ '^<prefix>_[0-9a-f]{32}$')` is added `NOT VALID` under a 5 s `lock_timeout`, a unique index is built concurrently, and the CHECK is validated. `SET NOT NULL` is left out, as for journeys (it counts as destructive DDL; the validated CHECK says the same). The current api, writer and notifier never name the column, so their inserts take the default and the migrations are safe to apply ahead of any consumer. The `train_subscriptions` `ADD COLUMN` takes a brief ACCESS EXCLUSIVE lock on a table the writer and consumers update constantly, bounded by the 5 s `lock_timeout` (the migrate Job retries). A DB test checks that an insert naming no `public_id` gets a well-formed one per table.
- Shorten the chrono and chrono-tz advisory ignores to 2027-02-17 (#88): deny.toml only; nothing a consumer compiles against.
- Fix the date of the chrono advisory ignores in the v0.16.1 entry below: they run until 2027-02-17, as `deny.toml` says (the entry said 2027-05-17, which is RUSTSEC-2023-0071's date). Documentation only.

**Migrations** (9), in order, all additive and expand-only; they must ship together:
1. `20261118100000_journey_legs_public_id.sql`
2. `20261118100100_journey_legs_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`)
3. `20261118100200_journey_legs_public_id_validate.sql`
4. `20261118110000_train_subscriptions_public_id.sql`
5. `20261118110100_train_subscriptions_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`)
6. `20261118110200_train_subscriptions_public_id_validate.sql`
7. `20261118120000_push_subscriptions_public_id.sql`
8. `20261118120100_push_subscriptions_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`)
9. `20261118120200_push_subscriptions_public_id_validate.sql`

Each table has two transactional files and one `-- no-transaction` index file (three no-transaction files in all), each alone in its file. There are no `-- contract:` migrations. Production's latest applied migration is `20261117120300` once v0.16.0's migrations are applied; the migrate hook applies every pending migration in order.

**Grants**: `db-grants.yaml` and `postgres-grants.sql` changed by one additive grant (the roles Job applies it). The `notifier` role's column-level SELECT on `train_subscriptions` gains `public_id` (it was `id, user_id, trains_id, notifications_enabled, pin_origin_crs, pin_scheduled_departure, pin_destination_crs, pin_origin_ref`), so it can build push URLs and tags from the opaque id. Nothing else changes: the notifier already holds table-level SELECT, INSERT and UPDATE on `journey_legs` and SELECT and DELETE on `push_subscriptions`, the api holds SIUD on all three tables, and the writer, trust-backlog, trust-consumer and aggregator column lists on `train_subscriptions` and the writer's on `journey_legs` do not need the new column. A default needs no privilege on its column, so the notifier's existing column-level INSERT on `train_subscriptions` keeps working.

**Order** (this release's grant is read by the schema gate): `ds_store::schema::wait_for_schema` bakes each role's required privileges in at build time from the core the image links, so a notifier built on v0.17.0 requires SELECT on `train_subscriptions.public_id` and sits in the gate, exiting on its next restart, until the new grants are applied. ds-deploy must therefore move `core-version`, the vendored `db-grants.yaml` and `postgres-grants.sql` and `migrate.image` to v0.17.0 BEFORE (or in the same chart build as) any notifier image built on v0.17.0 is deployed, with a `grant-floors.toml` entry (`service = "notifier"`, `core = "v0.17.0"`, reason `train_subscriptions.public_id column grant`) checked by Distant-Signal/ci's `release-order.py check --grant-floors`. Images built on earlier cores are unaffected by an extra grant, and none of them names the new columns.

**Consumers** (the follow-ups, in the order of the design's PR plan, DS-534):
1. ds-deploy: `core-version`, vendored grants and `migrate.image` to v0.17.0, and the grant floor above. The migrate hook adds the nine migrations' columns, indexes and constraints.
2. ds-api: bump `core-version` to v0.17.0 and add the dual-accept `PublicRef` extractors and the additive `publicId` response fields (stage 1); it deploys after step 1.
3. distant-signal (frontend): move calls to public ids and bump the api pin once the api build exists.
4. ds-workers: bump `core-version` to v0.17.0; push URLs, tags and the hashed `Topic` header built from the public ids; its notifier image deploys only after step 1.
5. ds-deploy: pin the images from steps 2 to 4. ds-ingest and ds-pollers have no ordering requirement for this release.

Rollback: an image rollback is enough; the columns, indexes, constraints and the grant are additive and stay.

## v0.16.1 (2026-11-17)

Narrower notifier grants and stream-consumer Redis ACL (DS-534, security assessment L16). A patch: no migration, no Rust API change, nothing a consumer compiles against. It is a grants and ACL release, so the order consumers and ds-deploy take it in matters (below).

- Narrow the notifier's table grants and the stream consumers' Redis ACL (#83); also ignores the chrono and chrono-tz unmaintained advisories (RUSTSEC-2026-0543 and RUSTSEC-2026-0555, published today, "all versions affected") in deny.toml until 2027-02-17 so the blocking advisories job passes.

**Migrations**: none.

**Grants**: `db-grants.yaml` and `postgres-grants.sql` changed (the roles Job applies them; step 2 revokes the membership the file no longer lists). Only the `notifier` role (`distant_signal_notifier`) changes:
- It leaves the `read_shared` group; its groups are now `schema_gate` only. That removes SELECT on the 46 tables it held only through the group and no statement of the notifier (or of the ds-core functions it calls) touches: `trust_event_backlog`, `tracked_stop_boards`, `tracked_stop_arrival_boards`, `station_full_coverage_samples`, `full_coverage_line_stats`, `full_coverage_line_window_stats`, `island_of_ireland_lines`, `island_of_ireland_station_samples`, `island_of_ireland_trains`, `island_of_ireland_train_calls`, all 11 `transit_*` tables, `line_status`, `incidents`, `incident_history`, `incident_feed_state`, `ingest_freshness`, the four `line_status_*_stats` tables, `full_coverage_window_verdicts`, `corpus_crosswalk_build`, `corpus_stanox_crs`, `tocs`, `tfl_stops`, `tfl_stop_crs`, `tfl_line_routes`, `fixed_links`, `corpus_locations`, `corpus_deliveries`, `schedule_network_departures`, `schedule_line_population`, `line_train_summaries`, `tiploc_locations`, `schedule_reference_publishes` and `schedule_feed_ingests`.
- It gains table-level SELECT on `stations`, `island_of_ireland_stations` and `island_of_ireland_live_stations` (it read them through the group; its pushes name stations from them).
- Every other explicit notifier grant (table and column level, DML, sequences) is unchanged. No other role changes: the api, aggregator and writer stay in `read_shared`.
- `ds_store::schema::wait_for_schema` bakes each role's required privileges in at build time from the core the image links. A notifier built against v0.16.0 or earlier requires SELECT on every `read_shared` table, so once these grants are applied it would sit in `wait_for_schema` and exit when it next restarts (running pods keep working until then).

**Redis ACL**: `access/redis-users.acl.tpl` changed. `+xclaim` is removed from `trust-consumer`, `trust-backlog-consumer`, `full-coverage-consumer` and `ingest-writer`, and `+xgroup|createconsumer` from the three movement-events consumers. No service sends either (idle entries are taken over with XAUTOCLAIM; XREADGROUP creates its consumer); every other user is unchanged. It takes effect on the one Redis restart the chart's ACL ConfigMap change already causes. An ACL cannot separate the three movement consumers' groups on the shared `movement-events` stream (a comment in the template says so; a stream per group is a ds-ingest change).

**Consumers and ordering** (the grant floor is v0.16.1):
1. ds-workers bumps `core-version` to v0.16.1 and builds a new notifier image from it. The image already built from ds-workers main 065e800, `build.44047133373-065e800`, has the checked SQL (`check-notifier-grants.py`, ds-workers #43, passes against this release's `db-grants.yaml`) but is built against v0.16.0, so its baked-in gate still wants the `read_shared` tables: it is NOT enough. The notifier image that deploys ahead of these grants must carry a `core-version` label of v0.16.1 or later.
2. ds-deploy pins that notifier image (it may ship deploys that pin 065e800 or other v0.16.0 images, as long as `core-version`, the vendored grants and `migrate.image` stay at v0.16.0).
3. Only then does ds-deploy move `core-version`, the vendored `db-grants.yaml`, `postgres-grants.sql`, `redis-users.acl.tpl` and `migrate.image` to v0.16.1 (`scripts/sync-core.py`), with a `grant-floors.toml` entry (`service = "notifier"`, `core = "v0.16.1"`) checked by Distant-Signal/ci's `release-order.py check --grant-floors`, so a chart that pins an older notifier is refused. The other consumers' bumps (ds-api, ds-ingest, ds-pollers) have no ordering requirement.

Rollback: revert and cut a patch release; re-applying the previous `postgres-grants.sql` re-adds the membership (the roles Job is idempotent) and the ACL revert re-adds the commands on one restart. Nothing is dropped or migrated.

## v0.16.0 (2026-11-17)

Opaque ids, a break-cleared marker and the secret box's row-bound format, stage 1 (DS-534). A minor: eight additive migrations and a new public API in `ds-runtime`; nothing is removed or changed in place, and no migration is a contract migration.

- Add journeys.public_id, an opaque journey id (DS-534, stage 1) (#78): `public_id` is `j_` plus the 32 hex digits of `gen_random_uuid()` (34 characters, not derived from `id`), so a path segment is a legacy id exactly when it is all digits. The column is added nullable, its default is set after it exists (no table rewrite), existing rows are backfilled, and a `CHECK (public_id IS NOT NULL AND public_id ~ '^j_[0-9a-f]{32}$')` is added `NOT VALID` and then validated; `SET NOT NULL` is left out because the migration checks treat it as a contract migration, and it can follow later. The current api never names the column, so its inserts take the default and the migration is safe to apply ahead of the api.
- Add journey_breaks.cleared_at, a recovered-since-dismissal marker (#80): a nullable `timestamptz` with no default (a catalogue-only change), so existing rows stay NULL and behaviour is unchanged until the api reads it. The api stamps it on a dismissed break when it next finds the plan working again, and only a cleared dismissal stops holding a new break back for the same cause and leg.
- Add an opaque public_id to group_members (#79): a random id per (group, user) membership so the api can stop showing co-members each other's `users.id`. It is a stored random id (`replace(gen_random_uuid()::text, '-', '')`, no server secret to rotate), nullable with the default set before the backfill, a unique index built concurrently, then `CHECK (public_id IS NOT NULL) NOT VALID` and its validation. Existing api inserts do not name the column and keep working.
- Bind the secret box AAD to the row: v2 format, dual-read (DS-534 stage 1) (#81): additive API in `ds-runtime`: `Context::new(Column, row id)`, `KeyRing::open_in` (opens v1, ignoring the context, and v2), `KeyRing::seal_in`, `KeyRing::seal_as` and `KeyRing::with_write_format`. A v2 value's AAD is `distant-signal secret-box v2` plus the length-prefixed table, column and type-tagged row id; the version is the stored nonce's length (12 bytes is v1, 13 bytes, `0x02` plus the nonce, is v2). `DEFAULT_WRITE_FORMAT` is `Format::Legacy`, so nothing writes v2 yet: `seal` still writes v1 and `open` opens v1 only. New counter `distant_signal_secret_box_legacy_opens_total{purpose}` (`purpose` is `<table>.<column>`, registered at 0 for every known column by `KeyRing::parse`; `unscoped` for `open`). The plan for stages 1 to 4 is in docs/secret-box-aad.md.
- Date the cargo-deny ignores and bump the rust-ci pin (#85): every `[advisories] ignore` in deny.toml carries a reason and an expiry (RUSTSEC-2023-0071 expires 2027-05-17; the stale RUSTSEC-2026-0192 ignore is removed), and the `rust-ci.yml` pin moves to a Distant-Signal/ci commit with blocking cargo-deny advisories and an ignore-expiry check.
- Workflow and Renovate changes that were already on main at v0.15.1's tag and are not in its entry: `release.yml`'s `plan` job fails a tag whose commit is not reachable from `origin/main`, before anything is built (#77, first exercised by v0.15.1); renovate.json5 extends a pinned commit of Distant-Signal/ci's preset rather than its default branch (#82).

**Migrations** (8), in order, all additive and expand-only; they must ship together:
1. `20261117100000_journeys_public_id.sql`
2. `20261117100100_journeys_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`)
3. `20261117100200_journeys_public_id_validate.sql`
4. `20261117110000_journey_breaks_cleared_at.sql`
5. `20261117120000_group_members_public_id.sql`
6. `20261117120100_group_members_public_id_index.sql` (`-- no-transaction`, `CREATE UNIQUE INDEX CONCURRENTLY`)
7. `20261117120200_group_members_public_id_check.sql`
8. `20261117120300_group_members_public_id_check_validate.sql`

There are no `-- contract:` migrations. Production's latest applied migration is `20261116091100` once v0.15.0's index migrations are applied; the migrate hook applies every pending migration in order.
**Grants**: none (`db-grants.yaml` is unchanged; `journeys`, `journey_breaks` and `group_members` are granted by table, so the new columns need no grant change).

**Consumers**: bump `core-version` to v0.16.0 in ds-api, ds-workers, ds-ingest and ds-pollers. ds-deploy's `core-version`, vendored files and `migrate.image` must move to v0.16.0 before any consumer image built against this release is deployed: the migrate hook adds `journeys.public_id`, `group_members.public_id` and `journey_breaks.cleared_at`, and an image that reads them fails against a database without them. These depend on this release: ds-api #69 (cleared marker), #73 (opaque member ids) and #75 (opaque journey ids), ds-workers #41 (push links by opaque id), and the frontend PRs #295 and #296. The secret box stage 1a is additive and writes stay v1; its follow-up is stage 1b in ds-api (INSERT then UPDATE for the webhook secret, using `seal_in`) and ds-workers (`open_in`), before the write format can move to v2 (a nonce-check migration and a later release). Watch `distant_signal_secret_box_legacy_opens_total` for the v1 opens. Workflow notes: release.yml's tag-on-main check and the blocking-advisories ci pin need nothing from consumers.

## v0.15.1 (2026-11-17)

Review follow-ups (DS-534). A patch: no consumer constructs `ConsumerConfig` as a struct literal, so its new pub fields break nobody.

- Harden Darwin ordering guards, the ingest-stream transient delivery cap, metric label cardinality and decoder length bounds (#76): a Darwin upsert now escapes a stored future-stamped row and clamps the row `ts` to now plus 2 minutes (`FUTURE_SKEW`); `ConsumerConfig` gained pub fields `max_transient_deliveries` (default `Some(50)`) and `transient_stuck_deadline` (default 24h); `Handler::knows_schema` (default false) limits the metric schema labels until a schema is accepted; the decoder rejects a key or producer over 2048 bytes and a schema over 128 bytes as poison.

**Migrations**: none.
**Grants**: none (`db-grants.yaml` is unchanged).

**Consumers**: bump your ds-core pin to v0.15.1 (ds-ingest, ds-workers, ds-api, ds-pollers). ds-deploy's vendored grants and `migrate.image` do not move: there is no migration or grant change. Behaviour changes that arrive with the bump:
- Darwin writers (ds-ingest's ingest-writer, ds-api's schedule-ingest) see future-stamped rows replaced and row `ts` clamped to now plus 2 minutes.
- Stream consumers get the transient delivery cap (50 deliveries, 24h stuck deadline) by default; struct-literal construction of `ConsumerConfig` would break, and none exists in the consumer repositories.
- Follow-ups: ds-ingest can delete `heal_future_rows` and should override `knows_schema` in `WriterHandler`.

## v0.15.0 (2026-11-17)

Review fixes (DS-534). Minor because `ChangeOfIdentity` gained a pub field, a breaking Rust API change on 0.x.

- Fix ingest-stream, group restore, TRUST 0007 and GCP lifetime review findings (#69): the idle-consumer sweep decides on the smaller of `idle` and `inactive`; rejected rows are kept and their dead-letter write retried when it fails after commit; new `GroupCursor` and `restore_group_cursor` restore a consumer group to the last acked entry (`restore_group_position` is unchanged); `ChangeOfIdentity::revised_train_id` (`Option<String>`) and `identity_change()` carry a TRUST change of identity's new id (the field names come from the public Train Movements documentation; no captured fixture confirms them); the impersonated GCP token lifetime no longer subtracts request latency twice.
- Fix review findings in ds-store (TRUST state, Darwin, crosswalk) and fixed-link windows (#70): a duplicate TRUST movement no longer rewrites `train_current_state` (W1, refined by #73); `calls_for_trains` hides Darwin locations a newer schedule dropped (W2); `merge_services` keeps a schedule message with its own `ts` over a TS-only one (W3); the CORPUS JSON fallback no longer fills keys the XML left out when they are ambiguous (W4); `LinkWindow::new`, `fixed_links_from_where` and `fixed_link_between_where` read the day mask for the day past midnight (W5, signatures unchanged); the ignored Bank Holiday Running column is documented and pinned (W6).
- Fix the migrations, grants and run lock review findings (#71): `MIGRATOR` accepts a database migrated past the build (`ignore_missing`, known checksums still compared); contract migration headers must carry a `safe after core vX.Y.Z` floor (`check-migration-order.py --contract-headers`, run first by tag.yml; the four existing headers are exempted with their floors recorded); 12 `CREATE INDEX CONCURRENTLY` migrations index foreign keys that had no index on the child column; `RunLock::still_held()` and `ensure_held()` re-check the lock; `postgres-grants.sql` revokes group memberships `db-grants.yaml` no longer lists; the owner connection limit in `db-grants.yaml` now says 4.
- Fix matcher keyword boundaries, segment sharing and catalogue checks (#72): `match_keywords` and `excluded_keywords` match whole words (Unicode-aware, case-insensitive), so "LNER" no longer matches inside "vulnerable"; shared track and junctions at the listed stations move to shared segments (the lines matched do not change, the scope goes from `ExclusiveSegment` to `SharedSegment`); the validator checks line ids are unique and match their file names (`west-coast-main-line.toml` is now `lines/wcml.toml`) and gates segment sharing against `lines/segment-sharing-baseline.txt` (568 deferred cases that may only shrink); pass-through legs whose ends are no longer consecutive stop feeding `holds_place`.
- Let a newer or fuller duplicate movement update the current state (#73): a duplicate TRUST movement rewrites `train_current_state` when its event time is strictly newer, when it is `completed`, or when it has the same event time and carries more of `next_calling_point` and `eta_next`; a stored `completed` is never overwritten and an exact replay changes nothing.
- Lock the checksums of the 12 migrations from #71 (#74)

**Migrations** (12), all `CREATE INDEX CONCURRENTLY IF NOT EXISTS` in `-- no-transaction` files (index builds, no table rewrite): `20261116090000_train_notification_state_tracked_train_id_index.sql`, `20261116090100_journey_leg_notification_state_journey_leg_id_index.sql`, `20261116090200_groups_created_by_index.sql`, `20261116090300_group_trains_added_by_index.sql`, `20261116090400_group_invite_links_created_by_index.sql`, `20261116090500_custom_line_group_grants_granted_by_index.sql`, `20261116090600_group_journeys_added_by_index.sql`, `20261116090700_unlisted_links_created_by_index.sql`, `20261116090800_delegated_grants_user_id_index.sql`, `20261116090900_delegated_grant_confirmations_user_id_index.sql`, `20261116091000_personal_api_tokens_user_id_index.sql`, `20261116091100_delegated_deletions_grant_id_index.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it; the owner connection limit now says 4) and `postgres-grants.sql` step 2 now revokes group memberships the file no longer lists, for listed roles and for unlisted `distant_signal_*` roles; an unlisted role that owns nothing also loses its schema public grants. In the steady state there is nothing to revoke.

**Consumers**: bump your ds-core pin to v0.15.0; ds-deploy's vendored grants (`db-grants.yaml`, `postgres-grants.sql`) and `migrate.image` move to v0.15.0 too, so the 12 index migrations and the membership revokes apply. Behaviour changes that arrive with the bump:
- trust-consumer and trust-backlog-consumer: a change of identity now carries `revised_train_id` (use `identity_change()`); W1 and #73 change what the current-state write does for duplicate movements (ingest-writer too).
- movement-feed (ds-ingest) and enricher (ds-workers) may adopt `GroupCursor` and `restore_group_cursor` in place of `last_delivered_id`: call `delivered` per read id and `acked` after each XACK. Optional; `restore_group_position` still works.
- ds-api's planner gets the `LinkWindow` overnight weekday fix only once it bumps core (the call sites already pass the service date and running minute, so no code change is needed there); the api also reads the Darwin W2 filter, and darwin-relay the W3 merge change.
- `RunLock::ensure_held()` is available: ds-api's schedule-reference should call it between products or dates (a follow-up there).
- The aggregator (ds-workers) now sees whole-word matcher keywords, and "Also affects other lines on this route." appears where the catalogue's scope moved from `ExclusiveSegment` to `SharedSegment` (Thameslink core, Great Northern/Thameslink Cambridge, and the BCU, LLJ, SKI, LAN, CNF and DAR junctions; #72 lists them). The line id `wcml` is unchanged by the file rename.
- Everything else (ingest-stream idle sweep and dead-letter retry, GCP lifetime) is a fix with no consumer change.

## v0.14.5 (2026-11-13)

- Add train_service_labels and a delay context report (#67)
- Lock the checksum of the train_service_labels migration

**Migrations** (1): `20261113120000_train_service_labels.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

**Consumers**: bump your ds-core pin to v0.14.5. Additive only: a new internal table `train_service_labels` and its grants; nothing is narrowed and no consumer is deployed yet. ds-deploy's vendored grants and `migrate.image` move to v0.14.5 when a consumer needs the table.

## v0.14.4 (2026-11-12)

- Replace internal hostnames and paths in docs (#65)
- Add a rust-toolchain.toml (#64)
- Narrow the api to SID on delegated_deletions (#63): the api role loses UPDATE on `delegated_deletions` and keeps SELECT, INSERT and DELETE. The api never updates a row, and the `users(id)` ON UPDATE CASCADE needs no grant. No migration.

**Grants**: `db-grants.yaml` changed (the roles Job applies it).

**Migrations**: none.
**Consumers**: bump your ds-core pin to v0.14.4. ds-deploy must bump its vendored grants (`db-grants.yaml`, `postgres-grants.sql`) to v0.14.4 for the narrowing to apply. Rollback: a patch release restoring SELECT, INSERT, UPDATE and DELETE (SIUD) for the api on `delegated_deletions`; a release is never moved or deleted.

## v0.14.3 (2026-11-11)

- Release E of ingest phase 5: drop the distant_signal_app role (#60). The roles setup Job now retires it (`DROP OWNED BY`, then `DROP ROLE`), and refuses, failing the run and so the chart upgrade, while any session is connected as it or while it owns any object in any database. `observed/app_revokes` is gone from `db-grants.yaml` and `postgres-grants.sql`. `scripts/test-postgres-roles.py --check-app-retirement` proves the drop (CI's roles pass).

**Grants**: `db-grants.yaml` changed (the roles Job applies it).
**Roles**: the roles setup (`access/postgres-roles*`) changed.

**Migrations**: none.
**Consumers**: bump your ds-core pin to v0.14.3. ds-deploy's chart must be on the release E chart (its vendored roles setup and grants from v0.14.3) before Ranma-Config removes `postgresql.roles.app`; removing the value earlier leaves the old chart without its app role.

## v0.14.2 (2026-11-09)

- Add webhook_destinations for outbound webhooks (#57)
- Leave-by from the suggested plan for unpicked remind-me trains; notifier prunes the forward queue (#58)

**Migrations** (1): `20261109120000_webhook_destinations.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.14.1 (2026-11-08)

- Retry a failed incident chunk and text-changed publish (#55)

## v0.14.0 (2026-11-07)

- Drop the template legs' old unique key and let the notifier read day overrides (#52)
- Lock the checksum of the template legs' old key drop migration (#53)

**Migrations** (1): `20261107180000_journey_template_legs_drop_order_key.sql`
**Contract migrations**: `20261107180000_journey_template_legs_drop_order_key.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.13.0 (2026-11-07)

- Add day overrides for regular journeys (#49)
- Lock the checksums of the three day override migrations (#50)

**Migrations** (3): `20261107170000_day_overrides.sql`, `20261107170100_day_overrides_validate.sql`, `20261107170200_journey_template_legs_variant_key.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.12.0 (2026-11-07)

- Add recurrence patterns to regular journeys (#46)
- Lock the checksums of the two recurrence pattern migrations (#47)

**Migrations** (2): `20261107160000_recurrence_patterns.sql`, `20261107160100_recurrence_patterns_validate.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.11.0 (2026-11-07)

- Make an identical CORPUS redelivery a no-op (#42)
- Add time away and pause until for regular journeys (#41)
- Lock the checksums of the two CORPUS content hash migrations (#43)
- Lock the checksum of the time away migration (#44)

**Migrations** (3): `20261107140000_corpus_deliveries_content_sha256.sql`, `20261107140100_corpus_deliveries_content_sha256_validate.sql`, `20261107150000_time_away.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.10.0 (2026-11-06)

- Add ds_store::recurrence, the one rule for when a template is due (#39)

## v0.9.0 (2026-11-06)

- Add bank holidays, the division preference and the skip flag (#36)
- Lock the checksums of the two bank holidays migrations (#37)

**Migrations** (2): `20261106210000_bank_holidays.sql`, `20261106210100_bank_holidays_validate.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.8.1 (2026-11-06)

- Let the api read regular_journey_summaries for the account export (#34)

**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.8.0 (2026-11-06)

- Record each journey leg's final arrival on the leg (#29)
- Lock the checksums of the two leg final arrival migrations (#32)

**Migrations** (2): `20261106200000_journey_legs_final_arrival.sql`, `20261106200100_journey_legs_final_arrival_validate.sql`

## v0.7.0 (2026-11-06)

- Add leave-by buffers, preferences, push state and leave_by_sql (#26)
- Lock the checksums of the three leave-by migrations (#30)

**Migrations** (3): `20261106190000_leave_by.sql`, `20261106190100_leave_by_validate.sql`, `20261106190200_journeys_station_buffer.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.6.0 (2026-11-06)

- Add the regular plan columns and the plan sweep's advisory lock (#25)
- Lock the checksums of the two regular plan migrations (#27)

**Migrations** (2): `20261106184000_regular_plan.sql`, `20261106184100_regular_plan_validate.sql`

## v0.5.0 (2026-11-06)

- Build with Rust 1.99.0, keep the MSRV at 1.88 (#21)
- Add regular journey targets and pairs to journey_templates (#22)
- Lock the checksums of the five newest migrations (#23)

**Migrations** (3): `20261106130000_regular_journeys.sql`, `20261106130100_regular_journeys_validate.sql`, `20261106130200_journey_templates_paired_template_id.sql`

## v0.4.1 (2026-11-05)

- Irish Rail: a live-board freshness source and five live-code overrides (#17)

**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.4.0 (2026-11-05)

- Lock the v0.2.0 and v0.3.0 migration checksums; fix a flaky test (#16)
- Track Iarnród Éireann trains from the board history (#18)

**Migrations** (2): `20261106120000_ireland_train_tracking.sql`, `20261106120100_ireland_train_tracking_validate.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.3.0 (2026-11-05)

- Keep Iarnród Éireann board history by train (#14)

**Migrations** (1): `20261105120000_island_of_ireland_train_history.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.2.0 (2026-11-04)

- Join island-of-Ireland stations to live boards; keep line colours (#12)

**Migrations** (1): `20261104120000_island_of_ireland_live_codes.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.1.2 (2026-11-04)

- Point the contributing docs at guides that exist (#7)
- Run release-order.py from Distant-Signal/ci; name the daily scan (#8)
- Keep the last CORPUS JSON extract as a fallback under XML snapshots (#10)

## v0.1.1 (2026-11-04)

- Add users.discord_id and ON UPDATE CASCADE on every users(id) FK (#3)

**Migrations** (4): `20261104090000_users_discord_id.sql`, `20261104090100_users_discord_id_key.sql`, `20261104090200_users_fk_on_update_cascade.sql`, `20261104090300_users_fk_on_update_cascade_validate.sql`
**Grants**: `db-grants.yaml` changed (the roles Job applies it).

## v0.1.0 (2026-11-03)

- Extracted from the monorepo (`Distant-Signal/distant-signal` at
  `9e0fff16`) with its history: the core crates, the migrations through
  `20261103180000_personal_api_tokens_push_notified_at`, `db-grants.yaml`, the roles setup, the Redis ACL and the
  line catalogue (repo split spec §9, phase 4). The schema, grants and ACL
  are exactly those the monorepo last deployed with core v0.1.0.
