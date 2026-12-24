//! `ds_time`'s types through a real Postgres, next to chrono's: the same
//! value is stored and read, in the binary protocol, in text and in arrays.
//! No table is used.
//!
//! ```text
//! DATABASE_URL=postgres://... cargo test -p ds-store --test ds_time_round_trip \
//!     -- --ignored --test-threads=1
//! ```

#![expect(
    clippy::expect_used,
    reason = "test code: a panic is the right failure in a test"
)]

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use ds_time::{ClockTime, Day, DayTime, Instant, OffsetInstant};
use sqlx::postgres::{PgHasArrayType, PgRow, Postgres};
use sqlx::{Decode, Encode, PgPool, Row, Type};

const INSTANTS: &[&str] = &[
    "2026-12-24T10:00:00Z",
    "2026-07-01T10:00:00.123456789Z",
    "2000-01-01T00:00:00Z",
    "1999-12-31T23:59:59.999999999Z",
    "1969-12-31T23:59:59.5Z",
    "0999-06-01T01:02:03Z",
    "9999-12-30T00:00:00Z",
];

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set to run this test");
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect to postgres")
}

/// The value Postgres holds, however it was sent, reads the same as both.
async fn check<Old, New>(pool: &PgPool, old: Old, pg_type: &str)
where
    Old: for<'q> Encode<'q, Postgres> + Type<Postgres> + PgHasArrayType,
    Old: for<'r> Decode<'r, Postgres> + Copy + Send + Sync + Unpin + 'static,
    New: for<'q> Encode<'q, Postgres> + Type<Postgres> + PgHasArrayType + From<Old>,
    New: for<'r> Decode<'r, Postgres> + Copy + Send + Sync + Unpin + 'static,
    New: PartialEq + std::fmt::Debug,
{
    let new = New::from(old);
    let row: PgRow = sqlx::query(&format!(
        "SELECT $1 = $2, $1, $2::text, $3, NULL::{pg_type}, pg_typeof($2)::text"
    ))
    .bind(old)
    .bind(new)
    .bind(vec![Some(new), None])
    .fetch_one(pool)
    .await
    .expect("select the values");
    assert!(row.get::<bool, _>(0), "{new:?} is stored as chrono's is");
    let expected = New::from(row.get::<Old, _>(1));
    assert_eq!(row.get::<New, _>(1), expected);
    assert_eq!(row.get::<Vec<Option<New>>, _>(3), [Some(expected), None]);
    assert_eq!(row.get::<Option<New>, _>(4), None);
    assert_eq!(row.get::<String, _>(5), pg_type);

    // The simple protocol answers in text.
    let text: String = row.get(2);
    let row = sqlx::raw_sql(&format!("SELECT '{text}'::{pg_type}"))
        .fetch_one(pool)
        .await
        .expect("select the value as text");
    assert_eq!(row.get::<New, _>(0), expected, "from the text {text}");
}

#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test ds_time_round_trip -- --ignored --test-threads=1`"]
async fn values_round_trip_as_chrono_values_do() {
    let pool = pool().await;
    for zone in ["UTC", "Europe/London", "Asia/Kolkata", "America/New_York"] {
        sqlx::query("SELECT set_config('TimeZone', $1, false)")
            .bind(zone)
            .execute(&pool)
            .await
            .expect("set the session's time zone");
        for text in INSTANTS {
            let at: DateTime<Utc> = text.parse().expect("an instant");
            let offset = FixedOffset::east_opt(3600).expect("an offset");
            check::<_, Instant>(&pool, at, "timestamp with time zone").await;
            check::<_, OffsetInstant>(&pool, at.with_timezone(&offset), "timestamp with time zone")
                .await;
            let naive: NaiveDateTime = at.naive_utc();
            check::<_, DayTime>(&pool, naive, "timestamp without time zone").await;
            check::<NaiveDate, Day>(&pool, naive.date(), "date").await;
            check::<NaiveTime, ClockTime>(&pool, naive.time(), "time without time zone").await;
        }
    }
}

#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test ds_time_round_trip -- --ignored --test-threads=1`"]
async fn values_outside_the_range_are_errors_not_panics() {
    let pool = pool().await;
    let row = sqlx::query(
        "SELECT 'infinity'::timestamptz, '-infinity'::timestamptz, 'infinity'::date, \
                '20000-01-01'::date, '20000-01-01'::timestamp, '24:00'::time, \
                '9999-12-31T23:59:59Z'::timestamptz, '9999-12-31'::date",
    )
    .fetch_one(&pool)
    .await
    .expect("select the values");
    assert!(row.try_get::<Instant, _>(0).is_err());
    assert!(row.try_get::<OffsetInstant, _>(1).is_err());
    assert!(row.try_get::<Day, _>(2).is_err());
    assert!(row.try_get::<Day, _>(3).is_err());
    assert!(row.try_get::<DayTime, _>(4).is_err());
    assert_eq!(row.get::<ClockTime, _>(5), ClockTime::MIN);
    assert!(row.try_get::<Instant, _>(6).is_err());
    assert!(row.try_get::<OffsetInstant, _>(6).is_err());
    assert_eq!(row.get::<Day, _>(7), Day::MAX);
}
