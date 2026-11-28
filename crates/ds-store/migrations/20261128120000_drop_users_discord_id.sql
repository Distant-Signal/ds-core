-- contract: users.discord_id and its unique partial index users_discord_id_key (code stopped using it in Distant-Signal/ds-api#138; safe after core v0.18.6)
-- -------------------------------------------------------------------------
-- Drops users.discord_id (20261104090000) and users_discord_id_key
-- (20261104090100) (DS-638).
--
-- The column held a Discord account id for account continuity across the
-- move to the `ds-sso` login service. Continuity is off in production
-- (2026-11-28), 20261128100000 cleared every stored value (0 of 7 users
-- hold one), and ds-api#138 removed every read and write of the column.
--
-- Ship only once no api older than ds-api#138 runs: an older api selects
-- and writes users.discord_id, so every login would fail with 42703 once
-- the column is gone. The floor is v0.18.6, the core the first api without
-- the column was built against (its `core-version` label); tag.yml refuses
-- the tag until the deployed chart pins only images at or above it.
--
-- Nothing else depends on the column: no view, function, trigger or
-- foreign key mentions it, and db-grants.yaml grants `users` table-wide
-- (api) or by an explicit column list that omits it (notifier), so no
-- grant changes. The account export (`to_jsonb(u)`) loses its always-null
-- `discord_id` key.
--
-- The index goes first, explicitly: DROP COLUMN would drop it anyway, but
-- the statement then names what is going. DROP INDEX is not CONCURRENTLY:
-- the index is partial over a column with no values, on a 7-row table, so
-- the brief ACCESS EXCLUSIVE locks (both bounded by lock_timeout) are
-- harmless. DROP COLUMN is a catalog change with no table rewrite.
-- Idempotent: both statements are guarded.
-- -------------------------------------------------------------------------
SET LOCAL lock_timeout = '5s';

DROP INDEX IF EXISTS users_discord_id_key;

ALTER TABLE users DROP COLUMN IF EXISTS discord_id;
