SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- The station boards to poll for trains someone was moved off (DS-1370).
--
-- The two views listed the stops of tracked trains only, so a train's boards
-- stopped being polled once nobody tracked it, and its last forecasts were
-- lost with them. Now they also list the stops an earlier version of a
-- journey had on a train, while its `journey_train_records` row is
-- `following`. That row is the api's decision to keep the version, so a train
-- changed in advance adds nothing, and until the api writes rows the views
-- list what they did.
--
-- The train and its date come from the `trains` row, never from the leg's
-- date, which is a day later for a night train boarded after midnight.
--
-- The new last column, `current_journey`, is false for a stop only an earlier
-- version has, so the poller can serve the others first. A stop both have is
-- one row, and true. Still no user or journey id.
--
-- Expand only: CREATE OR REPLACE keeps the grants and the existing columns,
-- and a reader that names its columns sees no change.
-- -------------------------------------------------------------------------

CREATE OR REPLACE VIEW ingest_tracked_stop_targets AS
WITH listed AS (
    SELECT tr.id AS trains_id, tr.train_uid, tr.service_date, UPPER(TRIM(u.crs)) AS crs,
           TRUE AS current_journey
    FROM train_subscriptions ts
    JOIN trains tr ON tr.id = ts.trains_id
    LEFT JOIN journey_legs jl ON jl.train_subscription_id = ts.id
    CROSS JOIN LATERAL (
        VALUES (ts.pin_origin_crs), (ts.pin_destination_crs),
               (jl.origin_crs), (jl.destination_crs)
    ) AS u(crs)
    WHERE u.crs IS NOT NULL
      AND tr.service_date >= CURRENT_DATE - 1
      AND tr.service_date <= CURRENT_DATE + 1
    UNION ALL
    SELECT tr.id, tr.train_uid, tr.service_date, UPPER(TRIM(u.crs)), FALSE
    FROM journey_train_records r
    JOIN trains tr ON tr.id = r.trains_id
    JOIN journey_revisions jr ON jr.journey_id = r.journey_id
    JOIN journey_revision_legs rl
      ON rl.revision_id = jr.id
     AND rl.trains_id = r.trains_id
    CROSS JOIN LATERAL (
        VALUES (rl.origin_crs), (rl.destination_crs)
    ) AS u(crs)
    WHERE r.state = 'following'
      AND u.crs IS NOT NULL
      AND tr.service_date >= CURRENT_DATE - 1
      AND tr.service_date <= CURRENT_DATE + 1
),
stops AS (
    SELECT trains_id, train_uid, service_date, crs, bool_or(current_journey) AS current_journey
    FROM listed
    GROUP BY trains_id, train_uid, service_date, crs
),
crosswalk AS (
    SELECT DISTINCT ON (tiploc) tiploc, UPPER(crs) AS crs FROM (
        SELECT tiploc, crs, 1 AS priority FROM tiploc_crs
        UNION ALL
        SELECT tiploc, crs, 2 AS priority FROM stanox_crs
    ) merged
    ORDER BY tiploc, priority
)
SELECT s.train_uid, s.service_date, s.crs,
       ((c.service_date + c.day_offset
         + CASE WHEN c.booked_arrival IS NOT NULL
                     AND c.booked_departure < c.booked_arrival THEN 1 ELSE 0 END
         + COALESCE(c.public_departure, c.booked_departure))
        AT TIME ZONE 'Europe/London') AS departs_at,
       s.current_journey
FROM stops s
JOIN schedule_calling_points_full c
  ON c.service_date = s.service_date AND c.uid = s.train_uid
JOIN crosswalk x ON x.tiploc = UPPER(TRIM(c.tiploc)) AND x.crs = s.crs
LEFT JOIN train_current_state cs ON cs.trains_id = s.trains_id
WHERE c.booked_departure IS NOT NULL
  AND (cs.status IS NULL OR cs.status NOT IN ('completed', 'cancelled'));

CREATE OR REPLACE VIEW ingest_tracked_stop_arrival_targets AS
WITH listed AS (
    SELECT tr.id AS trains_id, tr.train_uid, tr.service_date, UPPER(TRIM(u.crs)) AS crs,
           TRUE AS current_journey
    FROM train_subscriptions ts
    JOIN trains tr ON tr.id = ts.trains_id
    LEFT JOIN journey_legs jl ON jl.train_subscription_id = ts.id
    CROSS JOIN LATERAL (
        VALUES (ts.pin_destination_crs), (jl.destination_crs)
    ) AS u(crs)
    WHERE u.crs IS NOT NULL
      AND tr.service_date >= CURRENT_DATE - 1
      AND tr.service_date <= CURRENT_DATE + 1
    UNION ALL
    SELECT tr.id, tr.train_uid, tr.service_date, UPPER(TRIM(u.crs)), FALSE
    FROM journey_train_records r
    JOIN trains tr ON tr.id = r.trains_id
    JOIN journey_revisions jr ON jr.journey_id = r.journey_id
    JOIN journey_revision_legs rl
      ON rl.revision_id = jr.id
     AND rl.trains_id = r.trains_id
    CROSS JOIN LATERAL (
        VALUES (rl.destination_crs)
    ) AS u(crs)
    WHERE r.state = 'following'
      AND u.crs IS NOT NULL
      AND tr.service_date >= CURRENT_DATE - 1
      AND tr.service_date <= CURRENT_DATE + 1
),
stops AS (
    SELECT trains_id, train_uid, service_date, crs, bool_or(current_journey) AS current_journey
    FROM listed
    GROUP BY trains_id, train_uid, service_date, crs
),
crosswalk AS (
    SELECT DISTINCT ON (tiploc) tiploc, UPPER(crs) AS crs FROM (
        SELECT tiploc, crs, 1 AS priority FROM tiploc_crs
        UNION ALL
        SELECT tiploc, crs, 2 AS priority FROM stanox_crs
    ) merged
    ORDER BY tiploc, priority
)
SELECT s.train_uid, s.service_date, s.crs,
       ((c.service_date + c.day_offset + COALESCE(c.public_arrival, c.booked_arrival))
        AT TIME ZONE 'Europe/London') AS arrives_at,
       s.current_journey
FROM stops s
JOIN schedule_calling_points_full c
  ON c.service_date = s.service_date AND c.uid = s.train_uid
JOIN crosswalk x ON x.tiploc = UPPER(TRIM(c.tiploc)) AND x.crs = s.crs
LEFT JOIN train_current_state cs ON cs.trains_id = s.trains_id
WHERE c.booked_arrival IS NOT NULL
  AND (cs.status IS NULL OR cs.status NOT IN ('completed', 'cancelled'));
