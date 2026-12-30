-- no-transaction
-- -------------------------------------------------------------------------
-- Finds the journey versions that have a train by its `trains` row, for the
-- view the next migration adds (`journey_version_trains`, DS-1369): a
-- version's leg names its train exactly by `trains_id` only, since its
-- `service_date` is the leg's date and can be a day after the train's.
-- Legs with no train are left out, as the view leaves them out.
--
-- CONCURRENTLY and alone in its file: see
-- crates/ds-store/tests/migration_index_locking.rs.
-- -------------------------------------------------------------------------

CREATE INDEX CONCURRENTLY IF NOT EXISTS journey_revision_legs_trains_id
    ON journey_revision_legs (trains_id) WHERE trains_id IS NOT NULL;
