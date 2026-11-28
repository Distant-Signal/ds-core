SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Validates the CHECK 20261128110000_users_change_extra_minutes.sql added
-- NOT VALID. VALIDATE CONSTRAINT takes SHARE UPDATE EXCLUSIVE on users
-- (reads and writes carry on). Every existing row holds the default 0, so
-- none can fail.
-- -------------------------------------------------------------------------

ALTER TABLE users VALIDATE CONSTRAINT users_change_extra_minutes_check;
