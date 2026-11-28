//! `20261128120000_drop_users_discord_id.sql` (DS-638): with the migrations
//! applied, `users.discord_id` and `users_discord_id_key` are gone, and a
//! user row still inserts without it. The migration is not
//! re-run here: some passes connect as a role that does not own `users`, and
//! its two statements are `IF EXISTS` guarded. Every write runs in a
//! transaction that is rolled back.
//!
//! ```text
//! DATABASE_URL=postgres://... cargo test -p ds-store --test users_discord_id_drop \
//!     -- --ignored --test-threads=1
//! ```

#![expect(
    clippy::expect_used,
    reason = "test code: a panic is the right failure in a test"
)]

use sqlx::{PgConnection, PgPool};

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set to run this test");
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect to postgres")
}

async fn column_exists(conn: &mut PgConnection) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM information_schema.columns \
         WHERE table_schema = current_schema() AND table_name = 'users' \
           AND column_name = 'discord_id')",
    )
    .fetch_one(conn)
    .await
    .expect("read information_schema")
}

async fn index_exists(conn: &mut PgConnection) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_indexes \
         WHERE schemaname = current_schema() AND indexname = 'users_discord_id_key')",
    )
    .fetch_one(conn)
    .await
    .expect("read pg_indexes")
}

#[tokio::test]
#[ignore = "needs DATABASE_URL with the migrations applied: `cargo test -p ds-store \
            --test users_discord_id_drop -- --ignored --test-threads=1`"]
async fn drops_the_column_and_its_index() {
    let pool = pool().await;
    let mut tx = pool.begin().await.expect("begin");

    // The migrations are applied, so the drop has already run.
    assert!(!column_exists(&mut tx).await, "users.discord_id remains");
    assert!(!index_exists(&mut tx).await, "users_discord_id_key remains");

    sqlx::query("INSERT INTO users (id) VALUES ('ds638-drop-1')")
        .execute(&mut *tx)
        .await
        .expect("insert a user");
    let row: String =
        sqlx::query_scalar("SELECT to_jsonb(users)::text FROM users WHERE id = 'ds638-drop-1'")
            .fetch_one(&mut *tx)
            .await
            .expect("read the row");
    assert!(!row.contains("discord_id"), "{row}");

    tx.rollback().await.expect("rollback");
}
