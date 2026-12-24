SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- The calls a train leg was picked for (DS-987).
-- A train can call twice at a leg's origin or destination. Nothing on a leg
-- names the call that was picked, so it has to be worked out from the
-- timetable and what the user searched for. These columns are for keeping
-- it: the timetabled departure of the origin call and the timetabled
-- arrival of the destination call, as they stood when the train was picked.
-- Nothing reads or writes them yet.
--
-- They identify a call; they are not live times and must not be shown or
-- used as such. The train's timetable can change after they are written, so
-- a reader has to match them to the train's current calls, and work the
-- call out as for NULL when none is clearly the one.
--
-- journey_revision_legs has columns with the same names that do not record
-- the call picked. When this was written, the api filled those from the
-- timetable's first call at the origin (else the subscription's pinned
-- departure) and its last call at the destination, so on a train that calls
-- twice they can be the times of other calls than these.
--
-- They are for `kind = 'train'` legs; untracked legs have planned_departure
-- and planned_arrival.
--
-- Expand-only: two nullable columns with no default (catalog only, no
-- rewrite, no backfill) and a CHECK added NOT VALID, validated by
-- 20261224200100_journey_legs_booked_call_validate.sql. Services built
-- before this migration never name the columns. Their inserts leave NULL and
-- their updates leave both as they are, so the CHECK cannot fail one of
-- their writes, but one that gives a leg another train, or none, leaves the
-- old train's times behind. The CHECK does not test `kind` or require both
-- columns, which such an update could break.
--
-- No grants change: journey_legs is already api SIUD and notifier SIU
-- table-wide; the aggregator's and writer's grants are column-limited and
-- do not cover them.
-- -------------------------------------------------------------------------

ALTER TABLE journey_legs
    -- Timetabled departure of the origin call picked. NULL: not recorded.
    ADD COLUMN booked_departure TIMESTAMPTZ,
    -- Timetabled arrival of the destination call picked. NULL: not
    -- recorded.
    ADD COLUMN booked_arrival   TIMESTAMPTZ;

ALTER TABLE journey_legs
    ADD CONSTRAINT journey_legs_booked_call_check CHECK (
        booked_arrival >= booked_departure
    ) NOT VALID;

COMMENT ON COLUMN journey_legs.booked_departure IS
    'Timetabled departure of the origin call picked for this leg, as it stood when picked. Not a live time.';
COMMENT ON COLUMN journey_legs.booked_arrival IS
    'Timetabled arrival of the destination call picked for this leg, as it stood when picked. Not a live time.';
