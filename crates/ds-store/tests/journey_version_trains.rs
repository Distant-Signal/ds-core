//! The view `journey_version_trains` (DS-1369) against a real Postgres, as
//! the two roles that read it: the aggregator, whose prunes hold the data of
//! every train in any version of a journey, and the writer, whose prune of
//! the Irish train history does the same.
//!
//! ```text
//! DATABASE_URL=postgres://... cargo test -p ds-store --test journey_version_trains \
//!     -- --ignored --test-threads=1
//! ```
//!
//! Fixtures are seeded through `MIGRATION_DATABASE_URL` (the schema owner)
//! when it is set, as CI's per-service passes provide, else `DATABASE_URL`.
//! The refusals are checked only when `DS_TEST_NARROWED_ROLES` is set
//! (`scripts/test-postgres-roles.py --narrow`).

#![expect(
    clippy::expect_used,
    reason = "test helpers outside #[test] fns: a panic is the failure"
)]

use chrono::NaiveDate;
use ds_store::samples::island_of_ireland::{
    TrainHistoryPruned, prune_train_history_reporting_forced,
};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

const USERS: [&str; 2] = ["TEST-DS1369-USER-1", "TEST-DS1369-USER-2"];
/// On a current leg only.
const CURRENT_UID: &str = "V13691";
/// On an earlier version only: its subscription is gone.
const REPLACED_UID: &str = "V13692";
/// On no journey.
const UNRELATED_UID: &str = "V13693";
/// An Irish train on an earlier version only.
const IRISH_CODE: &str = "ZV36";
/// An Irish train on no journey.
const UNRELATED_IRISH_CODE: &str = "ZV37";

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2099, 3, d).expect("date")
}

/// A March 1999 date for the Irish prune, whose cutoffs take every older row:
/// far enough back that only this test's rows are.
fn irish_day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(1999, 3, d).expect("date")
}

async fn pool(var: &str) -> Option<PgPool> {
    let url = std::env::var(var).ok().filter(|url| !url.is_empty())?;
    Some(
        PgPoolOptions::new()
            .max_connections(1)
            .connect(&url)
            .await
            .expect("connect to postgres"),
    )
}

/// The role under test, and the schema owner that seeds.
async fn pools() -> (PgPool, PgPool) {
    let role = pool("DATABASE_URL")
        .await
        .expect("DATABASE_URL must be set to run this test");
    let owner = pool("MIGRATION_DATABASE_URL")
        .await
        .unwrap_or_else(|| role.clone());
    (role, owner)
}

async fn cleanup(owner: &PgPool) {
    for sql in [
        "DELETE FROM journeys WHERE user_id = ANY($1)",
        "DELETE FROM train_subscriptions WHERE user_id = ANY($1)",
        "DELETE FROM users WHERE id = ANY($1)",
    ] {
        sqlx::query(sql)
            .bind(USERS.map(String::from).to_vec())
            .execute(owner)
            .await
            .expect("clean up fixtures");
    }
    sqlx::query(
        "DELETE FROM trains WHERE train_uid LIKE 'V1369%' AND service_date >= '2099-01-01'",
    )
    .execute(owner)
    .await
    .expect("clean up trains");
    for table in ["island_of_ireland_train_calls", "island_of_ireland_trains"] {
        sqlx::query(&format!(
            "DELETE FROM {table} WHERE train_code LIKE 'ZV3%' AND train_date < '2000-01-01'"
        ))
        .execute(owner)
        .await
        .expect("clean up the Irish train history");
    }
}

async fn seed_users(owner: &PgPool) {
    for user in USERS {
        sqlx::query("INSERT INTO users (id, name) VALUES ($1, $1)")
            .bind(user)
            .execute(owner)
            .await
            .expect("seed user");
    }
}

async fn seed_train(owner: &PgPool, uid: &str) -> i64 {
    sqlx::query_scalar("INSERT INTO trains (train_uid, service_date) VALUES ($1, $2) RETURNING id")
        .bind(uid)
        .bind(day(1))
        .fetch_one(owner)
        .await
        .expect("seed train")
}

async fn seed_journey(owner: &PgPool, user: &str) -> i64 {
    sqlx::query_scalar("INSERT INTO journeys (user_id) VALUES ($1) RETURNING id")
        .bind(user)
        .fetch_one(owner)
        .await
        .expect("seed journey")
}

