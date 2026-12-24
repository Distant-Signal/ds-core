-- no-transaction
-- -------------------------------------------------------------------------
-- A station-first index on darwin_calls, whose primary key leads with rid:
-- the Darwin-derived station sample (ds_store::darwin_samples) reads every
-- sampled station's next departures once a cycle, which without it scans the
-- whole table. Public departures only (ptd).
--
-- Cost to writes: a train status update changes none of these columns, so
-- one that fits on its page stays HOT. About a quarter of darwin_calls
-- updates already move page, and each of those now writes an entry here too:
-- with the terminating-arrivals index (the next migration), an estimated
-- million extra index writes a day.
--
-- CONCURRENTLY and alone in its file: see
-- crates/ds-store/tests/migration_index_locking.rs. A build that times out
-- on a lock or is interrupted leaves an INVALID index, which
-- `ds_store::migrate` drops before every attempt, its own lock-timeout
-- retries included (crates/ds-store/src/migrate.rs).
-- -------------------------------------------------------------------------

CREATE INDEX CONCURRENTLY IF NOT EXISTS darwin_calls_tiploc_ssd_ptd
    ON darwin_calls (tiploc, ssd, ptd) WHERE ptd IS NOT NULL;
