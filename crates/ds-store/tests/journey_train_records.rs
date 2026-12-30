//! `20261230190000_journey_train_records.sql` against a real Postgres
//! (DS-1370): what the table refuses, that a row goes with its journey and
//! its account, and that the board polling views list an earlier version's
//! stops only while its record is `following`. Every write runs in a transaction that is rolled back.
//!
//! ```text
//! DATABASE_URL=postgres://... cargo test -p ds-store --test journey_train_records \
//!     -- --ignored --test-threads=1
//! ```

#![expect(
    clippy::expect_used,
    reason = "test code: a panic is the right failure in a test"
)]

use sqlx::{Acquire, PgConnection, PgPool};

const USER: &str = "TEST-DS1370-USER";

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set to run this test");
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect to postgres")
}

async fn seed_journey(conn: &mut PgConnection) -> i64 {
    sqlx::query("INSERT INTO users (id, name) VALUES ($1, $1)")
        .bind(USER)
        .execute(&mut *conn)
        .await
        .expect("seed user");
    sqlx::query_scalar("INSERT INTO journeys (user_id) VALUES ($1) RETURNING id")
        .bind(USER)
        .fetch_one(conn)
        .await
        .expect("seed journey")
}

/// One row's values, as SQL literals.
#[derive(Clone, Copy)]
struct Row {
    service_date: &'static str,
    state: &'static str,
    provenance: &'static str,
    sources: &'static str,
    missing: &'static str,
    record: &'static str,
    completed_at: &'static str,
}

const FOLLOWING: Row = Row {
    service_date: "'2099-03-01'",
    state: "following",
    provenance: "recorded",
    sources: "'{trust,darwin,timetable}'",
    missing: "'{}'",
    record: r#"'{"v": 1}'"#,
    completed_at: "NULL",
};

const FINAL: Row = Row {
    state: "final",
    completed_at: "now()",
    ..FOLLOWING
};

const REBUILT: Row = Row {
    provenance: "rebuilt",
    sources: "'{archive}'",
    missing: "'{forecasts,platforms}'",
    ..FINAL
};

const NOT_KEPT: Row = Row {
    service_date: "NULL",
    state: "not_kept",
    provenance: "rebuilt",
    sources: "'{}'",
    missing: "'{timetable,actual_times,forecasts,platforms,reasons}'",
    record: "NULL",
    completed_at: "NULL",
};

async fn insert(conn: &mut PgConnection, journey: i64, row: Row) -> Result<(), sqlx::Error> {
    let Row {
        service_date,
        state,
        provenance,
        sources,
        missing,
        record,
        completed_at,
    } = row;
    sqlx::query(&format!(
        "INSERT INTO journey_train_records \
             (journey_id, trains_id, train_uid, service_date, state, provenance, sources, missing, \
              record, completed_at) \
         VALUES ($1, 13701, 'R13701', {service_date}, '{state}', '{provenance}', {sources}, {missing}, \
                 {record}, {completed_at})"
    ))
    .bind(journey)
    .execute(conn)
    .await
    .map(|_| ())
}

/// The constraint that refused `row`, or `None`. Undone either way.
async fn refused_by(conn: &mut PgConnection, journey: i64, row: Row) -> Option<String> {
    let mut savepoint = conn.begin().await.expect("savepoint");
    let result = insert(&mut savepoint, journey, row).await;
    savepoint.rollback().await.expect("roll back to savepoint");
    result.err().map(|err| {
        err.as_database_error()
            .and_then(sqlx::error::DatabaseError::constraint)
            .unwrap_or("not a constraint violation")
            .to_owned()
    })
}

async fn count(conn: &mut PgConnection, journey: i64) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM journey_train_records WHERE journey_id = $1")
        .bind(journey)
        .fetch_one(conn)
        .await
        .expect("count records")
}