/// The journey's current leg, bound to the train through a subscription.
async fn seed_current_leg(owner: &PgPool, user: &str, journey: i64, train: i64) {
    let subscription: i64 = sqlx::query_scalar(
        "INSERT INTO train_subscriptions (user_id, service_date, trains_id) \
         VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user)
    .bind(day(1))
    .bind(train)
    .fetch_one(owner)
    .await
    .expect("seed subscription");
    sqlx::query(
        "INSERT INTO journey_legs (journey_id, leg_order, service_date, train_subscription_id) \
         VALUES ($1, 1, $2, $3)",
    )
    .bind(journey)
    .bind(day(1))
    .bind(subscription)
    .execute(owner)
    .await
    .expect("seed leg");
}

/// A version of the journey with one leg on `uid`, or on no train.
async fn seed_version(
    owner: &PgPool,
    journey: i64,
    revision_no: i32,
    uid: Option<&str>,
    date: NaiveDate,
) {
    sqlx::query(
        "WITH r AS (INSERT INTO journey_revisions (journey_id, revision_no, reason, actor) \
                    VALUES ($1, $2, 'booked', 'owner') RETURNING id) \
         INSERT INTO journey_revision_legs (revision_id, position, kind, train_uid, service_date) \
         SELECT id, 1, 'train', $3, $4 FROM r",
    )
    .bind(journey)
    .bind(revision_no)
    .bind(uid)
    .bind(date)
    .execute(owner)
    .await
    .expect("seed version");
}

/// Point the journey's versions at a `trains` row, as the api writes them.
async fn link_versions(owner: &PgPool, journey: i64, train: i64) {
    sqlx::query(
        "UPDATE journey_revision_legs SET trains_id = $2 \
         WHERE revision_id IN (SELECT id FROM journey_revisions WHERE journey_id = $1)",
    )
    .bind(journey)
    .bind(train)
    .execute(owner)
    .await
    .expect("link the versions");
}

/// The view's rows on the fixtures' date.
async fn listed(role: &PgPool) -> Vec<(String, NaiveDate)> {
    sqlx::query_as(
        "SELECT train_uid, service_date FROM journey_version_trains \
         WHERE service_date = $1 ORDER BY train_uid",
    )
    .bind(day(1))
    .fetch_all(role)
    .await
    .expect("the role reads the view")
}

async fn denied(pool: &PgPool, sql: &str) {
    let err = sqlx::query(sql)
        .execute(pool)
        .await
        .expect_err(&format!("{sql} must be refused"));
    let code = err
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .map(std::borrow::Cow::into_owned);
    assert_eq!(code.as_deref(), Some("42501"), "{sql}: {err}");
}

fn roles_are_narrowed() -> bool {
    std::env::var("DS_TEST_NARROWED_ROLES").is_ok_and(|roles| !roles.trim().is_empty())
}

/// A current leg's train and an earlier version's are listed, a train of no
/// journey and a leg with no train are not, and a train goes with the last
/// journey that has it.
#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test journey_version_trains -- --ignored --test-threads=1`"]
async fn the_view_lists_the_trains_of_every_version_until_the_journey_goes() {
    let (role, owner) = pools().await;
    cleanup(&owner).await;
    seed_users(&owner).await;
    let current = seed_train(&owner, CURRENT_UID).await;
    seed_train(&owner, REPLACED_UID).await;
    seed_train(&owner, UNRELATED_UID).await;
    let journey = seed_journey(&owner, USERS[0]).await;
    seed_version(&owner, journey, 1, Some(REPLACED_UID), day(1)).await;
    seed_version(&owner, journey, 2, None, day(1)).await;
    seed_current_leg(&owner, USERS[0], journey, current).await;

    assert_eq!(
        listed(&role).await,
        [
            (CURRENT_UID.to_string(), day(1)),
            (REPLACED_UID.to_string(), day(1)),
        ]
    );

    // An earlier version keeps its train listed after retention took the row.
    sqlx::query("DELETE FROM trains WHERE train_uid = $1 AND service_date = $2")
        .bind(REPLACED_UID)
        .bind(day(1))
        .execute(&owner)
        .await
        .expect("prune the train");
    assert_eq!(listed(&role).await.len(), 2);

    // Deleting the journey releases both trains.
    sqlx::query("DELETE FROM journeys WHERE id = $1")
        .bind(journey)
        .execute(&owner)
        .await
        .expect("delete the journey");
    assert_eq!(listed(&role).await, []);

    cleanup(&owner).await;
}

/// A night train that started the day before its leg's date is listed on its
/// own date only, so its data is held and the next night's run isn't. Once
/// its `trains` row has gone, the leg's date is all there is.
#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test journey_version_trains -- --ignored --test-threads=1`"]
async fn the_view_lists_an_earlier_versions_night_train_on_its_own_date() {
    let (role, owner) = pools().await;
    cleanup(&owner).await;
    seed_users(&owner).await;
    let train = seed_train(&owner, REPLACED_UID).await;
    let journey = seed_journey(&owner, USERS[0]).await;
    seed_version(&owner, journey, 1, Some(REPLACED_UID), day(2)).await;
    link_versions(&owner, journey, train).await;

    let dates = "SELECT service_date FROM journey_version_trains WHERE train_uid = $1";
    let listed: Vec<NaiveDate> = sqlx::query_scalar(dates)
        .bind(REPLACED_UID)
        .fetch_all(&role)
        .await
        .expect("the role reads the view");
    assert_eq!(listed, [day(1)]);

    sqlx::query("DELETE FROM trains WHERE id = $1")
        .bind(train)
        .execute(&owner)
        .await
        .expect("prune the train");
    let listed: Vec<NaiveDate> = sqlx::query_scalar(dates)
        .bind(REPLACED_UID)
        .fetch_all(&role)
        .await
        .expect("the role reads the view");
    assert_eq!(listed, [day(2)]);

    cleanup(&owner).await;
}

/// The view's rows don't say whose journey a train is in, which one, or how
/// many: two columns, one row per train however many people and versions
/// have it, and no way to the tables behind it.
#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test journey_version_trains -- --ignored --test-threads=1`"]
async fn the_view_shows_no_user_journey_or_count() {
    let (role, owner) = pools().await;
    cleanup(&owner).await;
    seed_users(&owner).await;
    let train = seed_train(&owner, CURRENT_UID).await;
    for user in USERS {
        let journey = seed_journey(&owner, user).await;
        seed_version(&owner, journey, 1, Some(CURRENT_UID), day(1)).await;
        seed_version(&owner, journey, 2, Some(CURRENT_UID), day(1)).await;
        seed_current_leg(&owner, user, journey, train).await;
    }
    assert_eq!(
        listed(&role).await,
        [(CURRENT_UID.to_string(), day(1))],
        "one row for two people's journeys of two versions each"
    );

    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT attname::text FROM pg_attribute \
         WHERE attrelid = 'public.journey_version_trains'::regclass AND attnum > 0 \
         ORDER BY attnum",
    )
    .fetch_all(&role)
    .await
    .expect("the view's columns");
    assert_eq!(columns, ["train_uid", "service_date"]);

    if roles_are_narrowed() {
        for sql in [
            "SELECT 1 FROM users",
            "SELECT 1 FROM journeys",
            "SELECT 1 FROM journey_revisions",
            "SELECT 1 FROM journey_revision_legs",
            "SELECT train_uid FROM journey_revision_legs",
            "SELECT revision_id FROM journey_revision_legs",
            "SELECT journey_id FROM journey_legs",
            "SELECT user_id FROM train_subscriptions",
        ] {
            denied(&role, sql).await;
        }
    }

    cleanup(&owner).await;
}

