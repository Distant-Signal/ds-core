SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Validates the CHECK 20261224200000_journey_legs_booked_call.sql added NOT
-- VALID. VALIDATE CONSTRAINT takes SHARE UPDATE EXCLUSIVE on journey_legs
-- (reads and writes carry on). Rows from before that migration have NULL in
-- both columns, which passes, and the CHECK has applied to every write
-- since, so no row can fail.
-- -------------------------------------------------------------------------

ALTER TABLE journey_legs VALIDATE CONSTRAINT journey_legs_booked_call_check;
