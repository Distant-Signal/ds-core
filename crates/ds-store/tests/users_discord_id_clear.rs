//! `20261128100000_users_discord_id_clear.sql` (DS-638): rows holding a
//! Discord id are cleared, other rows and other columns are untouched, a
//! second run is a no-op and the unique partial index still works. Every
//! write runs in a transaction that is rolled back.
//!
//! ```text
//! DATABASE_URL=postgres://... cargo test -p ds-store --test users_discord_id_clear \
//!     -- --ignored --test-threads=1
//! ```

#![expect(
    clippy::expect_used,
    reason = "test code: a panic is the right failure in a test"
)]

use sqlx::{PgConnection, PgPool};

const MIGRATION: &str = include_str!("../migrations/20261128100000_users_discord_id_clear.sql");

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set to run this test");
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect to postgres")
}

/// A user's row as JSON without `discord_id`, to compare every other column.
async fn others(conn: &mut PgConnection, id: &str) -> String {
    sqlx::query_scalar("SELECT (to_jsonb(users) - 'discord_id')::text FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
        .expect("read the row")
}

async fn discord_id(conn: &mut PgConnection, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT discord_id FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
        .expect("read discord_id")
}

#[tokio::test]
#[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
            --test users_discord_id_clear -- --ignored --test-threads=1`"]
async fn the_clear_migration_nulls_values_only_and_is_idempotent() {
    let pool = pool().await;
    let mut tx = pool.begin().await.expect("begin");

    for (id, discord) in [
        ("ds638-a", Some("111111111111111111")),
        ("ds638-b", Some("222222222222222222")),
        ("ds638-none", None),
    ] {
        sqlx::query("INSERT INTO users (id, discord_id) VALUES ($1, $2)")
            .bind(id)
            .bind(discord)
            .execute(&mut *tx)
            .await
            .expect("insert user");
    }
    let before = [
        others(&mut tx, "ds638-a").await,
        others(&mut tx, "ds638-b").await,
        others(&mut tx, "ds638-none").await,
    ];

    for run in 1..=2 {
        sqlx::raw_sql(MIGRATION)
            .execute(&mut *tx)
            .await
            .expect("run the migration");
        for id in ["ds638-a", "ds638-b", "ds638-none"] {
            assert_eq!(discord_id(&mut tx, id).await, None, "run {run}: {id}");
        }
        let after = [
            others(&mut tx, "ds638-a").await,
            others(&mut tx, "ds638-b").await,
            others(&mut tx, "ds638-none").await,
        ];
        assert_eq!(before, after, "run {run}: other columns changed");
        let left: i64 =
            sqlx::query_scalar("SELECT count(*) FROM users WHERE discord_id IS NOT NULL")
                .fetch_one(&mut *tx)
                .await
                .expect("count");
        assert_eq!(left, 0, "run {run}: values remain");
    }

    // The unique partial index survives: any number of NULLs, distinct
    // values, but not a repeated one.
    for (id, discord) in [
        ("ds638-n1", None),
        ("ds638-n2", None),
        ("ds638-d1", Some("333333333333333333")),
        ("ds638-d2", Some("444444444444444444")),
    ] {
        sqlx::query("INSERT INTO users (id, discord_id) VALUES ($1, $2)")
            .bind(id)
            .bind(discord)
            .execute(&mut *tx)
            .await
            .expect("insert after the clear");
    }
    let mut sp = sqlx::Acquire::begin(&mut *tx).await.expect("savepoint");
    let duplicate =
        sqlx::query("INSERT INTO users (id, discord_id) VALUES ('ds638-d3', '333333333333333333')")
            .execute(&mut *sp)
            .await
            .expect_err("a repeated discord_id");
    assert_eq!(
        duplicate
            .as_database_error()
            .and_then(sqlx::error::DatabaseError::constraint),
        Some("users_discord_id_key")
    );
    sp.rollback().await.expect("roll back to savepoint");

    tx.rollback().await.expect("rollback");
}