async fn seed_irish_history(owner: &PgPool, code: &str) {
    sqlx::query(
        "INSERT INTO island_of_ireland_trains (network, train_code, train_date, origin, \
             destination, status, first_seen_at, last_seen_at, changed_at) \
         VALUES ('republic-of-ireland', $1, $2, 'Zesttown', 'Zorough', 'En Route', \
                 now(), now(), now())",
    )
    .bind(code)
    .bind(irish_day(1))
    .execute(owner)
    .await
    .expect("seed the Irish train");
}

/// The writer's prune keeps the Irish train of an earlier version, which has
/// no subscription, past both ordinary cutoffs, until the hard bound or the
/// journey's deletion.
#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test journey_version_trains -- --ignored --test-threads=1`"]
async fn the_irish_prune_holds_an_earlier_versions_train() {
    let (role, owner) = pools().await;
    let mut conn = role.acquire().await.expect("connection");
    for hard_bound in [false, true] {
        // With `role` as the owner (a local run) the pool has one
        // connection, which this test holds: seed on another.
        let seeder = if std::env::var("MIGRATION_DATABASE_URL").is_ok_and(|url| !url.is_empty()) {
            owner.clone()
        } else {
            pool("DATABASE_URL").await.expect("DATABASE_URL")
        };
        cleanup(&seeder).await;
        seed_users(&seeder).await;
        seed_irish_history(&seeder, IRISH_CODE).await;
        seed_irish_history(&seeder, UNRELATED_IRISH_CODE).await;
        let journey = seed_journey(&seeder, USERS[0]).await;
        seed_version(
            &seeder,
            journey,
            1,
            Some(&format!("ie:{IRISH_CODE}")),
            irish_day(1),
        )
        .await;

        // Past the untracked and the tracked cutoff, not the hard bound: only
        // the train of no journey goes.
        let pruned = prune_train_history_reporting_forced(
            &mut conn,
            irish_day(9),
            irish_day(5),
            irish_day(1),
            100,
        )
        .await
        .expect("the writer prunes");
        assert_eq!(
            pruned,
            TrainHistoryPruned {
                trains: 1,
                ..TrainHistoryPruned::default()
            }
        );

        let expected = if hard_bound {
            TrainHistoryPruned {
                trains: 1,
                forced_trains: 1,
                ..TrainHistoryPruned::default()
            }
        } else {
            sqlx::query("DELETE FROM journeys WHERE id = $1")
                .bind(journey)
                .execute(&seeder)
                .await
                .expect("delete the journey");
            TrainHistoryPruned {
                trains: 1,
                ..TrainHistoryPruned::default()
            }
        };
        let bound = if hard_bound {
            irish_day(2)
        } else {
            irish_day(1)
        };
        let pruned =
            prune_train_history_reporting_forced(&mut conn, irish_day(9), irish_day(5), bound, 100)
                .await
                .expect("the writer prunes");
        assert_eq!(pruned, expected, "hard bound: {hard_bound}");
        cleanup(&seeder).await;
    }
}
