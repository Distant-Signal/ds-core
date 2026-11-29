SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- trust_event_backlog.loc_stanox: the raw TRUST STANOX a Movement was
-- reported at (DS-830).
--
-- The backlog stored only the already-translated `crs`, so
-- `trust-backlog-consumer` dropped a Movement whose STANOX is unmapped or
-- ambiguous: a train tracked late lost those earlier calls. The consumer now
-- stores such a row with a NULL `crs` and its STANOX here, and the replay
-- carries the STANOX onto `train_movement_events.loc_stanox`.
--
-- Expand-only: nullable, no default, no backfill (rows written before this
-- column existed stay NULL; the STANOX was never kept), so ADD COLUMN is a
-- catalog-only change whose brief ACCESS EXCLUSIVE on `trust_event_backlog`
-- is bounded by the 5 s lock_timeout. Old code neither reads nor writes it,
-- and the table's grants are table-level, so no grant changes. No index: the
-- column is only read with its row, never searched.
-- -------------------------------------------------------------------------
ALTER TABLE trust_event_backlog ADD COLUMN IF NOT EXISTS loc_stanox TEXT;

COMMENT ON COLUMN trust_event_backlog.loc_stanox IS
    'The raw TRUST STANOX a Movement was reported at, stored whether or not stanox_crs maps it (crs is NULL when it does not). NULL for non-Movement rows and rows stored before DS-830.';
