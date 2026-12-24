-- no-transaction
-- -------------------------------------------------------------------------
-- The terminating half of the station-first pair: calls with a public
-- arrival and no public departure (a train ending there, or set down only),
-- which darwin_calls_tiploc_ssd_ptd does not hold. For the late trains
-- arrivals board (ds-api).
--
-- As the departures index: CONCURRENTLY, alone in its file, and no live
-- column in the key or predicate.
-- -------------------------------------------------------------------------

CREATE INDEX CONCURRENTLY IF NOT EXISTS darwin_calls_tiploc_ssd_pta_terminating
    ON darwin_calls (tiploc, ssd, pta) WHERE pta IS NOT NULL AND ptd IS NULL;
