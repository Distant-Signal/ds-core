//! Runs the embedded migrations (`crates/ds-store/migrations`) on a
//! dedicated connection rather than a request pool (DB review 2026-09-27:
//! A1/DB2-32, A3/DB2-34). Moved from `api::migrate` with the directory (plan
//! task 1B.1, decision D9); the api re-exports it as `api::migrate`.
//!
//! Two callers run [`run`], after [`ensure_ready_for_contract_migration`]:
//! the api at startup (while `api.migrateOnStartup` is on), and
//! `ds-migrate run`, the chart's migrate hook Job (`migrate.job`, whose
//! `activeDeadlineSeconds` is the same 900s budget as the probe below).
//!
//! # Budget: the startup probe
//!
//! The api's `main.rs` migrates BEFORE it binds, so `api.probes.startup` in
//! the chart (450 x 2s = 900s) is a hard ceiling on the whole migration run:
//! past it the kubelet SIGKILLs the pod mid-DDL. The dedicated connection
//! therefore carries:
//!
//! * `lock_timeout` (default 10s, `MIGRATION_LOCK_TIMEOUT_SECS`): DDL that
//!   cannot get its lock -- an `ALTER TABLE` queued behind a long reader, or
//!   a `CREATE INDEX CONCURRENTLY` waiting out an old transaction -- fails in
//!   10s with a clear error instead of queueing (and blocking every later
//!   reader/writer of the table behind its lock request) until the probe
//!   kills it. The pod restarts and retries; once the blocker is gone the
//!   retry converges. A transactional migration's own
//!   `SET LOCAL lock_timeout` still wins inside that migration.
//! * `statement_timeout` (default 240s, `MIGRATION_STATEMENT_TIMEOUT_SECS`):
//!   bounds each statement well below the 900s probe budget so a runaway
//!   statement fails with SQLSTATE 57014 in the log rather than a silent
//!   SIGKILL. 240s was first picked to fit under the old 300s budget; it
//!   stayed when the budget rose to 900s (2026-09-27) because one statement
//!   running 4+ minutes is itself worth failing loudly, and three of them
//!   still fit inside one probe budget. It is per statement, not per run:
//!   several long statements can still add up past 900s. A migration that genuinely needs longer must raise both this
//!   and the startup probe (or be run by hand with `sqlx migrate run`).
//!   NOT the request pool's 60s default -- that is why this is its own
//!   connection.
//! * `application_name` `distant-signal-api-migrations`, so the migration
//!   is identifiable in `pg_stat_activity`.
//!
//! # Retrying a lock timeout
//!
//! A migration's `SET LOCAL lock_timeout` makes its DDL fail with SQLSTATE
//! 55P03 (`lock_not_available`) instead of queueing behind a busy table. On
//! a loaded node that happens even when the table's writers are brief (the
//! Deploy 42a hook failed once that way and the next helm retry, 15 minutes
//! later, succeeded). A migration's transaction rolls back on that error and
//! sqlx records nothing, so [`run`] retries the whole run: up to
//! [`DEFAULT_LOCK_RETRY_ATTEMPTS`] attempts (`MIGRATION_LOCK_RETRY_ATTEMPTS`;
//! 1 turns it off) with [`lock_retry_delay`]'s backoff (3s growing to 20s,
//! about 84s of sleeping in all, jittered), each retry logged at WARN with the
//! migration's version. ONLY 55P03 is retried ([`lock_timeout_version`]): a
//! checksum mismatch, a syntax error or a statement timeout fails at once.
//! The last attempt's error is returned unchanged, so a permanent lock still
//! fails the hook loudly with the same text.
//!
//! # Healing a failed `CREATE INDEX CONCURRENTLY`
//!
//! A CIC that is killed or times out leaves an INVALID index behind, and
//! sqlx 0.8.6 records a migration only after it succeeds, so the retry runs
//! the same `CREATE INDEX CONCURRENTLY` again and fails with "relation
//! already exists" -- a permanent crash loop until someone drops the index by
//! hand. (`IF NOT EXISTS` would not help: it would silently keep the INVALID
//! index.) Before every attempt, the lock-timeout retries included,
//! [`heal_invalid_indexes`] drops every INVALID index in the app's own schema
//! with `DROP INDEX CONCURRENTLY`, so the retry rebuilds it cleanly. A run
//! whose drop fails does not migrate.
//!
//! An index that is INVALID because a `CREATE INDEX [CONCURRENTLY]` or
//! `REINDEX` is building it RIGHT NOW (it has a `pg_stat_progress_create_index`
//! row) is skipped. Every migrator (each api replica, `ds-migrate`) takes
//! [`MIGRATION_LOCK_KEY`] first, so another run's in-flight migration is
//! never one of those; a build a human started in psql is left alone.
//!
//! # Which role migrates
//!
//! The migrations connect with `MIGRATION_DATABASE_URL` when it is set and
//! non-empty, else with `DATABASE_URL` ([`migration_url`]). With the role
//! split (docs/postgres-app-role.md) that is the schema owner role, which
//! may run DDL, while `DATABASE_URL` -- every pool -- is the non-superuser
//! app role with DML only. The owner needs `pg_read_all_stats` so the heal
//! above can see `pg_stat_progress_create_index` rows of other roles'
//! builds; without it such a row hides its `index_relid`/`relid` and a
//! human's in-flight build would look abandoned.

pub mod contract;
pub mod legacy_backfill;

use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, Connection, PgConnection};

pub use contract::ensure_ready_for_contract_migration;

/// `pg_stat_activity.application_name` of the migration connection.
pub const MIGRATION_APPLICATION_NAME: &str = "distant-signal-api-migrations";

/// Session advisory lock every migrator (each api replica, `ds-migrate`)
/// holds while it heals and migrates, so one run's heal can never drop the
/// index another run's in-flight `CREATE INDEX CONCURRENTLY` is building.
/// ASCII "dsmigrat"; distinct from sqlx's own migration lock and from the
/// publish locks in `ds_store::schedule`.
pub const MIGRATION_LOCK_KEY: i64 = 0x6473_6d69_6772_6174;

pub const DEFAULT_MIGRATION_LOCK_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_MIGRATION_STATEMENT_TIMEOUT: Duration = Duration::from_secs(240);

pub const MIGRATION_LOCK_TIMEOUT_ENV: &str = "MIGRATION_LOCK_TIMEOUT_SECS";
pub const MIGRATION_STATEMENT_TIMEOUT_ENV: &str = "MIGRATION_STATEMENT_TIMEOUT_SECS";

/// Attempts at the migration run when a migration fails with a lock timeout
/// (the first try included). See the module docs, "Retrying a lock timeout".
pub const DEFAULT_LOCK_RETRY_ATTEMPTS: u32 = 8;
pub const MIGRATION_LOCK_RETRY_ATTEMPTS_ENV: &str = "MIGRATION_LOCK_RETRY_ATTEMPTS";

/// SQLSTATE `lock_not_available`: what `lock_timeout` raises.
const LOCK_NOT_AVAILABLE: &str = "55P03";

/// Seconds to sleep after the 1st, 2nd, ... failed attempt; the last entry
/// repeats. Seven sleeps of the default eight attempts total 84s.
const LOCK_RETRY_DELAYS_SECS: [u64; 6] = [3, 5, 8, 12, 16, 20];

/// The base wait after `failed_attempts` (1-based) lock-timeout failures.
pub fn lock_retry_delay(failed_attempts: u32) -> Duration {
    let index = usize::try_from(failed_attempts.saturating_sub(1)).unwrap_or(usize::MAX);
    let secs = LOCK_RETRY_DELAYS_SECS
        .get(index)
        .or_else(|| LOCK_RETRY_DELAYS_SECS.last())
        .copied()
        .unwrap_or_default();
    Duration::from_secs(secs)
}

/// `delay` scaled by `factor`, clamped to 0.8..=1.2, so concurrent migrators
/// do not retry in step.
pub fn jittered(delay: Duration, factor: f64) -> Duration {
    delay.mul_f64(factor.clamp(0.8, 1.2))
}

/// The migration version when `err` is a lock timeout (SQLSTATE 55P03) from
/// executing a migration; `None` for every other error, which must not be
/// retried. The version is `0` for a 55P03 outside a single migration (the
/// bookkeeping queries).
pub fn lock_timeout_version(err: &sqlx::migrate::MigrateError) -> Option<i64> {
    use sqlx::migrate::MigrateError;
    let (db, version) = match err {
        MigrateError::ExecuteMigration(sqlx::Error::Database(db), version) => (db, *version),
        MigrateError::Execute(sqlx::Error::Database(db)) => (db, 0),
        _ => return None,
    };
    (db.code().as_deref() == Some(LOCK_NOT_AVAILABLE)).then_some(version)
}

/// Environment variable naming the migration connection's URL.
pub const MIGRATION_DATABASE_URL_ENV: &str = "MIGRATION_DATABASE_URL";

/// Every migration in `crates/ds-store/migrations`, embedded. [`run`]
/// applies it; other crates' tests use it instead of the directory, which
/// stays in `ds-core` when they leave it (repo split spec §9, phase 4):
/// `#[sqlx::test(migrator = "ds_store::migrate::MIGRATOR")]`, and
/// [`migration_sql`] for one migration's text.
///
/// **Applied migrations this build does not embed are ignored**
/// (`ignore_missing`), as the schema gate (`crate::schema`) accepts a
/// database migrated past the build: migrations are expand-only, so a
/// database ahead of the build still serves it. Without this, every build
/// on core N-1 fails its start with sqlx's `VersionMissing` once release N's
/// migrate hook applied a new migration: an api pod restarting mid-rollout
/// with `api.migrateOnStartup`, or a `helm rollback` whose pre-upgrade hook
/// runs the older `ds-migrate`. The checksum of every migration both sides
/// know is still checked (`VersionMismatch` on an edited file).
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate::Migrator {
    ignore_missing: true,
    ..sqlx::migrate!()
};

/// The SQL of the embedded migration `version` (its file name's numeric
/// prefix), for tests that replay or inspect one migration.
///
/// # Panics
///
/// When no embedded migration has that version: a test's typo.
pub fn migration_sql(version: i64) -> &'static str {
    let migrations: &'static [sqlx::migrate::Migration] = &MIGRATOR.migrations;
    migrations
        .iter()
        .find(|m| m.version == version)
        .map_or_else(|| panic!("no embedded migration {version}"), |m| &*m.sql)
}

