-- no-transaction
-- -------------------------------------------------------------------------
-- Finds the journey versions a train is in, for the view the next migration
-- adds (`journey_version_trains`, DS-1369), of trains whose `trains` row has
-- gone: the retention prunes read it by service date range, the Irish train
-- history's by one train and date.
-- Legs with no train (Tube, bus, walk, or not matched yet) are left out, as
-- the view leaves them out.
--
-- Cost to writes: one entry per train leg of a version, written when the
-- version is.
--
-- CONCURRENTLY and alone in its file: see
-- crates/ds-store/tests/migration_index_locking.rs.
-- -------------------------------------------------------------------------

CREATE INDEX CONCURRENTLY IF NOT EXISTS journey_revision_legs_service_date_train_uid
    ON journey_revision_legs (service_date, train_uid) WHERE train_uid IS NOT NULL;
