SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- reclaim_publish_keys(table): give back the disk a publish's key churn
-- left in one schedule publish staging table (DS-638).
--
-- The two `*_publish_keys` tables are UNLOGGED scratch space: a publish
-- stages one key per row it carries and the final chunk deletes them again
-- (20260926183000_schedule_publish_keys.sql). A publish stages hundreds of
-- millions of keys in all, and DELETE leaves dead index entries: Postgres
-- reuses the btree pages but never shrinks the file, so on 2026-12-01 the
-- two `*_publish_keys_probe` indexes grew the database by 3.2 GB while the
-- tables held 0 rows. TRUNCATE hands the files back at once (new, empty
-- relfilenodes for the heap and its indexes).
--
-- Safe because the tables hold no durable data (UNLOGGED: crash recovery
-- already empties them, and the publish protocol fails closed on missing
-- keys), and because this only truncates when nothing else can be using
-- them: it takes ACCESS EXCLUSIVE with NOWAIT, which conflicts with the
-- ROW EXCLUSIVE lock every other publish chunk holds on the table until its
-- commit, so a lock it cannot get means a publish is in flight and it
-- returns false without touching anything; and with the lock held it
-- truncates only if no row at all is left (another publish's committed keys
-- are kept). It never waits, so it cannot deadlock with a chunk.
--
-- SECURITY DEFINER like analyze_publish_keys, so the app role needs no
-- TRUNCATE privilege (nobody but the owner has it, db-grants.yaml). Only the
-- two named tables, schema-qualified, with a fixed search_path. Returns
-- whether it truncated. The publish calls it in its own short transaction
-- right after a final chunk commits (not inside that chunk, so the ACCESS
-- EXCLUSIVE lock is held only for the TRUNCATE itself), ignoring failure.
-- -------------------------------------------------------------------------
CREATE FUNCTION reclaim_publish_keys(target text)
RETURNS boolean
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $$
DECLARE
    leftover boolean;
BEGIN
    IF target = 'schedule_destination_departures_publish_keys' THEN
        BEGIN
            LOCK TABLE public.schedule_destination_departures_publish_keys
                IN ACCESS EXCLUSIVE MODE NOWAIT;
        EXCEPTION WHEN lock_not_available THEN
            RETURN false;
        END;
        SELECT EXISTS (SELECT 1 FROM public.schedule_destination_departures_publish_keys)
            INTO leftover;
        IF leftover THEN
            RETURN false;
        END IF;
        TRUNCATE public.schedule_destination_departures_publish_keys;
    ELSIF target = 'schedule_calling_points_full_publish_keys' THEN
        BEGIN
            LOCK TABLE public.schedule_calling_points_full_publish_keys
                IN ACCESS EXCLUSIVE MODE NOWAIT;
        EXCEPTION WHEN lock_not_available THEN
            RETURN false;
        END;
        SELECT EXISTS (SELECT 1 FROM public.schedule_calling_points_full_publish_keys)
            INTO leftover;
        IF leftover THEN
            RETURN false;
        END IF;
        TRUNCATE public.schedule_calling_points_full_publish_keys;
    ELSE
        RAISE EXCEPTION 'reclaim_publish_keys: % is not a publish staging table', target
            USING ERRCODE = 'invalid_parameter_value';
    END IF;
    RETURN true;
END
$$;

REVOKE ALL ON FUNCTION reclaim_publish_keys(text) FROM PUBLIC;
