SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- When a session's user last authenticated (DS-1385).
-- `sessions.created_at` is when the session began. The login service has its
-- own, sometimes earlier, time for when the user last authenticated: the ID
-- token's `auth_time`. This column is for keeping that one. The api, its only
-- writer, reads and writes it from a later release.
--
-- NULL means not known, never "now": for sessions made before this, by an api
-- built before it, or when the login service gave no time. A reader has to
-- count it as not recent.
--
-- Expand-only: a nullable column with no default (catalog only, no rewrite,
-- no backfill: there is nothing to fill it from). Services built before this
-- migration never name it.
--
-- No grants change: sessions is already api SIUD table-wide, and no other
-- role has it.
-- -------------------------------------------------------------------------

ALTER TABLE sessions ADD COLUMN authenticated_at TIMESTAMPTZ;

COMMENT ON COLUMN sessions.authenticated_at IS
    'When the user last authenticated at the login service (the ID token''s auth_time). NULL: not known; never read it as recent.';