#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test journey_train_records -- --ignored --test-threads=1`"]
#[expect(
    clippy::too_many_lines,
    reason = "one record, and each rule it refuses to break"
)]
async fn a_record_says_what_was_kept_and_where_it_came_from() {
    let pool = pool().await;
    let mut tx = pool.begin().await.expect("begin");
    let journey = seed_journey(&mut tx).await;

    for row in [FOLLOWING, FINAL, REBUILT, NOT_KEPT] {
        assert_eq!(refused_by(&mut tx, journey, row).await, None);
    }
    for (what, row, constraint) in [
        (
            "an unknown state",
            Row {
                state: "guessed",
                ..FOLLOWING
            },
            "journey_train_records_state_check",
        ),
        (
            "an unknown provenance",
            Row {
                provenance: "assumed",
                ..FOLLOWING
            },
            "journey_train_records_provenance_check",
        ),
        (
            "a station board as a source",
            Row {
                sources: "'{trust,ldbws}'",
                ..FOLLOWING
            },
            "journey_train_records_sources_check",
        ),
        (
            "an unknown gap",
            Row {
                missing: "'{weather}'",
                ..FOLLOWING
            },
            "journey_train_records_missing_check",
        ),
        (
            "a kept train with no record",
            Row {
                record: "NULL",
                ..FOLLOWING
            },
            "journey_train_records_record_check",
        ),
        (
            "a record with no version",
            Row {
                record: "'{}'",
                ..FOLLOWING
            },
            "journey_train_records_record_check",
        ),
        (
            "a record that is not an object",
            Row {
                record: r#"'["v"]'"#,
                ..FOLLOWING
            },
            "journey_train_records_record_check",
        ),
        (
            "a record of a train that was not kept",
            Row {
                record: r#"'{"v": 1}'"#,
                ..NOT_KEPT
            },
            "journey_train_records_record_check",
        ),
        (
            "a kept train without its own date",
            Row {
                service_date: "NULL",
                ..FOLLOWING
            },
            "journey_train_records_service_date_check",
        ),
        (
            "a final record with no time",
            Row {
                completed_at: "NULL",
                ..FINAL
            },
            "journey_train_records_completed_check",
        ),
        (
            "an unfinished record with a time",
            Row {
                completed_at: "now()",
                ..FOLLOWING
            },
            "journey_train_records_completed_check",
        ),
    ] {
        assert_eq!(
            refused_by(&mut tx, journey, row).await.as_deref(),
            Some(constraint),
            "{what}"
        );
    }

    // One row per train of a journey, however many versions have it.
    insert(&mut tx, journey, FOLLOWING).await.expect("a record");
    assert_eq!(
        refused_by(&mut tx, journey, FINAL).await.as_deref(),
        Some("journey_train_records_pkey")
    );
    tx.rollback().await.expect("roll back");
}

#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test journey_train_records -- --ignored --test-threads=1`"]
async fn a_record_goes_with_its_journey_and_its_account() {
    let pool = pool().await;
    for (sql, by_user) in [
        ("DELETE FROM journeys WHERE user_id = $1", false),
        ("DELETE FROM users WHERE id = $1", true),
    ] {
        let mut tx = pool.begin().await.expect("begin");
        let journey = seed_journey(&mut tx).await;
        insert(&mut tx, journey, FINAL).await.expect("a record");
        assert_eq!(count(&mut tx, journey).await, 1);
        sqlx::query(sql)
            .bind(USER)
            .execute(&mut *tx)
            .await
            .expect("delete");
        assert_eq!(count(&mut tx, journey).await, 0, "account: {by_user}");
        tx.rollback().await.expect("roll back");
    }
}

/// (station and run, `current_journey`) of the test train in a polling view.
/// The run is days from today, so the next night's shows as `+1`.
async fn polled(conn: &mut PgConnection, view: &str) -> Vec<(String, bool)> {
    sqlx::query_as(&format!(
        "SELECT crs || '+' || (service_date - CURRENT_DATE), current_journey FROM {view} WHERE train_uid = 'R13702' ORDER BY crs"
    ))
    .fetch_all(conn)
    .await
    .expect("read the polling view")
}

const DEPARTURES: &str = "ingest_tracked_stop_targets";
const ARRIVALS: &str = "ingest_tracked_stop_arrival_targets";

