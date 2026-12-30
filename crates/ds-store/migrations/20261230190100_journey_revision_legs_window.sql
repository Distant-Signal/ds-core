SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- The time window of a version's leg (DS-1370). A leg can be a window ("a
-- train between 08:00 and 09:00") instead of a train, and a changed window
-- left no trace: `journey_revision_legs` kept the stations and the date only.
-- The same four columns as `journey_legs`, copied when a version is written.
--
-- NULL on every version written before the api fills them, so NULL on a leg
-- with no train means "not recorded", not "no window".
--
-- Expand only: nullable columns with no default change the catalog only.
-- -------------------------------------------------------------------------

ALTER TABLE journey_revision_legs
    ADD COLUMN depart_after  TIME,
    ADD COLUMN depart_before TIME,
    ADD COLUMN arrive_after  TIME,
    ADD COLUMN arrive_before TIME;

COMMENT ON COLUMN journey_revision_legs.depart_after IS
    'The leg''s time window, with the three columns after it, as journey_legs had it. All NULL on a trainless leg: not recorded.';
