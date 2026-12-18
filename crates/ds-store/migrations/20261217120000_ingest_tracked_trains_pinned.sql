SET LOCAL lock_timeout = '5s';

-- trust-consumer's reference set gains `pinned` (DS-980): whether a journey
-- leg is bound to the subscription. The consumer stores the verbatim TRUST
-- body (`train_movement_events.raw_body`) only for a pinned train, and it
-- has no grant on `journey_legs`, so the view answers it (an ordinary view,
-- run with the owner's privileges; it still exposes no user id).
--
-- Expand only: `CREATE OR REPLACE VIEW` appends the column, the existing
-- ones keep their order and types, so an older reader's SELECT is unchanged.
CREATE OR REPLACE VIEW ingest_active_tracked_trains AS
SELECT tt.id, tt.service_date, tt.pin_origin_crs, tt.pin_scheduled_departure,
       tt.resolution_status, tr.train_uid, tr.train_id, tt.trains_id,
       tr.destination_crs,
       EXISTS (
           SELECT 1 FROM journey_legs jl
           WHERE jl.train_subscription_id = tt.id
       ) AS pinned
FROM train_subscriptions tt
LEFT JOIN trains tr ON tr.id = tt.trains_id
LEFT JOIN train_current_state cs ON cs.trains_id = tt.trains_id
WHERE tt.resolution_status != 'unresolved'
  AND tt.service_date >= CURRENT_DATE - INTERVAL '2 days'
  AND tt.service_date <= CURRENT_DATE + INTERVAL '1 day'
  AND (cs.status IS NULL OR cs.status NOT IN ('completed', 'cancelled'))
  AND NOT EXISTS (
      SELECT 1 FROM schedule_services ss
      WHERE ss.service_date = tr.service_date AND ss.uid = tr.train_uid
        AND ss.mode <> 'train');