/// The URL the migrations connect with, and the variable it came from (for
/// error messages): `migration_database_url` when set and not blank, else
/// `database_url`. See the module docs, "Which role migrates".
pub fn migration_url<'a>(
    database_url: &'a str,
    migration_database_url: Option<&'a str>,
) -> (&'a str, &'static str) {
    match migration_database_url {
        Some(url) if !url.trim().is_empty() => (url, MIGRATION_DATABASE_URL_ENV),
        _ => (database_url, "DATABASE_URL"),
    }
}

/// Timeouts for the migration connection. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationSettings {
    pub lock_timeout: Duration,
    pub statement_timeout: Duration,
    /// Attempts at the run when a migration hits a lock timeout; 1 = no
    /// retry.
    pub lock_retry_attempts: u32,
}

impl Default for MigrationSettings {
    fn default() -> Self {
        Self {
            lock_timeout: DEFAULT_MIGRATION_LOCK_TIMEOUT,
            statement_timeout: DEFAULT_MIGRATION_STATEMENT_TIMEOUT,
            lock_retry_attempts: DEFAULT_LOCK_RETRY_ATTEMPTS,
        }
    }
}

impl MigrationSettings {
    /// The defaults, overridden by `MIGRATION_LOCK_TIMEOUT_SECS` /
    /// `MIGRATION_STATEMENT_TIMEOUT_SECS` when set (whole seconds; 0
    /// disables). An unparsable value is an error.
    pub fn from_env() -> Result<Self> {
        let mut settings = Self::default();
        let secs = |name: &str| -> Result<Option<Duration>> {
            std::env::var(name)
                .ok()
                .map(|raw| {
                    raw.trim()
                        .parse::<u64>()
                        .map(Duration::from_secs)
                        .with_context(|| format!("{name}={raw:?} is not a whole number of seconds"))
                })
                .transpose()
        };
        if let Some(value) = secs(MIGRATION_LOCK_TIMEOUT_ENV)? {
            settings.lock_timeout = value;
        }
        if let Some(value) = secs(MIGRATION_STATEMENT_TIMEOUT_ENV)? {
            settings.statement_timeout = value;
        }
        if let Ok(raw) = std::env::var(MIGRATION_LOCK_RETRY_ATTEMPTS_ENV) {
            settings.lock_retry_attempts = parse_lock_retry_attempts(&raw)?;
        }
        Ok(settings)
    }
}

/// `MIGRATION_LOCK_RETRY_ATTEMPTS`: a whole number, at least 1 (0 reads as 1).
fn parse_lock_retry_attempts(raw: &str) -> Result<u32> {
    Ok(raw
        .trim()
        .parse::<u32>()
        .with_context(|| {
            format!("{MIGRATION_LOCK_RETRY_ATTEMPTS_ENV}={raw:?} is not a whole number")
        })?
        .max(1))
}

/// Opens the dedicated migration connection, takes [`MIGRATION_LOCK_KEY`],
/// heals INVALID indexes, runs every pending embedded migration, and closes.
pub async fn run(base: PgConnectOptions, settings: MigrationSettings) -> Result<()> {
    let mut conn = base
        .application_name(MIGRATION_APPLICATION_NAME)
        .connect()
        .await
        .context("could not open the migration connection")?;

    // Waiting for another replica's migration run is expected and bounded by
    // the startup probe, so the lock wait itself is exempt from lock_timeout.
    sqlx::query("SET lock_timeout = 0")
        .execute(&mut conn)
        .await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut conn)
        .await
        .context("could not take the migration advisory lock")?;
    // `SET` takes no bind parameters; these are our own integers (ms).
    sqlx::query(&format!(
        "SET lock_timeout = {}",
        settings.lock_timeout.as_millis()
    ))
    .execute(&mut conn)
    .await?;
    sqlx::query(&format!(
        "SET statement_timeout = {}",
        settings.statement_timeout.as_millis()
    ))
    .execute(&mut conn)
    .await?;

    let result = migrate_locked(&mut conn, settings.lock_retry_attempts).await;

    // Closing the session releases the advisory lock anyway; unlock
    // explicitly so a failure to close cleanly doesn't matter.
    let _ = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut conn)
        .await;
    let _ = conn.close().await;
    result
}

async fn migrate_locked(conn: &mut PgConnection, lock_retry_attempts: u32) -> Result<()> {
    migrate_with_lock_retry(conn, &MIGRATOR, lock_retry_attempts, |failed| {
        jittered(
            lock_retry_delay(failed),
            rand::Rng::gen_range(&mut rand::thread_rng(), 0.8..=1.2),
        )
    })
    .await
}

/// Runs `migrator`, retrying the whole run after a lock timeout (and only
/// that) up to `attempts` times in all, sleeping `delay(failed_attempts)`
/// between tries. Each retry is logged at WARN. The final error is the last
/// attempt's.
///
/// Every attempt first drops INVALID indexes ([`heal_invalid_indexes`]): a
/// `CREATE INDEX CONCURRENTLY` that times out leaves one behind, and its
/// `IF NOT EXISTS` would then skip the build and record the migration as
/// applied. For the same reason the migrator is not run when that drop fails;
/// a drop that hits the lock timeout is retried like a migration that does.
async fn migrate_with_lock_retry(
    conn: &mut PgConnection,
    migrator: &sqlx::migrate::Migrator,
    attempts: u32,
    delay: impl Fn(u32) -> Duration,
) -> Result<()> {
    let attempts = attempts.max(1);
    let mut attempt = 1;
    loop {
        let (error, locked_out) = match heal_invalid_indexes(conn).await {
            Ok(dropped) => {
                if !dropped.is_empty() {
                    tracing::warn!(
                        ?dropped,
                        "dropped INVALID indexes left by a failed CREATE INDEX CONCURRENTLY; \
                         the migration that builds them will now run again"
                    );
                }
                match migrator.run(&mut *conn).await {
                    Ok(()) => return Ok(()),
                    Err(err) => {
                        let version = lock_timeout_version(&err);
                        (
                            anyhow::Error::new(err).context("running database migrations"),
                            version,
                        )
                    }
                }
            }
            Err(err) => {
                // No migration version: the drop is not one.
                let version = is_lock_timeout(&err).then_some(0);
                (
                    err.context("dropping INVALID indexes before running database migrations"),
                    version,
                )
            }
        };
        match locked_out {
            Some(version) if attempt < attempts => {
                let wait = delay(attempt);
                tracing::warn!(
                    version,
                    attempt,
                    attempts,
                    wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                    error = format!("{error:#}"),
                    "migration hit a lock timeout; retrying the run"
                );
                tokio::time::sleep(wait).await;
                attempt += 1;
            }
            _ => return Err(error),
        }
    }
}

/// Whether `err` is Postgres giving up on a lock (`lock_timeout`).
fn is_lock_timeout(err: &anyhow::Error) -> bool {
    err.downcast_ref::<sqlx::Error>()
        .and_then(sqlx::Error::as_database_error)
        .and_then(sqlx::error::DatabaseError::code)
        .is_some_and(|code| code == LOCK_NOT_AVAILABLE)
}

/// Drops, with `DROP INDEX CONCURRENTLY`, every INVALID plain index in the
/// schemas on the connection's `search_path` that is not being built right
/// now. Returns the dropped indexes' qualified names. Must run outside a
/// transaction (as `DROP INDEX CONCURRENTLY` itself must).
pub async fn heal_invalid_indexes(conn: &mut PgConnection) -> Result<Vec<String>> {
    // relkind 'i' only: a partitioned index ('I') can be INVALID merely
    // because a partition lacks its index, and cannot be dropped
    // CONCURRENTLY anyway.
    let invalid: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', n.nspname, c.relname) \
         FROM pg_index i \
         JOIN pg_class c ON c.oid = i.indexrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE NOT i.indisvalid \
           AND c.relkind = 'i' \
           AND n.nspname = ANY (current_schemas(false)) \
         ORDER BY 1",
    )
    .fetch_all(&mut *conn)
    .await
    .context("listing INVALID indexes")?;

    let mut dropped = Vec::new();
    for name in invalid {
        // Checked again for each, right before its drop: a build may have
        // finished since the listing.
        if !abandoned(conn, &name).await? {
            continue;
        }
        tracing::warn!(index = %name, "dropping INVALID index");
        // `name` is `format('%I.%I')`-quoted by Postgres itself.
        sqlx::query(&format!("DROP INDEX CONCURRENTLY IF EXISTS {name}"))
            .execute(&mut *conn)
            .await
            .with_context(|| format!("DROP INDEX CONCURRENTLY {name}"))?;
        dropped.push(name);
    }
    Ok(dropped)
}

