SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Every train in any version of a journey (DS-1369): the trains of the
-- current legs, and those of every version `journey_revisions` keeps.
--
-- Retention holds a train's data while a journey needs it, but it looked at
-- the current legs only, so the data of a train someone was moved off was
-- deleted within days. The aggregator's prunes and the writer's prune of the
-- Irish train history read this instead.
--
-- The date is the train's own, from its `trains` row. A leg's
-- `service_date` can be a day later: a night train that started on the 12th
-- and was boarded at 00:30 on the 13th is on a leg dated the 13th. It is
-- used only when the version's `trains` row has gone and nothing else is
-- known. For a night train such a pair can be a day late, and then holds the
-- next night's run instead of the right one.
--
-- Two columns, the train and its date, and each pair once however many
-- journeys have it: its rows say that some journey has the train, not whose
-- or which, or how many do. (EXPLAIN ANALYZE shows a reader how many rows
-- went in, but still not whose.) Its readers have no grant on
-- `journey_revisions` or `journey_revision_legs`. An ordinary view, as the
-- `ingest_*` ones are (20261009144000): it runs with the owner's
-- privileges, so SELECT on it is the whole grant.
--
-- A pair goes when the last journey with it is deleted: a version goes with
-- its journey (ON DELETE CASCADE).
--
-- Expand only: nothing reads it until a service's image does.
-- -------------------------------------------------------------------------

CREATE VIEW journey_version_trains AS
SELECT t.train_uid, t.service_date
FROM journey_legs jl
JOIN train_subscriptions ts ON ts.id = jl.train_subscription_id
JOIN trains t ON t.id = ts.trains_id
UNION
SELECT t.train_uid, t.service_date
FROM journey_revision_legs rl
JOIN trains t ON t.id = rl.trains_id
UNION
SELECT rl.train_uid, rl.service_date
FROM journey_revision_legs rl
WHERE rl.train_uid IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM trains t WHERE t.id = rl.trains_id);

COMMENT ON VIEW journey_version_trains IS
    'Each train and service date in the current or any earlier version of a journey, once (DS-1369). Its rows hold no user, journey or count.';
