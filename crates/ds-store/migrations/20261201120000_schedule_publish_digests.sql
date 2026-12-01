SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Per-date content digests for the schedule publish (DS-638).
--
-- WHY. schedule-reference publishes twice a day through the diff protocol
-- (`ds_store::schedule`'s `SchedulePublishPart`): the main tables only see
-- the ~1% of rows that changed, but every publish still stages the keys of
-- every row of the whole 61-day window in the unlogged `*_publish_keys`
-- tables and probes the stored copy of each row, whatever changed. A
-- publisher that can tell a service date's rows are byte-identical to the
-- ones it published last time can skip that date entirely.
--
-- WHAT. One row per (product, service_date): a SHA-256 over the date's
-- resolved row stream, written by the final chunk of the date's publish in
-- the same transaction as the diff-delete, so a stored digest means "this
-- exact row stream was published completely". The digest covers a publisher
-- version constant and the product name, so a code change invalidates it
-- (`ds_store::schedule::digests`). Any writer other than the publisher that
-- changes a published date's rows must call `clear_digest`. Rows for
-- expired dates are removed by `prune_digests_before`.
--
-- Used only when the publisher's skip-unchanged-dates option is on (off by
-- default); with it off the table is never touched. Expand-only: a new
-- table nothing reads until a service opts in.
--
-- `product` is the publish product's table name (`schedule_destination_
-- departures`, `schedule_calling_points_full`); `publish_id` is the id of
-- the publish that wrote the digest (the staging tables' TEXT id).
-- -------------------------------------------------------------------------

CREATE TABLE schedule_publish_digests (
    product      TEXT        NOT NULL,
    service_date DATE        NOT NULL,
    digest       BYTEA       NOT NULL,
    publish_id   TEXT        NOT NULL,
    published_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (product, service_date),
    CONSTRAINT schedule_publish_digests_digest_len CHECK (octet_length(digest) = 32)
);