/// Whether the index `name` exists, is INVALID and is not being built right
/// now.
async fn abandoned(conn: &mut PgConnection, name: &str) -> Result<bool> {
    let state: Option<(bool, bool)> = sqlx::query_as(
        "SELECT i.indisvalid, \
                EXISTS (SELECT 1 FROM pg_stat_progress_create_index p \
                        WHERE p.index_relid = i.indexrelid \
                           OR (p.index_relid = 0 AND p.relid = i.indrelid)) \
         FROM pg_index i \
         WHERE i.indexrelid = to_regclass($1)",
    )
    .bind(name)
    .fetch_optional(&mut *conn)
    .await
    .with_context(|| format!("checking the INVALID index {name}"))?;
    match state {
        Some((false, false)) => Ok(true),
        Some((false, true)) => {
            tracing::warn!(
                index = %name,
                "INVALID index is being built right now by another session; leaving it alone"
            );
            Ok(false)
        }
        Some((true, _)) | None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_url_falls_back_to_database_url() {
        let app = "postgres://app@db/ds";
        let owner = "postgres://owner@db/ds";
        assert_eq!(migration_url(app, None), (app, "DATABASE_URL"));
        assert_eq!(migration_url(app, Some("")), (app, "DATABASE_URL"));
        assert_eq!(migration_url(app, Some("  ")), (app, "DATABASE_URL"));
        assert_eq!(
            migration_url(app, Some(owner)),
            (owner, MIGRATION_DATABASE_URL_ENV)
        );
    }

    #[test]
    fn defaults_fit_inside_the_startup_probe_budget() {
        // api.probes.startup: 450 x 2s = 900s.
        let settings = MigrationSettings::default();
        assert!(settings.statement_timeout < Duration::from_secs(900));
        // Kept at 240s (below the old 300s budget) by decision.
        assert_eq!(settings.statement_timeout, Duration::from_secs(240));
        assert!(settings.lock_timeout < settings.statement_timeout);
    }

    #[test]
    fn lock_retry_backoff_grows_then_holds_and_fits_the_job_budget() {
        let secs: Vec<u64> = (1..=9).map(|n| lock_retry_delay(n).as_secs()).collect();
        assert_eq!(secs, [3, 5, 8, 12, 16, 20, 20, 20, 20]);
        // A zero count (never produced by the loop) is the first delay.
        assert_eq!(lock_retry_delay(0), Duration::from_secs(3));
        // The default: 7 sleeps (84s, at most ~101s jittered), well under the
        // migrate Job's deadline even with a lock_timeout wait per attempt.
        let sleeps: Duration = (1..DEFAULT_LOCK_RETRY_ATTEMPTS)
            .map(|n| jittered(lock_retry_delay(n), 1.2))
            .sum();
        assert!(
            sleeps + DEFAULT_MIGRATION_LOCK_TIMEOUT * DEFAULT_LOCK_RETRY_ATTEMPTS
                < Duration::from_secs(200)
        );
    }

    #[test]
    fn jitter_is_clamped_to_twenty_percent() {
        let base = Duration::from_secs(10);
        assert_eq!(jittered(base, 0.0), Duration::from_secs(8));
        assert_eq!(jittered(base, 1.0), base);
        assert_eq!(jittered(base, 9.0), Duration::from_secs(12));
    }

    #[test]
    fn only_lock_not_available_from_a_migration_is_retryable() {
        use sqlx::migrate::MigrateError;
        // Not database errors: never retried.
        assert_eq!(lock_timeout_version(&MigrateError::Dirty(7)), None);
        assert_eq!(
            lock_timeout_version(&MigrateError::VersionMismatch(7)),
            None
        );
        assert_eq!(
            lock_timeout_version(&MigrateError::ExecuteMigration(
                sqlx::Error::PoolTimedOut,
                7
            )),
            None
        );
        assert_eq!(
            lock_timeout_version(&MigrateError::Execute(sqlx::Error::RowNotFound)),
            None
        );
    }

    #[test]
    fn the_retry_attempts_setting_parses_and_never_goes_below_one() {
        assert_eq!(parse_lock_retry_attempts("5").unwrap(), 5);
        assert_eq!(parse_lock_retry_attempts(" 1 ").unwrap(), 1);
        assert_eq!(parse_lock_retry_attempts("0").unwrap(), 1);
        assert!(parse_lock_retry_attempts("many").is_err());
        assert!(parse_lock_retry_attempts("").is_err());
    }

    /// A scratch schema (so the test's `_sqlx_migrations` is not the real
    /// one) with a table `busy`, and `conn`'s `search_path` pointing at it.
    async fn scratch_schema(conn: &mut PgConnection, schema: &str) {
        for sql in [
            format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
            format!("CREATE SCHEMA {schema}"),
            format!("CREATE TABLE {schema}.busy (id int)"),
            format!("SET search_path = {schema}"),
        ] {
            sqlx::query(&sql)
                .execute(&mut *conn)
                .await
                .expect("scratch schema");
        }
    }

    fn one_migration(sql: &'static str) -> sqlx::migrate::Migrator {
        sqlx::migrate::Migrator {
            migrations: std::borrow::Cow::Owned(vec![sqlx::migrate::Migration::new(
                1,
                "retry_test".into(),
                sqlx::migrate::MigrationType::Simple,
                sql.into(),
                false,
            )]),
            ..sqlx::migrate::Migrator::DEFAULT
        }
    }

    const BUSY_ALTER: &str =
        "SET LOCAL lock_timeout = '300ms'; ALTER TABLE busy ADD COLUMN IF NOT EXISTS c INT;";

    /// Holds ACCESS EXCLUSIVE on `schema.busy` from a second connection
    /// until `release` fires (or for `hold`).
    async fn hold_busy_lock(schema: &str, hold: Duration) -> tokio::task::JoinHandle<()> {
        let mut holder = connect().await;
        sqlx::query("BEGIN")
            .execute(&mut holder)
            .await
            .expect("begin");
        sqlx::query(&format!(
            "LOCK TABLE {schema}.busy IN ACCESS EXCLUSIVE MODE"
        ))
        .execute(&mut holder)
        .await
        .expect("lock");
        tokio::spawn(async move {
            tokio::time::sleep(hold).await;
            sqlx::query("COMMIT")
                .execute(&mut holder)
                .await
                .expect("release");
        })
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn a_lock_timeout_is_retried_until_the_lock_frees() {
        let mut conn = connect().await;
        scratch_schema(&mut conn, "retry_lock_ok").await;
        // Held ~1.2s: attempts 1..3 time out at 300ms, a later one succeeds.
        let holder = hold_busy_lock("retry_lock_ok", Duration::from_millis(1200)).await;
        let retries = std::sync::atomic::AtomicU32::new(0);
        migrate_with_lock_retry(&mut conn, &one_migration(BUSY_ALTER), 8, |_| {
            retries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Duration::from_millis(150)
        })
        .await
        .expect("a later attempt must succeed once the lock is released");
        holder.await.unwrap();
        let retried_count = retries.load(std::sync::atomic::Ordering::SeqCst);
        assert!(retried_count >= 1, "the first attempt must have timed out");
        let has_column: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.columns \
             WHERE table_schema = 'retry_lock_ok' AND table_name = 'busy' AND column_name = 'c')",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert!(has_column);
        sqlx::query("SET search_path = public")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query("DROP SCHEMA retry_lock_ok CASCADE")
            .execute(&mut conn)
            .await
            .unwrap();
    }

    /// A `CREATE INDEX CONCURRENTLY` that waits out `lock_timeout` leaves an
    /// INVALID index; the retry must drop it and build it again, not skip it
    /// (`IF NOT EXISTS`) and record the migration.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn a_concurrent_index_that_timed_out_is_rebuilt_on_retry() {
        let mut conn = connect().await;
        scratch_schema(&mut conn, "retry_lock_index").await;
        // An old transaction that has written to the table: the build waits
        // for it after creating the (still INVALID) index.
        let mut holder = connect().await;
        for sql in ["BEGIN", "INSERT INTO retry_lock_index.busy VALUES (1)"] {
            sqlx::query(sql).execute(&mut holder).await.expect("holder");
        }
        let holder = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            sqlx::query("COMMIT")
                .execute(&mut holder)
                .await
                .expect("release");
        });
        sqlx::query("SET lock_timeout = '300ms'")
            .execute(&mut conn)
            .await
            .unwrap();
        let mut migrator =
            one_migration("CREATE INDEX CONCURRENTLY IF NOT EXISTS busy_id_idx ON busy (id)");
        migrator.migrations.to_mut()[0].no_tx = true;
        let retries = std::sync::atomic::AtomicU32::new(0);
        migrate_with_lock_retry(&mut conn, &migrator, 12, |_| {
            retries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Duration::from_millis(150)
        })
        .await
        .expect("a later attempt must succeed once the transaction ends");
        holder.await.unwrap();
        assert!(
            retries.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "the first attempt must have timed out"
        );
        let valid: bool = sqlx::query_scalar(
            "SELECT indisvalid FROM pg_index \
             WHERE indexrelid = 'retry_lock_index.busy_id_idx'::regclass",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert!(valid, "the index was recorded as built but is INVALID");
        for sql in [
            "SET lock_timeout = 0",
            "SET search_path = public",
            "DROP SCHEMA retry_lock_index CASCADE",
        ] {
            sqlx::query(sql).execute(&mut conn).await.unwrap();
        }
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn a_permanent_lock_fails_with_the_lock_timeout_after_the_last_attempt() {
        let mut conn = connect().await;
        scratch_schema(&mut conn, "retry_lock_stuck").await;
        let holder = hold_busy_lock("retry_lock_stuck", Duration::from_secs(5)).await;
        let sleeps = std::sync::atomic::AtomicU32::new(0);
        let err = migrate_with_lock_retry(&mut conn, &one_migration(BUSY_ALTER), 3, |_| {
            sleeps.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Duration::from_millis(50)
        })
        .await
        .expect_err("the lock never frees");
        assert_eq!(
            sleeps.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "3 attempts, 2 sleeps"
        );
        let text = format!("{err:#}");
        assert!(text.contains("running database migrations"), "{text}");
        assert!(text.contains("lock timeout"), "{text}");
        holder.await.unwrap();
        sqlx::query("SET search_path = public")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query("DROP SCHEMA retry_lock_stuck CASCADE")
            .execute(&mut conn)
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn other_migration_errors_are_not_retried() {
        let mut conn = connect().await;
        scratch_schema(&mut conn, "retry_lock_other").await;
        let sleeps = std::sync::atomic::AtomicU32::new(0);
        migrate_with_lock_retry(
            &mut conn,
            &one_migration("ALTER TABLE no_such_table ADD COLUMN c INT;"),
            8,
            |_| {
                sleeps.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Duration::from_millis(10)
            },
        )
        .await
        .expect_err("the table does not exist");
        assert_eq!(sleeps.load(std::sync::atomic::Ordering::SeqCst), 0);
        sqlx::query("SET search_path = public")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query("DROP SCHEMA retry_lock_other CASCADE")
            .execute(&mut conn)
            .await
            .unwrap();
    }

    /// `MIGRATION_DATABASE_URL` when set and not blank, else
    /// `DATABASE_URL`: the schema owner with the role split.
    fn owner_database_url() -> String {
        let database_url =
            std::env::var("DATABASE_URL").expect("DATABASE_URL must be set to run this test");
        let migration_database_url = std::env::var(MIGRATION_DATABASE_URL_ENV).ok();
        migration_url(&database_url, migration_database_url.as_deref())
            .0
            .to_owned()
    }

    /// As the schema owner (`MIGRATION_DATABASE_URL`, else `DATABASE_URL`):
    /// these tests create tables, drop indexes and run the migrator.
    async fn connect() -> PgConnection {
        let url = owner_database_url();
        PgConnection::connect(&url).await.expect("connect")
    }

    /// A deliberately INVALID index (a unique CIC that fails on duplicate
    /// rows -- exactly what a killed/failed migration leaves) is dropped, a
    /// valid one on the same table is kept, and re-running the CIC then
    /// succeeds.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn heal_drops_an_invalid_index_and_keeps_valid_ones() {
        let mut conn = connect().await;
        for sql in [
            "DROP TABLE IF EXISTS heal_invalid_index_test",
            "CREATE TABLE heal_invalid_index_test (id int, v int)",
            "INSERT INTO heal_invalid_index_test VALUES (1, 1), (2, 1)",
            "CREATE INDEX heal_invalid_index_test_ok ON heal_invalid_index_test (id)",
        ] {
            sqlx::query(sql).execute(&mut conn).await.expect(sql);
        }
        sqlx::query(
            "CREATE UNIQUE INDEX CONCURRENTLY heal_invalid_index_test_v \
             ON heal_invalid_index_test (v)",
        )
        .execute(&mut conn)
        .await
        .expect_err("duplicate values must fail the unique build");

        let valid = |name: &'static str| {
            sqlx::query_scalar::<_, bool>(
                "SELECT i.indisvalid FROM pg_index i \
                 JOIN pg_class c ON c.oid = i.indexrelid WHERE c.relname = $1",
            )
            .bind(name)
        };
        assert_eq!(
            valid("heal_invalid_index_test_v")
                .fetch_optional(&mut conn)
                .await
                .unwrap(),
            Some(false),
            "the failed CIC must have left an INVALID index behind"
        );

        // What the heal asks again before each drop.
        for (name, expected) in [
            ("heal_invalid_index_test_v", true),
            ("heal_invalid_index_test_ok", false),
            ("heal_invalid_index_test_gone", false),
        ] {
            assert_eq!(
                abandoned(&mut conn, name).await.expect("state"),
                expected,
                "{name}"
            );
        }

        let dropped = heal_invalid_indexes(&mut conn).await.expect("heal");
        assert!(
            dropped
                .iter()
                .any(|name| name.ends_with(".heal_invalid_index_test_v")),
            "{dropped:?}"
        );
        assert!(
            valid("heal_invalid_index_test_v")
                .fetch_optional(&mut conn)
                .await
                .unwrap()
                .is_none(),
            "the INVALID index must be gone"
        );
        assert_eq!(
            valid("heal_invalid_index_test_ok")
                .fetch_optional(&mut conn)
                .await
                .unwrap(),
            Some(true),
            "a valid index must be kept"
        );

        // The "retry" now succeeds instead of "relation already exists".
        sqlx::query("DELETE FROM heal_invalid_index_test WHERE id = 2")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query(
            "CREATE UNIQUE INDEX CONCURRENTLY heal_invalid_index_test_v \
             ON heal_invalid_index_test (v)",
        )
        .execute(&mut conn)
        .await
        .expect("the retried CIC must succeed");
        assert!(
            heal_invalid_indexes(&mut conn)
                .await
                .unwrap()
                .iter()
                .all(|name| !name.contains("heal_invalid_index_test")),
            "nothing left to heal"
        );

        sqlx::query("DROP TABLE heal_invalid_index_test")
            .execute(&mut conn)
            .await
            .unwrap();
    }

    /// Account continuity (20261104090200/090300): every foreign key to
    /// `users(id)` is validated and ON UPDATE CASCADE, so re-keying a user
    /// (`UPDATE users SET id = <new sub>`, the api's login callback) carries
    /// their rows along. A new foreign key to `users(id)` without
    /// `ON UPDATE CASCADE` fails here: with NO ACTION the re-key would fail
    /// for every user with a row in that table.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn every_users_foreign_key_cascades_updates() {
        let mut conn = connect().await;
        let rows: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT conrelid::regclass::text || '.' || conname, confupdtype::text, convalidated \
             FROM pg_constraint \
             WHERE contype = 'f' AND confrelid = 'public.users'::regclass \
             ORDER BY 1",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        assert!(rows.len() >= 29, "found only {} foreign keys", rows.len());
        let wrong: Vec<&String> = rows
            .iter()
            .filter(|(_, on_update, validated)| on_update != "c" || !validated)
            .map(|(name, _, _)| name)
            .collect();
        assert!(
            wrong.is_empty(),
            "these foreign keys to users(id) must be validated and ON UPDATE CASCADE: {wrong:?}"
        );

        // And the cascade really runs (in a transaction that is rolled back).
        let mut tx = conn.begin().await.unwrap();
        for sql in [
            "INSERT INTO users (id) VALUES ('u-rekey-old')",
            "INSERT INTO sessions (id, user_id, expires_at) \
             VALUES ('s-rekey', 'u-rekey-old', now() + interval '1 day')",
            "INSERT INTO pinned_lines (user_id, line_id) VALUES ('u-rekey-old', 'wcml')",
            "UPDATE users SET id = 'u-rekey-new' WHERE id = 'u-rekey-old'",
        ] {
            sqlx::query(sql).execute(&mut *tx).await.unwrap();
        }
        let moved: (String, String) = sqlx::query_as(
            "SELECT (SELECT user_id FROM sessions WHERE id = 's-rekey'), \
                    (SELECT user_id FROM pinned_lines WHERE line_id = 'wcml' \
                       AND user_id LIKE 'u-rekey-%')",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(moved, ("u-rekey-new".to_owned(), "u-rekey-new".to_owned()));
        tx.rollback().await.unwrap();
    }

    /// Every foreign key has an index its referential actions can use: one
    /// whose leading columns are exactly the key's, either total or partial
    /// on `<a key column> IS NOT NULL` (a lookup by value implies it).
    /// Without one, each delete or key change in the parent scans the whole
    /// child table (review K3: the notification state tables, whose only
    /// index was a primary key led by `user_id`).
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn every_foreign_key_has_a_usable_index() {
        let mut conn = connect().await;
        let unindexed: Vec<String> = sqlx::query_scalar(
            "SELECT format('%s (%s) -> %s', c.conrelid::regclass, \
                    (SELECT string_agg(a.attname, ', ' ORDER BY k.ord) \
                     FROM unnest(c.conkey) WITH ORDINALITY k(attnum, ord) \
                     JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.attnum), \
                    c.confrelid::regclass) \
             FROM pg_constraint c \
             WHERE c.contype = 'f' \
               AND c.connamespace = ANY (current_schemas(false)::regnamespace[]) \
               AND NOT EXISTS ( \
                 SELECT 1 FROM pg_index i \
                 WHERE i.indrelid = c.conrelid AND i.indisvalid \
                   AND (i.indkey::int2[])[0:cardinality(c.conkey) - 1] @> c.conkey \
                   AND (i.indkey::int2[])[0:cardinality(c.conkey) - 1] <@ c.conkey \
                   AND (i.indpred IS NULL OR EXISTS ( \
                     SELECT 1 FROM unnest(c.conkey) k(attnum) \
                     JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.attnum \
                     WHERE pg_get_expr(i.indpred, i.indrelid) \
                           = format('(%I IS NOT NULL)', a.attname)))) \
             ORDER BY 1",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        assert!(
            unindexed.is_empty(),
            "foreign keys with no index led by their columns: {unindexed:?}"
        );
    }

    /// One `journey_templates` row's target columns: origin, destination,
    /// kind, time, day offset, plan options, usual itinerary.
    type TargetRow = (
        Option<&'static str>,
        Option<&'static str>,
        Option<&'static str>,
        Option<&'static str>,
        i16,
        Option<&'static str>,
        Option<&'static str>,
    );

    async fn insert_target(conn: &mut PgConnection, row: TargetRow) -> sqlx::Result<i64> {
        let (origin, destination, kind, time, offset, options, usual) = row;
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO journey_templates \
             (user_id, days_of_week, origin_crs, destination_crs, target_kind, target_time, \
              target_day_offset, plan_options, usual_itinerary) \
             VALUES ('u-regular', 31, $1, $2, $3, $4::time, $5, $6::jsonb, $7::jsonb) \
             RETURNING id",
        )
        .bind(origin)
        .bind(destination)
        .bind(kind)
        .bind(time)
        .bind(offset)
        .bind(options)
        .bind(usual)
        .fetch_one(conn)
        .await?;
        Ok(id)
    }

    async fn add_regular_user(conn: &mut PgConnection) {
        sqlx::query("INSERT INTO users (id) VALUES ('u-regular')")
            .execute(conn)
            .await
            .unwrap();
    }

    fn constraint_of(error: &sqlx::Error) -> Option<&str> {
        error
            .as_database_error()
            .and_then(sqlx::error::DatabaseError::constraint)
    }

    /// Regular journeys (20261106130000): the three constraints added NOT
    /// VALID are validated by the next migration.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn regular_journey_constraints_are_validated() {
        let mut conn = connect().await;
        let validated: Vec<(String, bool)> = sqlx::query_as(
            "SELECT conname::text, convalidated FROM pg_constraint \
             WHERE conrelid = 'public.journey_templates'::regclass \
               AND conname IN ('journey_templates_target_check', \
                               'journey_templates_paired_fkey', \
                               'journey_templates_paired_not_self') \
             ORDER BY 1",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        assert_eq!(
            validated,
            vec![
                ("journey_templates_paired_fkey".to_owned(), true),
                ("journey_templates_paired_not_self".to_owned(), true),
                ("journey_templates_target_check".to_owned(), true),
            ]
        );
    }

    /// The target check accepts a full target and an old-style template
    /// without one, and rejects a partial target, a bad station code, a day
    /// offset of 2 or a non-object itinerary. In a transaction that is
    /// rolled back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn regular_journey_targets_are_checked() {
        let mut conn = connect().await;
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let accepted: [TargetRow; 3] = [
            (None, None, None, None, 0, None, None),
            (
                Some("WOK"),
                Some("WAT"),
                Some("depart_after"),
                Some("07:45"),
                0,
                Some(r#"{"maxChanges": 1}"#),
                Some(r#"{"legs": []}"#),
            ),
            (
                Some("WAT"),
                Some("WOK"),
                Some("arrive_by"),
                Some("00:30"),
                1,
                None,
                None,
            ),
        ];
        for row in accepted {
            insert_target(&mut tx, row)
                .await
                .unwrap_or_else(|e| panic!("{row:?}: {e}"));
        }
        let rejected: [TargetRow; 8] = [
            // A target with no time.
            (
                Some("WOK"),
                Some("WAT"),
                Some("depart_after"),
                None,
                0,
                None,
                None,
            ),
            // A time with no target.
            (None, None, None, Some("07:45"), 0, None, None),
            // A target with no origin or destination.
            (
                None,
                Some("WAT"),
                Some("depart_after"),
                Some("07:45"),
                0,
                None,
                None,
            ),
            (
                Some("WOK"),
                None,
                Some("arrive_by"),
                Some("07:45"),
                0,
                None,
                None,
            ),
            // A usual itinerary with no target.
            (None, None, None, None, 0, None, Some("{}")),
            (
                Some("wok"),
                Some("WAT"),
                Some("arrive_by"),
                Some("07:45"),
                0,
                None,
                None,
            ),
            (
                Some("WOK"),
                Some("WAT"),
                Some("arrive_by"),
                Some("07:45"),
                2,
                None,
                None,
            ),
            (
                Some("WOK"),
                Some("WAT"),
                Some("arrive_by"),
                Some("07:45"),
                0,
                None,
                Some("[]"),
            ),
        ];
        for row in rejected {
            let mut savepoint = tx.begin().await.unwrap();
            let error = insert_target(&mut savepoint, row)
                .await
                .expect_err("rejected");
            assert_eq!(
                constraint_of(&error),
                Some("journey_templates_target_check"),
                "{row:?}"
            );
            savepoint.rollback().await.unwrap();
        }
        tx.rollback().await.unwrap();
    }

    /// A pair can't point at itself, and deleting one side unlinks the
    /// other (20261106130000). In a transaction that is rolled back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn regular_journey_pairs_unlink_on_delete() {
        let mut conn = connect().await;
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let outbound = (
            Some("WOK"),
            Some("WAT"),
            Some("depart_after"),
            Some("07:45"),
            0,
            None,
            None,
        );
        let back = (
            Some("WAT"),
            Some("WOK"),
            Some("depart_after"),
            Some("17:30"),
            0,
            None,
            None,
        );
        let outbound = insert_target(&mut tx, outbound).await.unwrap();
        let back = insert_target(&mut tx, back).await.unwrap();

        let mut savepoint = tx.begin().await.unwrap();
        let error =
            sqlx::query("UPDATE journey_templates SET paired_template_id = id WHERE id = $1")
                .bind(outbound)
                .execute(&mut *savepoint)
                .await
                .expect_err("paired with itself");
        assert_eq!(
            constraint_of(&error),
            Some("journey_templates_paired_not_self")
        );
        savepoint.rollback().await.unwrap();

        for (id, other) in [(outbound, back), (back, outbound)] {
            sqlx::query("UPDATE journey_templates SET paired_template_id = $2 WHERE id = $1")
                .bind(id)
                .bind(other)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        sqlx::query("DELETE FROM journey_templates WHERE id = $1")
            .bind(back)
            .execute(&mut *tx)
            .await
            .unwrap();
        let (paired,): (Option<i64>,) =
            sqlx::query_as("SELECT paired_template_id FROM journey_templates WHERE id = $1")
                .bind(outbound)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert_eq!(paired, None);
        tx.rollback().await.unwrap();
    }

    /// Regular plan (20261106184000): the status and plan check is
    /// validated, accepts each status and an object plan, and rejects an
    /// unknown status or a non-object plan. In a transaction that is rolled
    /// back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn regular_plan_is_checked() {
        let mut conn = connect().await;
        let (validated,): (bool,) = sqlx::query_as(
            "SELECT convalidated FROM pg_constraint \
             WHERE conrelid = 'public.journeys'::regclass \
               AND conname = 'journeys_regular_plan_check'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert!(validated);
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let (journey,): (i64,) =
            sqlx::query_as("INSERT INTO journeys (user_id) VALUES ('u-regular') RETURNING id")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        let set = "UPDATE journeys SET regular_plan_status = $2, regular_plan = $3::jsonb, \
                   regular_plan_marker = 'm1', regular_planned_at = now() WHERE id = $1";
        for (status, plan) in [
            (None, None),
            (Some("pending"), None),
            (
                Some("suggested"),
                Some(r#"{"choice": null, "alternatives": []}"#),
            ),
            (Some("committed"), Some(r#"{"sweepLegIds": [1]}"#)),
            (Some("no_service"), None),
        ] {
            sqlx::query(set)
                .bind(journey)
                .bind(status)
                .bind(plan)
                .execute(&mut *tx)
                .await
                .unwrap_or_else(|e| panic!("{status:?} {plan:?}: {e}"));
        }
        for (status, plan) in [(Some("chosen"), None), (Some("suggested"), Some("[]"))] {
            let mut savepoint = tx.begin().await.unwrap();
            let error = sqlx::query(set)
                .bind(journey)
                .bind(status)
                .bind(plan)
                .execute(&mut *savepoint)
                .await
                .expect_err("rejected");
            assert_eq!(
                constraint_of(&error),
                Some("journeys_regular_plan_check"),
                "{status:?} {plan:?}"
            );
            savepoint.rollback().await.unwrap();
        }
        tx.rollback().await.unwrap();
    }

    /// Leg outcomes (20261106200000): the check is validated, accepts a
    /// recorded outcome (known or not) and nothing at all, and rejects an
    /// outcome with no `final_recorded_at`. In a transaction that is rolled
    /// back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn leg_final_arrival_is_checked() {
        let mut conn = connect().await;
        let (validated,): (bool,) = sqlx::query_as(
            "SELECT convalidated FROM pg_constraint \
             WHERE conrelid = 'public.journey_legs'::regclass \
               AND conname = 'journey_legs_final_arrival_check'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert!(validated);
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let (leg,): (i64,) = sqlx::query_as(
            "WITH j AS (INSERT INTO journeys (user_id) VALUES ('u-regular') RETURNING id) \
             INSERT INTO journey_legs (journey_id, leg_order, service_date) \
             SELECT id, 1, CURRENT_DATE FROM j RETURNING id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let set = "UPDATE journey_legs SET final_arrival_delay_minutes = $2, \
                   final_train_cancelled = $3, \
                   final_recorded_at = CASE WHEN $4 THEN now() END WHERE id = $1";
        for (delay, cancelled, recorded) in [
            (None, None, false),
            (Some(16), Some(false), true),
            (None, Some(true), true),
            (None, None, true),
        ] {
            sqlx::query(set)
                .bind(leg)
                .bind(delay)
                .bind(cancelled)
                .bind(recorded)
                .execute(&mut *tx)
                .await
                .unwrap_or_else(|e| panic!("{delay:?} {cancelled:?} {recorded}: {e}"));
        }
        for (delay, cancelled) in [(Some(3), None), (None, Some(false))] {
            let mut savepoint = tx.begin().await.unwrap();
            let error = sqlx::query(set)
                .bind(leg)
                .bind(delay)
                .bind(cancelled)
                .bind(false)
                .execute(&mut *savepoint)
                .await
                .expect_err("rejected");
            assert_eq!(
                constraint_of(&error),
                Some("journey_legs_final_arrival_check"),
                "{delay:?} {cancelled:?}"
            );
            savepoint.rollback().await.unwrap();
        }
        tx.rollback().await.unwrap();
    }

    /// Leg snapshots (20261121100000): the three columns exist, are nullable
    /// with no default, a new leg has NULL in them, and the check is
    /// validated, accepts NULL and a JSON object, and rejects any other JSON
    /// value. In a transaction that is rolled back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn leg_final_snapshot_is_nullable_and_checked() {
        let mut conn = connect().await;
        let columns: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT column_name::text, data_type::text, is_nullable::text, column_default::text \
             FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = 'journey_legs' \
               AND column_name IN ('final_snapshot', 'final_snapshot_at', 'final_train_uid') \
             ORDER BY column_name",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        let expected = [
            ("final_snapshot", "jsonb"),
            ("final_snapshot_at", "timestamp with time zone"),
            ("final_train_uid", "text"),
        ];
        assert_eq!(columns.len(), expected.len(), "{columns:?}");
        for ((name, data_type, nullable, default), (want_name, want_type)) in
            columns.iter().zip(expected)
        {
            assert_eq!((name.as_str(), data_type.as_str()), (want_name, want_type));
            assert_eq!(nullable, "YES", "{name}");
            assert_eq!(default, &None, "{name}");
        }
        let (validated,): (bool,) = sqlx::query_as(
            "SELECT convalidated FROM pg_constraint \
             WHERE conrelid = 'public.journey_legs'::regclass \
               AND conname = 'journey_legs_final_snapshot_check'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert!(validated);
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let (leg,): (i64,) = sqlx::query_as(
            "WITH j AS (INSERT INTO journeys (user_id) VALUES ('u-regular') RETURNING id) \
             INSERT INTO journey_legs (journey_id, leg_order, service_date) \
             SELECT id, 1, CURRENT_DATE FROM j RETURNING id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (uid, snapshot, at): (Option<String>, Option<String>, Option<bool>) = sqlx::query_as(
            "SELECT final_train_uid, final_snapshot::text, final_snapshot_at IS NOT NULL \
                 FROM journey_legs WHERE id = $1",
        )
        .bind(leg)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!((uid, snapshot, at), (None, None, Some(false)));
        let set = "UPDATE journey_legs SET final_train_uid = 'C12345', \
                   final_snapshot = $2::jsonb, final_snapshot_at = now() WHERE id = $1";
        for value in [None, Some("{}"), Some(r#"{"stops":[{"crs":"RDG"}]}"#)] {
            sqlx::query(set)
                .bind(leg)
                .bind(value)
                .execute(&mut *tx)
                .await
                .unwrap_or_else(|e| panic!("{value:?}: {e}"));
        }
        for value in ["[]", "[{}]", "1", r#""text""#, "true", "null"] {
            let mut savepoint = tx.begin().await.unwrap();
            let error = sqlx::query(set)
                .bind(leg)
                .bind(value)
                .execute(&mut *savepoint)
                .await
                .expect_err("rejected");
            assert_eq!(
                constraint_of(&error),
                Some("journey_legs_final_snapshot_check"),
                "{value}"
            );
            savepoint.rollback().await.unwrap();
        }
        tx.rollback().await.unwrap();
    }

    /// The call a leg was picked for (20261224200000): both columns are
    /// nullable with no default, an insert that does not name them leaves
    /// NULL, and the check is validated, accepts either time alone and an
    /// arrival at or after the departure, and rejects an earlier one. In a
    /// transaction that is rolled back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn leg_booked_call_is_nullable_and_in_order() {
        let mut conn = connect().await;
        let columns: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT column_name::text, data_type::text, is_nullable::text, column_default::text \
             FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = 'journey_legs' \
               AND column_name IN ('booked_departure', 'booked_arrival') \
             ORDER BY column_name",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();
        let column = |name: &str| {
            (
                name.to_string(),
                "timestamp with time zone".to_string(),
                "YES".to_string(),
                None,
            )
        };
        assert_eq!(
            columns,
            [column("booked_arrival"), column("booked_departure")]
        );
        let (validated,): (bool,) = sqlx::query_as(
            "SELECT convalidated FROM pg_constraint \
             WHERE conrelid = 'public.journey_legs'::regclass \
               AND conname = 'journey_legs_booked_call_check'",
        )
        .fetch_one(&mut conn)
        .await
        .unwrap();
        assert!(validated);
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let (leg, unset): (i64, bool) = sqlx::query_as(
            "WITH j AS (INSERT INTO journeys (user_id) VALUES ('u-regular') RETURNING id) \
             INSERT INTO journey_legs (journey_id, leg_order, service_date) \
             SELECT id, 1, CURRENT_DATE FROM j \
             RETURNING id, booked_departure IS NULL AND booked_arrival IS NULL",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert!(unset);
        let set = "UPDATE journey_legs SET booked_departure = $2::timestamptz, \
                   booked_arrival = $3::timestamptz WHERE id = $1";
        let before_midnight = Some("2026-12-24T23:50:00Z");
        let after_midnight = Some("2026-12-25T00:10:00Z");
        for (departure, arrival) in [
            (before_midnight, after_midnight),
            (before_midnight, before_midnight),
            (before_midnight, None),
            (None, after_midnight),
            (None, None),
        ] {
            sqlx::query(set)
                .bind(leg)
                .bind(departure)
                .bind(arrival)
                .execute(&mut *tx)
                .await
                .unwrap_or_else(|e| panic!("{departure:?} {arrival:?}: {e}"));
        }
        let error = sqlx::query(set)
            .bind(leg)
            .bind(after_midnight)
            .bind(before_midnight)
            .execute(&mut *tx)
            .await
            .expect_err("rejected");
        assert_eq!(
            constraint_of(&error),
            Some("journey_legs_booked_call_check")
        );
        tx.rollback().await.unwrap();
    }

    /// Opaque public ids (20261118100000 to 20261118150200): a row inserted
    /// without naming `public_id` gets a well-formed one from the default,
    /// each table with its own prefix, and the six CHECKs are validated.
    /// In a transaction that is rolled back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn public_ids_default_to_a_prefixed_random_id() {
        let mut conn = connect().await;
        for (table, constraint) in [
            ("journey_legs", "journey_legs_public_id_format"),
            (
                "train_subscriptions",
                "train_subscriptions_public_id_format",
            ),
            ("push_subscriptions", "push_subscriptions_public_id_format"),
            ("group_members", "group_members_public_id_format"),
            ("journey_breaks", "journey_breaks_public_id_format"),
            ("journey_templates", "journey_templates_public_id_format"),
        ] {
            let (validated,): (bool,) = sqlx::query_as(
                "SELECT convalidated FROM pg_constraint \
                 WHERE conrelid = ('public.' || $1)::regclass AND conname = $2",
            )
            .bind(table)
            .bind(constraint)
            .fetch_one(&mut conn)
            .await
            .unwrap();
            assert!(validated, "{constraint}");
        }
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let (journey,): (i64,) =
            sqlx::query_as("INSERT INTO journeys (user_id) VALUES ('u-regular') RETURNING id")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        let (leg,): (String,) = sqlx::query_as(
            "INSERT INTO journey_legs (journey_id, leg_order, service_date) \
             VALUES ($1, 1, CURRENT_DATE) RETURNING public_id",
        )
        .bind(journey)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (tracking,): (String,) = sqlx::query_as(
            "INSERT INTO train_subscriptions (user_id, service_date) \
             VALUES ('u-regular', CURRENT_DATE) RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (device,): (String,) = sqlx::query_as(
            "INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth) \
             VALUES ('u-regular', 'https://push.invalid/public-id', 'k', 'a') \
             RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO groups (id, name, created_by) VALUES ('g-public-id', 'g', 'u-regular')",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        let (member,): (String,) = sqlx::query_as(
            "INSERT INTO group_members (group_id, user_id, role) \
             VALUES ('g-public-id', 'u-regular', 'owner') RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (template,): (String,) = sqlx::query_as(
            "INSERT INTO journey_templates (user_id, days_of_week) \
             VALUES ('u-regular', 31) RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (journey_break,): (String,) = sqlx::query_as(
            "INSERT INTO journey_breaks (journey_id, user_id, cause, fault, severity, \
                                         break_position, fingerprint) \
             VALUES ($1, 'u-regular', 'cancelled', 'operator', 3, 1, 'f') RETURNING public_id",
        )
        .bind(journey)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        for (id, prefix) in [
            (&leg, 'l'),
            (&tracking, 't'),
            (&device, 'd'),
            (&member, 'm'),
            (&template, 'r'),
            (&journey_break, 'b'),
        ] {
            assert_eq!(id.len(), 34, "{id}");
            assert!(id.starts_with(prefix) && id[1..].starts_with('_'), "{id}");
            assert!(
                id[2..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{id}"
            );
        }
        tx.rollback().await.unwrap();
    }

    /// Opaque public ids, wave 3 (20261120100000 to 20261120130200): a row
    /// inserted without naming `public_id` gets a well-formed one from the
    /// default, each table with its own prefix, and the four CHECKs are
    /// validated. In a transaction that is rolled back.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn wave_three_public_ids_default_to_a_prefixed_random_id() {
        let mut conn = connect().await;
        for (table, constraint) in [
            (
                "delegated_deletions",
                "delegated_deletions_public_id_format",
            ),
            (
                "personal_api_tokens",
                "personal_api_tokens_public_id_format",
            ),
            (
                "webhook_destinations",
                "webhook_destinations_public_id_format",
            ),
            ("user_away_periods", "user_away_periods_public_id_format"),
        ] {
            let (validated,): (bool,) = sqlx::query_as(
                "SELECT convalidated FROM pg_constraint \
                 WHERE conrelid = ('public.' || $1)::regclass AND conname = $2",
            )
            .bind(table)
            .bind(constraint)
            .fetch_one(&mut conn)
            .await
            .unwrap();
            assert!(validated, "{constraint}");
        }
        let mut tx = conn.begin().await.unwrap();
        add_regular_user(&mut tx).await;
        let (deletion,): (String,) = sqlx::query_as(
            "INSERT INTO delegated_deletions (user_id, client, journey_id, summary) \
             VALUES ('u-regular', 'web', 1, '{}') RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (token,): (String,) = sqlx::query_as(
            "INSERT INTO personal_api_tokens (user_id, name, token_hash, hint, scopes, \
                                              expires_at) \
             VALUES ('u-regular', 'n', sha256('public-id-test'::bytea), 'abcd', \
                     ARRAY['journeys:read'], now() + interval '1 day') RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (webhook,): (String,) = sqlx::query_as(
            "INSERT INTO webhook_destinations (user_id, kind, name, url) \
             VALUES ('u-regular', 'generic', 'w', 'https://hook.invalid/public-id') \
             RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let (away,): (String,) = sqlx::query_as(
            "INSERT INTO user_away_periods (user_id, starts_on, ends_on) \
             VALUES ('u-regular', CURRENT_DATE, CURRENT_DATE) RETURNING public_id",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        for (id, prefix) in [
            (&deletion, 'x'),
            (&token, 'k'),
            (&webhook, 'w'),
            (&away, 'a'),
        ] {
            assert_eq!(id.len(), 34, "{id}");
            assert!(id.starts_with(prefix) && id[1..].starts_with('_'), "{id}");
            assert!(
                id[2..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{id}"
            );
        }
        tx.rollback().await.unwrap();
    }

    /// `#[sqlx::test]` tests create a database each, which needs CREATEDB:
    /// scripts/db-tests.py's `SQLX_TEST_SKIPS` leaves this module to the
    /// superuser pass.
    mod sqlx_tests {
        /// Wave 2 (20261118140000 to 20261118150200): rows that exist when the
        /// migrations run, as they do in production, are backfilled with a
        /// prefixed id each (distinct, well formed), the CHECK validates over
        /// them, and a row inserted afterwards gets the default. Applies the
        /// migrations up to 20261118130200 (wave 1 and the member prefix), inserts
        /// the rows, then applies the rest.
        #[sqlx::test(migrations = false)]
        #[ignore = "needs DATABASE_URL (a role that can create databases)"]
        async fn wave_two_public_ids_backfill_existing_rows(pool: sqlx::PgPool) {
            const BEFORE: i64 = 20_261_118_130_200;
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
            let mut migrator = sqlx::migrate::Migrator::new(dir.as_path()).await.unwrap();
            let all = migrator.migrations.to_vec();
            assert!(
                all.iter().any(|m| m.version == 20_261_118_150_200),
                "the wave 2 migrations exist"
            );
            migrator.migrations = all
                .iter()
                .filter(|m| m.version <= BEFORE)
                .cloned()
                .collect::<Vec<_>>()
                .into();
            migrator.run(&pool).await.unwrap();

            sqlx::query("INSERT INTO users (id) VALUES ('u-wave-two')")
                .execute(&pool)
                .await
                .unwrap();
            let (journey,): (i64,) =
                sqlx::query_as("INSERT INTO journeys (user_id) VALUES ('u-wave-two') RETURNING id")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            for _ in 0..3 {
                sqlx::query(
                    "INSERT INTO journey_templates (user_id, days_of_week) VALUES ('u-wave-two', 31)",
                )
                .execute(&pool)
                .await
                .unwrap();
            }
            // At most one break is open per journey: one is open, the others
            // are resolved.
            for status in ["open", "dismissed", "recovered"] {
                sqlx::query(
                    "INSERT INTO journey_breaks (journey_id, user_id, cause, fault, severity, \
                                                 break_position, fingerprint, status) \
                     VALUES ($1, 'u-wave-two', 'cancelled', 'operator', 3, 1, 'f', $2)",
                )
                .bind(journey)
                .bind(status)
                .execute(&pool)
                .await
                .unwrap();
            }

            migrator.migrations = all.into();
            migrator.run(&pool).await.unwrap();

            for (table, prefix) in [("journey_templates", 'r'), ("journey_breaks", 'b')] {
                let ids: Vec<String> =
                    sqlx::query_scalar(&format!("SELECT public_id FROM {table} ORDER BY id"))
                        .fetch_all(&pool)
                        .await
                        .unwrap();
                assert_eq!(ids.len(), 3, "{table}");
                let distinct: std::collections::BTreeSet<&String> = ids.iter().collect();
                assert_eq!(distinct.len(), 3, "{table}: backfilled ids are distinct");
                for id in &ids {
                    assert_eq!(id.len(), 34, "{id}");
                    assert!(id.starts_with(prefix) && id[1..].starts_with('_'), "{id}");
                    assert!(
                        id[2..]
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                        "{id}"
                    );
                }
            }

            // The default fills a row inserted after the migrations.
            let (fresh,): (String,) = sqlx::query_as(
                "INSERT INTO journey_templates (user_id, days_of_week) \
                 VALUES ('u-wave-two', 31) RETURNING public_id",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert!(fresh.starts_with("r_") && fresh.len() == 34, "{fresh}");
            let (matching,): (i64,) =
                sqlx::query_as("SELECT count(*) FROM journey_templates WHERE public_id = $1")
                    .bind(&fresh)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(matching, 1);
        }

        /// Wave 3 (20261120100000 to 20261120130200): rows that exist when
        /// the migrations run (`delegated_deletions`, `personal_api_tokens`,
        /// `webhook_destinations`, `user_away_periods`) are backfilled with
        /// a distinct, well-formed, prefixed id each, the CHECKs validate
        /// over them, and a row inserted afterwards gets the default.
        /// Applies the migrations up to 20261118150200 (waves 1 and 2),
        /// inserts the rows, then applies the rest.
        #[sqlx::test(migrations = false)]
        #[ignore = "needs DATABASE_URL (a role that can create databases)"]
        async fn wave_three_public_ids_backfill_existing_rows(pool: sqlx::PgPool) {
            const BEFORE: i64 = 20_261_118_150_200;
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
            let mut migrator = sqlx::migrate::Migrator::new(dir.as_path()).await.unwrap();
            let all = migrator.migrations.to_vec();
            assert!(
                all.iter().any(|m| m.version == 20_261_120_130_200),
                "the wave 3 migrations exist"
            );
            migrator.migrations = all
                .iter()
                .filter(|m| m.version <= BEFORE)
                .cloned()
                .collect::<Vec<_>>()
                .into();
            migrator.run(&pool).await.unwrap();

            sqlx::query("INSERT INTO users (id) VALUES ('u-wave-three')")
                .execute(&pool)
                .await
                .unwrap();
            for n in 0_i32..3 {
                sqlx::query(
                    "INSERT INTO delegated_deletions (user_id, client, journey_id, summary) \
                     VALUES ('u-wave-three', 'web', $1, '{}')",
                )
                .bind(i64::from(n))
                .execute(&pool)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO personal_api_tokens (user_id, name, token_hash, hint, \
                                                      scopes, expires_at) \
                     VALUES ('u-wave-three', 'n', sha256(convert_to($1::text, 'UTF8')), \
                             'abcd', ARRAY['journeys:read'], now() + interval '1 day')",
                )
                .bind(n.to_string())
                .execute(&pool)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO webhook_destinations (user_id, kind, name, url) \
                     VALUES ('u-wave-three', 'generic', 'w', 'https://hook.invalid/' || $1::text)",
                )
                .bind(n.to_string())
                .execute(&pool)
                .await
                .unwrap();
                sqlx::query(
                    "INSERT INTO user_away_periods (user_id, starts_on, ends_on) \
                     VALUES ('u-wave-three', CURRENT_DATE + $1::int, CURRENT_DATE + $1::int)",
                )
                .bind(n)
                .execute(&pool)
                .await
                .unwrap();
            }

            migrator.migrations = all.into();
            migrator.run(&pool).await.unwrap();

            for (table, prefix) in [
                ("delegated_deletions", 'x'),
                ("personal_api_tokens", 'k'),
                ("webhook_destinations", 'w'),
                ("user_away_periods", 'a'),
            ] {
                let ids: Vec<String> =
                    sqlx::query_scalar(&format!("SELECT public_id FROM {table} ORDER BY id"))
                        .fetch_all(&pool)
                        .await
                        .unwrap();
                assert_eq!(ids.len(), 3, "{table}");
                let distinct: std::collections::BTreeSet<&String> = ids.iter().collect();
                assert_eq!(distinct.len(), 3, "{table}: backfilled ids are distinct");
                for id in &ids {
                    assert_eq!(id.len(), 34, "{id}");
                    assert!(id.starts_with(prefix) && id[1..].starts_with('_'), "{id}");
                    assert!(
                        id[2..]
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                        "{id}"
                    );
                }
            }

            // The default fills a row inserted after the migrations.
            let fresh: [(String, char); 4] = [
                (
                    sqlx::query_scalar(
                        "INSERT INTO delegated_deletions (user_id, client, journey_id, summary) \
                         VALUES ('u-wave-three', 'web', 9, '{}') RETURNING public_id",
                    )
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                    'x',
                ),
                (
                    sqlx::query_scalar(
                        "INSERT INTO personal_api_tokens (user_id, name, token_hash, hint, \
                                                          scopes, expires_at) \
                         VALUES ('u-wave-three', 'n', sha256('later'::bytea), 'abcd', \
                                 ARRAY['journeys:read'], now() + interval '1 day') \
                         RETURNING public_id",
                    )
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                    'k',
                ),
                (
                    sqlx::query_scalar(
                        "INSERT INTO webhook_destinations (user_id, kind, name, url) \
                         VALUES ('u-wave-three', 'generic', 'w', 'https://hook.invalid/later') \
                         RETURNING public_id",
                    )
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                    'w',
                ),
                (
                    sqlx::query_scalar(
                        "INSERT INTO user_away_periods (user_id, starts_on, ends_on) \
                         VALUES ('u-wave-three', CURRENT_DATE + 30, CURRENT_DATE + 30) \
                         RETURNING public_id",
                    )
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
                    'a',
                ),
            ];
            for (id, prefix) in &fresh {
                assert!(
                    id.starts_with(*prefix) && id[1..].starts_with('_') && id.len() == 34,
                    "{id}"
                );
            }
        }

        /// Leg snapshots (20261121100000 to 20261121100100): legs that exist
        /// when the migrations run, a leg with a recorded outcome and one
        /// without, keep every value they had and get NULL in the three new
        /// columns. Applies the migrations up to 20261120130200, inserts the
        /// legs, then applies the rest.
        #[sqlx::test(migrations = false)]
        #[ignore = "needs DATABASE_URL (a role that can create databases)"]
        async fn leg_snapshot_columns_leave_existing_legs_untouched(pool: sqlx::PgPool) {
            const BEFORE: i64 = 20_261_120_130_200;
            type LegRow = (i32, Option<i32>, Option<bool>, bool, bool);
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
            let mut migrator = sqlx::migrate::Migrator::new(dir.as_path()).await.unwrap();
            let all = migrator.migrations.to_vec();
            assert!(
                all.iter().any(|m| m.version == 20_261_121_100_100),
                "the leg snapshot migrations exist"
            );
            migrator.migrations = all
                .iter()
                .filter(|m| m.version <= BEFORE)
                .cloned()
                .collect::<Vec<_>>()
                .into();
            migrator.run(&pool).await.unwrap();

            sqlx::query("INSERT INTO users (id) VALUES ('u-leg-snapshot')")
                .execute(&pool)
                .await
                .unwrap();
            let (journey,): (i64,) = sqlx::query_as(
                "INSERT INTO journeys (user_id) VALUES ('u-leg-snapshot') RETURNING id",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            for (order, recorded) in [(1_i32, true), (2, false)] {
                sqlx::query(
                    "INSERT INTO journey_legs (journey_id, leg_order, origin_crs, \
                                               destination_crs, service_date, \
                                               final_arrival_delay_minutes, \
                                               final_train_cancelled, final_recorded_at) \
                     VALUES ($1, $2, 'PAD', 'RDG', DATE '2026-10-01', \
                             CASE WHEN $3 THEN 17 END, CASE WHEN $3 THEN false END, \
                             CASE WHEN $3 THEN now() END)",
                )
                .bind(journey)
                .bind(order)
                .bind(recorded)
                .execute(&pool)
                .await
                .unwrap();
            }

            migrator.migrations = all.into();
            migrator.run(&pool).await.unwrap();

            let legs: Vec<LegRow> = sqlx::query_as(
                "SELECT leg_order, final_arrival_delay_minutes, final_train_cancelled, \
                        final_recorded_at IS NOT NULL, \
                        final_train_uid IS NULL AND final_snapshot IS NULL \
                            AND final_snapshot_at IS NULL \
                 FROM journey_legs WHERE journey_id = $1 ORDER BY leg_order",
            )
            .bind(journey)
            .fetch_all(&pool)
            .await
            .unwrap();
            assert_eq!(
                legs,
                vec![
                    (1, Some(17), Some(false), true, true),
                    (2, None, None, false, true),
                ]
            );
        }
    }

    /// The `public_id` columns this schema is allowed to have, with the
    /// prefix each one's ids carry. A new table that gets one must add
    /// itself here (and follow the journeys pattern: a validated
    /// `CHECK (public_id IS NOT NULL AND public_id ~ '^<prefix>_[0-9a-f]{32}$')`,
    /// a unique index and a `'<prefix>_' || replace(gen_random_uuid()::text,
    /// '-', '')` default), with a prefix no other table uses.
    const PUBLIC_ID_TABLES: [(&str, &str); 11] = [
        ("delegated_deletions", "x"),
        ("group_members", "m"),
        ("journey_breaks", "b"),
        ("journey_legs", "l"),
        ("journey_templates", "r"),
        ("journeys", "j"),
        ("personal_api_tokens", "k"),
        ("push_subscriptions", "d"),
        ("train_subscriptions", "t"),
        ("user_away_periods", "a"),
        ("webhook_destinations", "w"),
    ];

    /// Schema-wide guard (DS-534): every column named `public_id` in the
    /// public schema is listed in [`PUBLIC_ID_TABLES`], has a validated
    /// CHECK on the `<prefix>_` and 32 hex digits shape, a valid unique
    /// index of its own and a default that yields the prefix, and no two
    /// tables share a prefix. `group_members.public_id` once shipped bare
    /// with no format CHECK; this is what stops that recurring.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn every_public_id_column_has_a_prefix_a_check_an_index_and_a_default() {
        let mut conn = connect().await;
        let columns: Vec<(String, i16)> = sqlx::query_as(
            "SELECT c.relname::text, a.attnum \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = 'public' AND a.attname = 'public_id' \
               AND NOT a.attisdropped AND c.relkind IN ('r', 'p') \
             ORDER BY c.relname COLLATE \"C\"",
        )
        .fetch_all(&mut conn)
        .await
        .unwrap();

        let found: Vec<&str> = columns.iter().map(|(table, _)| table.as_str()).collect();
        let allowed: Vec<&str> = PUBLIC_ID_TABLES.iter().map(|(table, _)| *table).collect();
        assert_eq!(
            found, allowed,
            "the public schema's `public_id` columns differ from PUBLIC_ID_TABLES in \
             crates/ds-store/src/migrate.rs: a new table with a `public_id` column must add \
             itself there with its own prefix (and the validated CHECK, unique index and \
             prefixed default the others have); a removed one must leave"
        );

        let mut prefixes = std::collections::BTreeSet::new();
        for ((table, attnum), (_, prefix)) in columns.iter().zip(PUBLIC_ID_TABLES) {
            assert!(
                prefixes.insert(prefix),
                "{table}: the prefix {prefix}_ is used by another table too"
            );
            let shape = format!("'^{prefix}_[0-9a-f]{{32}}$'");

            let checks: Vec<(String, bool)> = sqlx::query_as(
                "SELECT pg_get_constraintdef(oid), convalidated FROM pg_constraint \
                 WHERE conrelid = ('public.' || $1)::regclass AND contype = 'c' \
                   AND conkey = ARRAY[$2::int2] \
                   AND position('[0-9a-f]{32}' in pg_get_constraintdef(oid)) > 0",
            )
            .bind(table)
            .bind(attnum)
            .fetch_all(&mut conn)
            .await
            .unwrap();
            assert!(
                checks
                    .iter()
                    .any(|(def, validated)| *validated && def.contains(&shape)),
                "{table}.public_id needs a validated CHECK matching {shape}, found {checks:?}"
            );

            let (indexes,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM pg_index i \
                 WHERE i.indrelid = ('public.' || $1)::regclass \
                   AND i.indisunique AND i.indisvalid AND i.indnatts = 1 \
                   AND i.indpred IS NULL AND i.indkey[0] = $2::int2",
            )
            .bind(table)
            .bind(attnum)
            .fetch_one(&mut conn)
            .await
            .unwrap();
            assert_eq!(
                indexes, 1,
                "{table}.public_id needs a valid unique index on the column alone"
            );

            let default: Option<String> = sqlx::query_scalar(
                "SELECT pg_get_expr(d.adbin, d.adrelid) FROM pg_attrdef d \
                 WHERE d.adrelid = ('public.' || $1)::regclass AND d.adnum = $2",
            )
            .bind(table)
            .bind(attnum)
            .fetch_optional(&mut conn)
            .await
            .unwrap();
            let default = default.unwrap_or_default();
            assert!(
                default.contains(&format!("'{prefix}_'")) && default.contains("gen_random_uuid"),
                "{table}.public_id's default must be '{prefix}_' || replace(gen_random_uuid()\
                 ::text, '-', ''), found {default:?}"
            );
        }
    }

    /// The whole startup path against an already-migrated database: takes the
    /// lock, heals, finds nothing pending, releases the lock.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn run_is_a_no_op_on_a_migrated_database_and_releases_its_lock() {
        let url = owner_database_url();
        let base: PgConnectOptions = url.parse().unwrap();
        run(base, MigrationSettings::default())
            .await
            .expect("migrations already applied");
        let mut conn = connect().await;
        let free: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(MIGRATION_LOCK_KEY)
            .fetch_one(&mut conn)
            .await
            .unwrap();
        assert!(free, "run() must release the migration lock");
        sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(MIGRATION_LOCK_KEY)
            .execute(&mut conn)
            .await
            .unwrap();
    }

    /// A database migrated past this build (an applied migration it doesn't
    /// embed, as after release N's migrate hook) still migrates: an older
    /// api pod or `ds-migrate` must not crash-loop on `VersionMissing`.
    /// The checksums of the migrations both know are still compared.
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                migrate::tests -- --ignored --test-threads=1`"]
    async fn run_accepts_a_database_migrated_past_the_build() {
        const FUTURE: i64 = 99_991_231_235_959;
        let url = owner_database_url();
        let base: PgConnectOptions = url.parse().unwrap();
        run(base.clone(), MigrationSettings::default())
            .await
            .expect("migrations apply");
        let mut conn = connect().await;
        sqlx::query(
            "INSERT INTO _sqlx_migrations \
                 (version, description, success, checksum, execution_time) \
             VALUES ($1, 'from a newer core', true, '\\x00', 0)",
        )
        .bind(FUTURE)
        .execute(&mut conn)
        .await
        .unwrap();
        let ahead = run(base.clone(), MigrationSettings::default()).await;

        // A known migration whose recorded checksum differs still fails.
        let newest = MIGRATOR.migrations.last().unwrap().version;
        let checksum: Vec<u8> =
            sqlx::query_scalar("SELECT checksum FROM _sqlx_migrations WHERE version = $1")
                .bind(newest)
                .fetch_one(&mut conn)
                .await
                .unwrap();
        sqlx::query("UPDATE _sqlx_migrations SET checksum = '\\x00' WHERE version = $1")
            .bind(newest)
            .execute(&mut conn)
            .await
            .unwrap();
        let edited = run(base, MigrationSettings::default()).await;

        sqlx::query("UPDATE _sqlx_migrations SET checksum = $2 WHERE version = $1")
            .bind(newest)
            .bind(checksum)
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version = $1")
            .bind(FUTURE)
            .execute(&mut conn)
            .await
            .unwrap();
        ahead.expect("a database ahead of the build must still migrate");
        let err = format!("{:#}", edited.expect_err("a checksum mismatch must fail"));
        assert!(
            err.contains("was previously applied but has been modified"),
            "{err}"
        );
    }

    #[test]
    fn the_migrator_ignores_migrations_it_does_not_embed() {
        assert!(MIGRATOR.ignore_missing);
        assert!(MIGRATOR.locking);
        assert!(!MIGRATOR.migrations.is_empty());
    }

    /// With the role split (docs/postgres-app-role.md; CI's per-service run,
    /// `scripts/test-postgres-roles.py --mode per-service`), proves the
    /// suite really ran as a service's own DML-only role and the migrations
    /// as a separate owner: the `DATABASE_URL` role is no superuser and may
    /// not create, alter or truncate anything, while the
    /// `MIGRATION_DATABASE_URL` role owns schema public and every table in
    /// it. Passes trivially (checks nothing) when `DATABASE_URL` is a
    /// superuser (the ordinary single-role run) or is the owner itself (the
    /// role-split passes that run the suites as the owner, since the shared
    /// app role was dropped in release E).
    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=<service role> \
                MIGRATION_DATABASE_URL=<owner> cargo test -p ds-store migrate::tests -- --ignored \
                --test-threads=1`"]
    async fn a_service_role_has_dml_only_and_the_owner_owns_the_schema() {
        let app_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
        let mut app = PgConnection::connect(&app_url)
            .await
            .expect("connect as the service role");
        let app_is_superuser: bool =
            sqlx::query_scalar("SELECT rolsuper FROM pg_roles WHERE rolname = current_user")
                .fetch_one(&mut app)
                .await
                .unwrap();
        if app_is_superuser {
            eprintln!("DATABASE_URL is a superuser: not a role-split run, nothing to check");
            return;
        }
        let owner_name: String = {
            let mut owner = connect().await;
            sqlx::query_scalar("SELECT current_user::text")
                .fetch_one(&mut owner)
                .await
                .unwrap()
        };
        let app_name: String = sqlx::query_scalar("SELECT current_user::text")
            .fetch_one(&mut app)
            .await
            .unwrap();
        if owner_name == app_name {
            eprintln!("DATABASE_URL is the owner: not a service-role run, nothing to check");
            return;
        }

        for ddl in [
            "CREATE TABLE app_role_must_not_create (id int)",
            "CREATE UNLOGGED TABLE app_role_must_not_create (id int)",
            "ALTER TABLE users ADD COLUMN app_role_must_not_add int",
            "TRUNCATE corpus_deliveries",
            "DROP INDEX IF EXISTS schedule_destination_departures_publish_keys_probe",
            "CREATE INDEX app_role_must_not_index ON users (id)",
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, \
             execution_time) VALUES (-1, 'app', true, '\\x00', 0)",
        ] {
            let err = sqlx::query(ddl)
                .execute(&mut app)
                .await
                .expect_err(&format!("the service role must not be able to run: {ddl}"));
            assert_eq!(
                err.as_database_error()
                    .and_then(sqlx::error::DatabaseError::code)
                    .as_deref(),
                Some("42501"),
                "{ddl}: expected insufficient_privilege, got {err}"
            );
        }
        let (schema_owner, foreign_tables): (String, Vec<String>) = sqlx::query_as(
            "SELECT (SELECT nspowner::regrole::text FROM pg_namespace WHERE nspname = 'public'), \
                    COALESCE((SELECT array_agg(c.relname::text ORDER BY c.relname) \
                              FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                              WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p', 'S') \
                                AND pg_get_userbyid(c.relowner) <> $1 \
                                AND NOT EXISTS (SELECT 1 FROM pg_depend d \
                                                WHERE d.objid = c.oid AND d.deptype = 'e')), \
                             '{}')",
        )
        .bind(&owner_name)
        .fetch_one(&mut app)
        .await
        .unwrap();
        assert_eq!(schema_owner, owner_name, "schema public's owner");
        assert!(
            foreign_tables.is_empty(),
            "tables/sequences in public not owned by {owner_name}: {foreign_tables:?}"
        );
    }
}
