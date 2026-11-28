//! `20261128110000_users_change_extra_minutes.sql` and its validate
//! migration (DS-638): the column defaults to 0 for existing and new users,
//! 0 and 30 are accepted, -1 and 31 are rejected (new writes are checked
//! even while the CHECK is NOT VALID, and after it is validated), and the
//! column carries its comment. Every write runs in a transaction that is
//! rolled back; the test drops the column inside it and replays both
//! migrations to see the NOT VALID state.
//!
//! ```text
//! DATABASE_URL=postgres://... cargo test -p ds-store --test users_change_extra_minutes \
//!     -- --ignored --test-threads=1
//! ```

#![expect(
    clippy::expect_used,
    reason = "test code: a panic is the right failure in a test"
)]

use sqlx::{Acquire, PgConnection, PgPool};

const ADD: &str = include_str!("../migrations/20261128110000_users_change_extra_minutes.sql");
const VALIDATE: &str =
    include_str!("../migrations/20261128110100_users_change_extra_minutes_validate.sql");
const CONSTRAINT: &str = "users_change_extra_minutes_check";

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set to run this test");
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect to postgres")
}

async fn extra(conn: &mut PgConnection, id: &str) -> i16 {
    sqlx::query_scalar("SELECT change_extra_minutes FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
        .expect("read change_extra_minutes")
}

async fn validated(conn: &mut PgConnection) -> bool {
    sqlx::query_scalar("SELECT convalidated FROM pg_constraint WHERE conname = $1")
        .bind(CONSTRAINT)
        .fetch_one(conn)
        .await
        .expect("read convalidated")
}

/// Insert or update a user inside a savepoint; the violated constraint's
/// name on rejection, None on success (the savepoint is rolled back).
async fn rejected_by(conn: &mut PgConnection, sql: &str, id: &str, value: i16) -> Option<String> {
    let mut sp = conn.begin().await.expect("savepoint");
    let result = sqlx::query(sql)
        .bind(id)
        .bind(value)
        .execute(&mut *sp)
        .await;
    sp.rollback().await.expect("roll back to savepoint");
    result.err().map(|e| {
        e.as_database_error()
            .and_then(sqlx::error::DatabaseError::constraint)
            .unwrap_or("not a constraint violation")
            .to_owned()
    })
}

const INSERT: &str = "INSERT INTO users (id, change_extra_minutes) VALUES ($1, $2)";
const UPDATE: &str = "UPDATE users SET change_extra_minutes = $2 WHERE id = $1";

#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test users_change_extra_minutes -- --ignored --test-threads=1`"]
async fn the_column_defaults_to_zero_and_is_range_checked() {
    let pool = pool().await;
    // The test replays DDL on `users`, so it needs the table's owner (or a
    // superuser); the per-service role passes, which run as the api role,
    // skip it.
    let owner: bool = sqlx::query_scalar(
        "SELECT pg_has_role(current_user, relowner, 'USAGE') FROM pg_class \
         WHERE oid = 'users'::regclass",
    )
    .fetch_one(&pool)
    .await
    .expect("check the table owner");
    if !owner {
        eprintln!("skipped: this role does not own users");
        return;
    }
    let mut tx = pool.begin().await.expect("begin");

    // The migrated schema: validated, commented, default 0 for a new row.
    assert!(validated(&mut tx).await, "the validate migration ran");
    let comment: String = sqlx::query_scalar(
        "SELECT col_description('users'::regclass, \
         (SELECT attnum FROM pg_attribute WHERE attrelid = 'users'::regclass \
          AND attname = 'change_extra_minutes'))",
    )
    .fetch_one(&mut *tx)
    .await
    .expect("read the comment");
    assert!(comment.ends_with("(DS-638)"), "comment: {comment}");

    // Replay the migrations from before the column existed: dropping it
    // drops the CHECK, and an existing row must take the default.
    sqlx::query("ALTER TABLE users DROP COLUMN change_extra_minutes")
        .execute(&mut *tx)
        .await
        .expect("drop the column");
    sqlx::query("INSERT INTO users (id) VALUES ('ds638-old')")
        .execute(&mut *tx)
        .await
        .expect("insert an existing user");
    sqlx::raw_sql(ADD)
        .execute(&mut *tx)
        .await
        .expect("run the add migration");

    assert_eq!(extra(&mut tx, "ds638-old").await, 0, "existing user");
    assert!(!validated(&mut tx).await, "NOT VALID before the validate");
    sqlx::query("INSERT INTO users (id) VALUES ('ds638-new')")
        .execute(&mut *tx)
        .await
        .expect("insert a new user");
    assert_eq!(extra(&mut tx, "ds638-new").await, 0, "new user");

    // NOT VALID still checks new writes.
    for bad in [-1, 31] {
        assert_eq!(
            rejected_by(&mut tx, INSERT, "ds638-bad", bad)
                .await
                .as_deref(),
            Some(CONSTRAINT),
            "insert {bad} before validate"
        );
        assert_eq!(
            rejected_by(&mut tx, UPDATE, "ds638-new", bad)
                .await
                .as_deref(),
            Some(CONSTRAINT),
            "update {bad} before validate"
        );
    }

    sqlx::raw_sql(VALIDATE)
        .execute(&mut *tx)
        .await
        .expect("run the validate migration");
    assert!(validated(&mut tx).await, "validated");

    for ok in [0, 30] {
        assert_eq!(
            rejected_by(&mut tx, INSERT, "ds638-ok", ok).await,
            None,
            "insert {ok}"
        );
        assert_eq!(
            rejected_by(&mut tx, UPDATE, "ds638-new", ok).await,
            None,
            "update {ok}"
        );
    }
    for bad in [-1, 31] {
        assert_eq!(
            rejected_by(&mut tx, INSERT, "ds638-bad", bad)
                .await
                .as_deref(),
            Some(CONSTRAINT),
            "insert {bad} after validate"
        );
        assert_eq!(
            rejected_by(&mut tx, UPDATE, "ds638-new", bad)
                .await
                .as_deref(),
            Some(CONSTRAINT),
            "update {bad} after validate"
        );
    }

    tx.rollback().await.expect("rollback");
}
