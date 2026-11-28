SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Clear the stored Discord ids (DS-638).
--
-- users.discord_id (20261104090000) held a Discord account id for account
-- continuity across the move to the `ds-sso` login service. Continuity is
-- off in production (the api's SSO_DISCORD_ID_CLAIM and
-- SSO_PRIMARY_SUB_CLAIM are unset on 2026-11-28): the api no longer writes
-- the column and no longer reads it to match a login. A value nothing uses
-- is personal data DS has no reason to keep, so this clears it.
--
-- Data only, no contract header: the checker's "destructive" list is DDL
-- (drops, renames, type changes, SET NOT NULL) and this changes no schema.
-- The column and its unique partial index (users_discord_id_key, 20261104090100)
-- stay; a later contract migration drops them once the api code that
-- mentions them is gone.
--
-- Idempotent: it touches only rows that still hold a value, so a second run
-- changes nothing. No batching: on 2026-11-28 production had 7 users, 2 with
-- a value, and the row locks are held only on the rows changed. Rows
-- already NULL are not in the partial index and stay untouched.
-- -------------------------------------------------------------------------

UPDATE users SET discord_id = NULL WHERE discord_id IS NOT NULL;