#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test journey_train_records -- --ignored --test-threads=1`"]
async fn the_boards_of_an_earlier_versions_train_are_polled_while_it_is_followed() {
    let pool = pool().await;
    let mut tx = pool.begin().await.expect("begin");
    let journey = seed_journey(&mut tx).await;
    for sql in [
        "INSERT INTO tiploc_crs (tiploc, crs, station_name, stanox, source_sequence) \
         VALUES ('TSJTRA', 'QXA', 'Test', '99997', 1), ('TSJTRB', 'QXB', 'Test', '99997', 1)",
        "INSERT INTO schedule_calling_points_full (service_date, uid, seq, tiploc, kind, \
             booked_arrival, booked_departure, day_offset) \
         SELECT CURRENT_DATE + night, 'R13702', seq, tiploc, kind, arrival::time, \
                departure::time, 0 \
         FROM generate_series(0, 1) night, \
              (VALUES (1, 'TSJTRA', 'origin', NULL, '10:00'), \
                      (2, 'TSJTRB', 'terminate', '10:30', NULL)) \
              c (seq, tiploc, kind, arrival, departure)",
        "INSERT INTO trains (train_uid, service_date) \
         VALUES ('R13702', CURRENT_DATE), ('R13702', CURRENT_DATE + 1)",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.expect("seed");
    }
    sqlx::query(
        "WITH r AS (INSERT INTO journey_revisions (journey_id, revision_no, reason, actor) \
                    VALUES ($1, 1, 'booked', 'owner') RETURNING id) \
         INSERT INTO journey_revision_legs \
             (revision_id, position, kind, train_uid, service_date, trains_id, origin_crs, \
              destination_crs) \
         SELECT r.id, 1, 'train', t.train_uid, t.service_date + 1, t.id, 'QXA', 'QXB' \
         FROM r, trains t WHERE t.train_uid = 'R13702' AND t.service_date = CURRENT_DATE",
    )
    .bind(journey)
    .execute(&mut *tx)
    .await
    .expect("seed version");

    // The leg is dated the day after the train, as when a night train is
    // boarded after midnight; the next night's run must not be listed.
    // The version alone is not enough: the api hasn't kept it.
    assert_eq!(polled(&mut tx, DEPARTURES).await, []);
    assert_eq!(polled(&mut tx, ARRIVALS).await, []);

    sqlx::query(
        "INSERT INTO journey_train_records \
             (journey_id, trains_id, train_uid, service_date, state, provenance, record) \
         SELECT $1, id, train_uid, service_date, 'following', 'recorded', '{\"v\": 1}' \
         FROM trains WHERE train_uid = 'R13702' AND service_date = CURRENT_DATE",
    )
    .bind(journey)
    .execute(&mut *tx)
    .await
    .expect("keep the version");
    assert_eq!(
        polled(&mut tx, DEPARTURES).await,
        [("QXA+0".to_owned(), false)]
    );
    assert_eq!(
        polled(&mut tx, ARRIVALS).await,
        [("QXB+0".to_owned(), false)]
    );

    // Somebody still tracks the same train: one row, and it comes first.
    sqlx::query(
        "INSERT INTO train_subscriptions \
             (user_id, service_date, trains_id, pin_origin_crs, pin_destination_crs) \
         SELECT $1, service_date, id, 'QXA', 'QXB' FROM trains \
         WHERE train_uid = 'R13702' AND service_date = CURRENT_DATE",
    )
    .bind(USER)
    .execute(&mut *tx)
    .await
    .expect("track the train");
    assert_eq!(
        polled(&mut tx, DEPARTURES).await,
        [("QXA+0".to_owned(), true)]
    );
    assert_eq!(
        polled(&mut tx, ARRIVALS).await,
        [("QXB+0".to_owned(), true)]
    );

    sqlx::query("DELETE FROM train_subscriptions WHERE user_id = $1")
        .bind(USER)
        .execute(&mut *tx)
        .await
        .expect("stop tracking");
    sqlx::query(
        "UPDATE journey_train_records SET state = 'final', completed_at = now() \
         WHERE journey_id = $1",
    )
    .bind(journey)
    .execute(&mut *tx)
    .await
    .expect("finish the record");
    assert_eq!(polled(&mut tx, DEPARTURES).await, []);
    assert_eq!(polled(&mut tx, ARRIVALS).await, []);
    tx.rollback().await.expect("roll back");
}
