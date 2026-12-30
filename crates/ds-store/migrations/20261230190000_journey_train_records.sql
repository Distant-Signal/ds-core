SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- What each train of a journey really did, kept with the journey (DS-1370).
--
-- `journey_revisions` keeps every version of a journey's plan, but what
-- happened to its trains is only in the shared train tables, which have
-- their own retention. One row here is one train of one journey: the train
-- of a current leg or of any earlier version's. It is keyed by the train,
-- not by the version, so a train in four versions is stored once. A leg's
-- own delay is worked out when it is read, since two versions can use
-- different stops of one train.
--
--   trains_id    which train: `journey_revision_legs.trains_id`, which is how
--                a version's leg finds this row. A plain value, not a foreign
--                key: a row must outlive the train's, and `trains` ids are not
--                reused.
--   service_date the train's own date, from its `trains` row (or that row's
--                copy in the archive). Never a leg's `service_date`, which is
--                a day later for a night train boarded after midnight and
--                would name the next night's run. NULL when only the plan is
--                known (`not_kept`).
--   state        following  the train has not finished yet;
--                final      it has, and `record` won't change;
--                not_kept   the plan is known but nothing of the train is:
--                           `record` is NULL. Never a guess.
--   provenance   recorded   written while the train's data was live;
--                rebuilt    put together afterwards for a change made before
--                           this table was in use. A rebuilt row never
--                           becomes a recorded one, and readers must say so.
--   sources      the feeds `record` was made from. Station boards are not one:
--                their licence allows at most 300 days, and a row lives as
--                long as its journey, so nothing from a board goes in here.
--   missing      what was not kept, so a reader can say it instead of
--                showing a gap.
--   record       one JSON object with its version in `v`: per stop the
--                booked and actual times, the last forecast, the platforms and
--                whether it was cancelled, plus the train's status and any
--                cancellation reason. The api defines it.
--
-- Personal data: when and where somebody travelled. Only the api may read or
-- write it. It goes with the journey (ON DELETE CASCADE), so with the
-- account too.
--
-- Expand only: a new table nothing reads or writes yet. Its foreign key takes
-- a brief SHARE ROW EXCLUSIVE lock on `journeys`, under the 5 s lock_timeout.
-- -------------------------------------------------------------------------

CREATE TABLE journey_train_records (
    journey_id   BIGINT      NOT NULL REFERENCES journeys (id) ON DELETE CASCADE,
    trains_id    BIGINT      NOT NULL,
    train_uid    TEXT        NOT NULL,
    service_date DATE,
    state        TEXT        NOT NULL,
    provenance   TEXT        NOT NULL,
    sources      TEXT[]      NOT NULL DEFAULT '{}',
    missing      TEXT[]      NOT NULL DEFAULT '{}',
    record       JSONB,
    -- When `record` was last written, or `not_kept` decided.
    captured_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- When the row became final; NULL until then.
    completed_at TIMESTAMPTZ,
    PRIMARY KEY (journey_id, trains_id),
    CONSTRAINT journey_train_records_state_check
        CHECK (state IN ('following', 'final', 'not_kept')),
    CONSTRAINT journey_train_records_provenance_check
        CHECK (provenance IN ('recorded', 'rebuilt')),
    CONSTRAINT journey_train_records_sources_check
        CHECK (sources <@ ARRAY['trust', 'darwin', 'timetable', 'archive']),
    CONSTRAINT journey_train_records_missing_check
        CHECK (missing <@ ARRAY[
            'timetable', 'actual_times', 'forecasts', 'platforms', 'reasons'
        ]),
    CONSTRAINT journey_train_records_service_date_check
        CHECK (state = 'not_kept' OR service_date IS NOT NULL),
    -- `record` is there exactly when something was kept. IS TRUE: a CHECK
    -- passes on NULL.
    CONSTRAINT journey_train_records_record_check
        CHECK (CASE WHEN state = 'not_kept' THEN record IS NULL
                    ELSE (jsonb_typeof(record) = 'object' AND record ? 'v') IS TRUE END),
    CONSTRAINT journey_train_records_completed_check
        CHECK ((state = 'final') = (completed_at IS NOT NULL))
);

-- The trains still to follow, oldest first: the api's hourly pass.
CREATE INDEX journey_train_records_following
    ON journey_train_records (service_date) WHERE state = 'following';

COMMENT ON TABLE journey_train_records IS
    'One train of one journey, in its current or any earlier version: what it really did (DS-1370). Personal data, deleted with the journey. Never holds station board data.';
COMMENT ON COLUMN journey_train_records.service_date IS
    'The train''s own date, from its trains row or the archived copy. Never a leg''s service_date, which can be a day later.';
COMMENT ON COLUMN journey_train_records.provenance IS
    'recorded: written while the data was live. rebuilt: put together afterwards; never changed to recorded, and shown as rebuilt.';
