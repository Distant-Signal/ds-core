SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- users.change_extra_minutes (DS-638): the extra minutes a user allows to
-- change trains, added to the required change time on their own journeys.
--
-- Expand-only. The column has a constant default and NOT NULL, so on
-- PostgreSQL 11 and later (CI and production run 18) ADD COLUMN changes the
-- catalog only and rewrites no row; its brief ACCESS EXCLUSIVE on `users` is
-- bounded by the 5 s lock_timeout. The CHECK is added NOT VALID (it checks
-- every new write at once, and no row can fail it: each holds 0) and is
-- validated by 20261128110100. Old code never reads or writes the column.
-- -------------------------------------------------------------------------

ALTER TABLE users ADD COLUMN change_extra_minutes SMALLINT NOT NULL DEFAULT 0;
ALTER TABLE users
    ADD CONSTRAINT users_change_extra_minutes_check
    CHECK (change_extra_minutes BETWEEN 0 AND 30) NOT VALID;

COMMENT ON COLUMN users.change_extra_minutes IS
    'Extra minutes the user allows to change trains, added to the required change time on their own journeys; a bare number, no stated reason (DS-638)';
