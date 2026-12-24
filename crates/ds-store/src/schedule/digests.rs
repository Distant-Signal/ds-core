//! Per-date content digests, so a schedule publish can skip a service date
//! whose rows have not changed (DS-638).
//!
//! # The problem
//!
//! `schedule-reference` publishes twice a day through the diff protocol
//! ([`SchedulePublishPart`]). The main tables are already diff-published
//! (about 1% of the rows change per publish), but every publish still stages
//! the keys of every row of the whole 61-day window in the unlogged
//! `*_publish_keys` tables and probes the stored copy of every row,
//! whatever changed.
//!
//! # The design
//!
//! The publisher resolves a date's rows from its in-memory CIF index before
//! any database work, one date at a time, sorted. [`DateDigester`] hashes
//! them as they are produced (SHA-256 over a canonical encoding of each row,
//! plus [`PUBLISHER_VERSION`] and the product name, so a code change
//! invalidates every digest). Each product keeps the digest of the last
//! completely published row stream per date in `schedule_publish_digests`.
//! With [`PublishOptions::skip_unchanged_dates`] on, [`publish_date`] skips
//! a date whose freshly computed digest equals the stored one: no staging,
//! no probes, no deletes. Otherwise the existing diff path runs and its
//! final chunk stores the digest in the same transaction as the diff-delete
//! ([`store_covered_digests`], via the `*_with_digests` part functions), so a
//! stored digest means "this exact row stream was published completely".
//! A final chunk whose staged key count did not match the publisher's total
//! (it deletes nothing) stores no digest, so the date is retried in full.
//!
//! # Correctness rules
//!
//! - **Off by default.** With `skip_unchanged_dates` false nothing reads or
//!   writes `schedule_publish_digests`, so a service can ship this code
//!   before the table exists or its role has the grant, and the publish is
//!   exactly today's. The digests are then not kept up to date, though:
//!   before turning the option on again after a run with it off, publish
//!   once with [`PublishOptions::force_full`] (or [`clear_all_digests`]).
//! - **Any other writer clears.** A digest says the table matched the
//!   publisher's rows when the digest was stored. A writer that changes the
//!   rows of a published date out of band must call [`clear_digest`] for
//!   that date (and product) in its own transaction, or the next
//!   skip-enabled publish would trust a stale digest. The aggregator's
//!   prune of past dates needs no clear (those dates are never published
//!   again; [`prune_digests_before`] drops their digests).
//! - **A weekly forced pass.** [`PublishOptions::force_full`] ignores the
//!   stored digests, runs every date through the diff path and re-records
//!   them, which also repairs a date changed by a writer that forgot to
//!   clear.
//! - **A date can only be skipped if it is in the stored map**, which is
//!   read once per publish ([`load_digests`]) before any date is published;
//!   a date this publish stores is not skipped by the same publish.

use std::collections::HashMap;
use std::future::Future;

use anyhow::{Result, bail};
use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use super::publish::{
    PublishPartResult, ScheduleCallingPointsFullRow, ScheduleDestinationDeparturesRow,
    SchedulePublishPart, finish_schedule_calling_points_full_publish_without_rows_with_digests,
    finish_schedule_destination_departures_publish_without_rows_with_digests,
    upsert_schedule_calling_points_full_publish_part_with_digests,
    upsert_schedule_destination_departures_publish_part_with_digests,
};

/// Folded into every digest. Bump it whenever the publisher's resolution of
/// rows changes in a way the rows themselves do not show (the rows are
/// hashed in full, so a different row is already a different digest), or
/// when this module's canonical encoding changes: every stored digest then
/// stops matching and every date is republished once through the diff path.
pub const PUBLISHER_VERSION: u32 = 1;

/// Length of a digest in bytes (SHA-256); the table's CHECK enforces it.
pub const DIGEST_LEN: usize = 32;

const DOMAIN_TAG: &[u8] = b"ds-store/schedule-publish-digest\0";

/// `store_schedule_publish_dates_total{product, outcome}`: the dates of a
/// publish by what [`publish_date`] did -- `skipped` (digest matched, no
/// database work), `changed` (the diff path wrote or deleted a row) or
/// `unchanged` (the diff path ran and found nothing to write).
pub const SCHEDULE_PUBLISH_DATES_METRIC: &str = "store_schedule_publish_dates_total";

const DATE_OUTCOMES: [&str; 3] = ["skipped", "changed", "unchanged"];

/// A SHA-256 of one date's resolved row stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DateDigest([u8; DIGEST_LEN]);

impl DateDigest {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// A digest read back from the table, or `None` if it is not
    /// [`DIGEST_LEN`] bytes.
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; DIGEST_LEN]>::try_from(bytes).ok().map(Self)
    }

    /// Lower-case hex, for logs.
    pub fn to_hex(&self) -> String {
        use std::fmt::Write as _;
        self.0.iter().fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
    }
}

// ---------------------------------------------------------------------
// Canonical row encoding
// ---------------------------------------------------------------------

/// Appends a row's canonical bytes: fixed-width big-endian integers,
/// length-prefixed strings, a presence byte before every optional value. No
/// field can run into its neighbour, and NULL differs from every value.
#[derive(Debug, Default)]
pub struct RowEncoder {
    buf: Vec<u8>,
}

impl RowEncoder {
    pub fn i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_be_bytes());
    }

    pub fn str(&mut self, v: &str) {
        let len = u32::try_from(v.len()).unwrap_or(u32::MAX);
        self.buf.extend_from_slice(&len.to_be_bytes());
        self.buf.extend_from_slice(v.as_bytes());
    }

    pub fn date(&mut self, v: NaiveDate) {
        self.buf
            .extend_from_slice(&v.num_days_from_ce().to_be_bytes());
    }

    pub fn time(&mut self, v: NaiveTime) {
        self.buf
            .extend_from_slice(&v.num_seconds_from_midnight().to_be_bytes());
        self.buf.extend_from_slice(&v.nanosecond().to_be_bytes());
    }

    pub fn opt_str(&mut self, v: Option<&str>) {
        self.presence(v.is_some());
        if let Some(v) = v {
            self.str(v);
        }
    }

    pub fn opt_time(&mut self, v: Option<NaiveTime>) {
        self.presence(v.is_some());
        if let Some(v) = v {
            self.time(v);
        }
    }

    pub fn opt_bool(&mut self, v: Option<bool>) {
        self.presence(v.is_some());
        if let Some(v) = v {
            self.buf.push(u8::from(v));
        }
    }

    fn presence(&mut self, present: bool) {
        self.buf.push(u8::from(present));
    }
}

/// A published row whose content a date's digest covers.
pub trait DigestRow {
    /// The product (its table's name): part of every digest and the key of
    /// the digest table.
    const PRODUCT: &'static str;

    fn service_date(&self) -> NaiveDate;

    /// Appends EVERY column the publish writes, in a fixed order. An
    /// implementation destructures `self` exhaustively, so a new field is a
    /// compile error here until it is hashed too.
    fn encode(&self, out: &mut RowEncoder);
}

impl DigestRow for ScheduleDestinationDeparturesRow {
    const PRODUCT: &'static str = "schedule_destination_departures";

    fn service_date(&self) -> NaiveDate {
        self.service_date
    }

    fn encode(&self, out: &mut RowEncoder) {
        let Self {
            service_date,
            destination_crs,
            scheduled,
            day_offset,
            train_uid,
            origin_crs,
            true_origin_crs,
            calling_point_arrival,
            destination_arrival,
            destination_arrival_day_offset,
            operator_atoc,
            headcode,
            rsid,
            public_departure,
            public_calling_point_arrival,
            public_destination_arrival,
            can_board,
            can_alight,
        } = self;
        out.date(*service_date);
        out.str(destination_crs);
        out.time(*scheduled);
        out.i16(*day_offset);
        out.str(train_uid);
        out.str(origin_crs);
        out.opt_str(true_origin_crs.as_deref());
        out.opt_time(*calling_point_arrival);
        out.opt_time(*destination_arrival);
        out.i16(*destination_arrival_day_offset);
        out.opt_str(operator_atoc.as_deref());
        out.opt_str(headcode.as_deref());
        out.opt_str(rsid.as_deref());
        out.opt_time(*public_departure);
        out.opt_time(*public_calling_point_arrival);
        out.opt_time(*public_destination_arrival);
        out.opt_bool(*can_board);
        out.opt_bool(*can_alight);
    }
}

impl DigestRow for ScheduleCallingPointsFullRow {
    const PRODUCT: &'static str = "schedule_calling_points_full";

    fn service_date(&self) -> NaiveDate {
        self.service_date
    }

    fn encode(&self, out: &mut RowEncoder) {
        let Self {
            service_date,
            uid,
            seq,
            tiploc,
            kind,
            booked_arrival,
            booked_departure,
            day_offset,
            platform,
            public_arrival,
            public_departure,
            working_arrival,
            working_departure,
            working_pass,
            can_board,
            can_alight,
            request_stop,
        } = self;
        out.date(*service_date);
        out.str(uid);
        out.i16(*seq);
        out.str(tiploc);
        out.str(kind);
        out.opt_time(*booked_arrival);
        out.opt_time(*booked_departure);
        out.i16(*day_offset);
        out.opt_str(platform.as_deref());
        out.opt_time(*public_arrival);
        out.opt_time(*public_departure);
        out.opt_time(*working_arrival);
        out.opt_time(*working_departure);
        out.opt_time(*working_pass);
        out.opt_bool(*can_board);
        out.opt_bool(*can_alight);
        out.opt_bool(*request_stop);
    }
}

// ---------------------------------------------------------------------
// The streaming digest
// ---------------------------------------------------------------------

/// A streaming digest of one date's rows, in the order the publisher emits
/// them (the order is part of the digest). Cheap: no database work.
#[derive(Debug)]
pub struct DateDigester {
    hasher: Sha256,
    scratch: RowEncoder,
    rows: u64,
}

impl DateDigester {
    pub fn new(product: &str, service_date: NaiveDate) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(DOMAIN_TAG);
        hasher.update(PUBLISHER_VERSION.to_be_bytes());
        let mut header = RowEncoder::default();
        header.str(product);
        header.date(service_date);
        hasher.update(&header.buf);
        Self {
            hasher,
            scratch: RowEncoder::default(),
            rows: 0,
        }
    }

    /// Hashes the next row. Each row is framed by its encoded length.
    pub fn push<R: DigestRow>(&mut self, row: &R) {
        self.scratch.buf.clear();
        row.encode(&mut self.scratch);
        let len = u32::try_from(self.scratch.buf.len()).unwrap_or(u32::MAX);
        self.hasher.update(len.to_be_bytes());
        self.hasher.update(&self.scratch.buf);
        self.rows += 1;
    }

    /// The digest; the row count is hashed last, so a date with no rows has
    /// a digest of its own.
    pub fn finish(mut self) -> DateDigest {
        self.hasher.update(self.rows.to_be_bytes());
        DateDigest(self.hasher.finalize().into())
    }
}

/// The digest of `rows` as one date's stream, in order.
pub fn digest_rows<R: DigestRow>(service_date: NaiveDate, rows: &[R]) -> DateDigest {
    let mut digester = DateDigester::new(R::PRODUCT, service_date);
    for row in rows {
        digester.push(row);
    }
    digester.finish()
}

// ---------------------------------------------------------------------
// The digest table
// ---------------------------------------------------------------------

/// Every stored digest of `product`, by service date. Read once per publish.
/// A stored value that is not [`DIGEST_LEN`] bytes cannot match and is left
/// out, so its date is republished.
pub async fn load_digests(pool: &PgPool, product: &str) -> Result<HashMap<NaiveDate, Vec<u8>>> {
    let rows: Vec<(NaiveDate, Vec<u8>)> = sqlx::query_as(
        "SELECT service_date, digest FROM schedule_publish_digests WHERE product = $1",
    )
    .bind(product)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|(_, digest)| digest.len() == DIGEST_LEN)
        .collect())
}

/// [`load_digests`] when `options` skip unchanged dates, otherwise an empty
/// map without touching the table.
pub async fn load_digests_if_enabled(
    pool: &PgPool,
    product: &str,
    options: PublishOptions,
) -> Result<HashMap<NaiveDate, Vec<u8>>> {
    if options.skip_unchanged_dates {
        load_digests(pool, product).await
    } else {
        Ok(HashMap::new())
    }
}

/// Records `digest` as the content last published for `(product, date)`.
/// Call it inside the transaction of the final chunk, after the
/// diff-delete: the `*_with_digests` part functions do.
pub async fn store_digest(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    product: &str,
    service_date: NaiveDate,
    digest: &DateDigest,
    publish_id: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO schedule_publish_digests (product, service_date, digest, publish_id) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (product, service_date) DO UPDATE SET \
            digest = EXCLUDED.digest, publish_id = EXCLUDED.publish_id, published_at = now()",
    )
    .bind(product)
    .bind(service_date)
    .bind(digest.as_bytes())
    .bind(publish_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Stores the digest of each date in `digests` that `covered_dates` (the
/// dates the publish completely covered, see `FinishedPart`) contains, and
/// returns those dates. A digest for any other date is ignored.
pub(crate) async fn store_covered_digests(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    product: &str,
    publish_id: &str,
    covered_dates: &[NaiveDate],
    digests: &[(NaiveDate, DateDigest)],
) -> Result<Vec<NaiveDate>> {
    let mut stored = Vec::new();
    for (date, digest) in digests {
        if covered_dates.contains(date) {
            store_digest(tx, product, *date, digest, publish_id).await?;
            stored.push(*date);
        }
    }
    Ok(stored)
}

/// Forgets the digest of one date, so the next publish runs it through the
/// diff path. Call it from any writer other than the publisher that changes
/// the rows of a published date (pass `&mut *tx` inside its transaction, or
/// a pool). Returns whether a digest was removed.
pub async fn clear_digest<'e, E>(
    executor: E,
    product: &str,
    service_date: NaiveDate,
) -> Result<bool>
where
    E: sqlx::PgExecutor<'e>,
{
    let result = sqlx::query(
        "DELETE FROM schedule_publish_digests WHERE product = $1 AND service_date = $2",
    )
    .bind(product)
    .bind(service_date)
    .execute(executor)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// [`clear_digest`] for several dates. Returns how many were removed.
pub async fn clear_digests<'e, E>(
    executor: E,
    product: &str,
    service_dates: &[NaiveDate],
) -> Result<u64>
where
    E: sqlx::PgExecutor<'e>,
{
    let result = sqlx::query(
        "DELETE FROM schedule_publish_digests \
         WHERE product = $1 AND service_date = ANY($2::date[])",
    )
    .bind(product)
    .bind(service_dates)
    .execute(executor)
    .await?;
    Ok(result.rows_affected())
}

/// Forgets every digest of `product`.
pub async fn clear_all_digests<'e, E>(executor: E, product: &str) -> Result<u64>
where
    E: sqlx::PgExecutor<'e>,
{
    let result = sqlx::query("DELETE FROM schedule_publish_digests WHERE product = $1")
        .bind(product)
        .execute(executor)
        .await?;
    Ok(result.rows_affected())
}

/// Drops the digests of every date before `date` (dates the publish window
/// has left behind). Returns how many were removed.
pub async fn prune_digests_before<'e, E>(executor: E, product: &str, date: NaiveDate) -> Result<u64>
where
    E: sqlx::PgExecutor<'e>,
{
    let result = sqlx::query(
        "DELETE FROM schedule_publish_digests WHERE product = $1 AND service_date < $2",
    )
    .bind(product)
    .bind(date)
    .execute(executor)
    .await?;
    Ok(result.rows_affected())
}

// ---------------------------------------------------------------------
// Options, outcome and the per-date driver
// ---------------------------------------------------------------------

/// How a date publish treats digests. `Default` is today's behaviour: the
/// table is never read or written. Built with the `with_*` methods, so
/// adding an option later is not a breaking change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PublishOptions {
    /// Skip a date whose digest equals the stored one, and store a digest
    /// after every date that is published. Off by default.
    pub skip_unchanged_dates: bool,
    /// With `skip_unchanged_dates`: ignore the stored digests, publish every
    /// date through the diff path and store the new digests (the weekly
    /// repair). No effect while `skip_unchanged_dates` is off.
    pub force_full: bool,
}

impl PublishOptions {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_skip_unchanged_dates(mut self, on: bool) -> Self {
        self.skip_unchanged_dates = on;
        self
    }

    #[must_use]
    pub fn with_force_full(mut self, on: bool) -> Self {
        self.force_full = on;
        self
    }
}

/// What publishing one date did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatePublishOutcome {
    pub product: &'static str,
    pub service_date: NaiveDate,
    /// The stored digest matched: no keys staged, no probes, no deletes.
    pub skipped: bool,
    /// Rows the publisher offered for the date.
    pub rows_incoming: u64,
    /// Keys staged (0 when skipped).
    pub keys_staged: u64,
    /// Rows inserted or changed.
    pub rows_written: u64,
    /// Rows deleted by the final chunk.
    pub rows_deleted: u64,
    /// This publish stored the date's digest.
    pub digest_stored: bool,
}

impl DatePublishOutcome {
    /// The diff path ran and wrote or deleted at least one row.
    pub fn changed(&self) -> bool {
        !self.skipped && (self.rows_written > 0 || self.rows_deleted > 0)
    }
}

/// The outcome of a whole publish: its dates and their totals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishOutcome {
    pub dates_skipped: u64,
    /// Dates the diff path ran on and wrote or deleted at least one row.
    pub dates_changed: u64,
    /// Dates the diff path ran on and found nothing to write or delete (a
    /// missing, stale or forced digest, but the table already matched).
    pub dates_unchanged: u64,
    pub keys_staged: u64,
    pub rows_written: u64,
    pub rows_deleted: u64,
    /// Every date, in publish order.
    pub dates: Vec<DatePublishOutcome>,
}

impl PublishOutcome {
    pub fn record(&mut self, date: DatePublishOutcome) {
        if date.skipped {
            self.dates_skipped += 1;
        } else if date.changed() {
            self.dates_changed += 1;
        } else {
            self.dates_unchanged += 1;
        }
        self.keys_staged += date.keys_staged;
        self.rows_written += date.rows_written;
        self.rows_deleted += date.rows_deleted;
        self.dates.push(date);
    }
}

/// Registers every [`SCHEDULE_PUBLISH_DATES_METRIC`] series at 0.
pub(crate) fn register_digest_metrics() {
    for product in [
        ScheduleDestinationDeparturesRow::PRODUCT,
        ScheduleCallingPointsFullRow::PRODUCT,
    ] {
        for outcome in DATE_OUTCOMES {
            count_date(product, outcome, 0);
        }
    }
}

fn count_date(product: &'static str, outcome: &'static str, n: u64) {
    metrics::counter!(
        ds_runtime::metrics::metric_name(SCHEDULE_PUBLISH_DATES_METRIC),
        "product" => product,
        "outcome" => outcome
    )
    .increment(n);
}

/// A row type [`publish_date`] can publish: its digest encoding plus the
/// part functions of its product.
pub trait PublishRow: DigestRow + Sync + Sized {
    /// One chunk of the product's diff publish, with `digests` stored by the
    /// final chunk.
    fn publish_part<'a>(
        pool: &'a PgPool,
        rows: &'a [Self],
        part: SchedulePublishPart<'a>,
        digests: &'a [(NaiveDate, DateDigest)],
    ) -> impl Future<Output = Result<PublishPartResult>> + Send + 'a;

    /// The empty final chunk of a date with no rows (PL-14).
    fn publish_empty_final<'a>(
        pool: &'a PgPool,
        part: SchedulePublishPart<'a>,
        service_date: NaiveDate,
        digests: &'a [(NaiveDate, DateDigest)],
    ) -> impl Future<Output = Result<PublishPartResult>> + Send + 'a;
}

impl PublishRow for ScheduleDestinationDeparturesRow {
    fn publish_part<'a>(
        pool: &'a PgPool,
        rows: &'a [Self],
        part: SchedulePublishPart<'a>,
        digests: &'a [(NaiveDate, DateDigest)],
    ) -> impl Future<Output = Result<PublishPartResult>> + Send + 'a {
        upsert_schedule_destination_departures_publish_part_with_digests(pool, rows, part, digests)
    }

    fn publish_empty_final<'a>(
        pool: &'a PgPool,
        part: SchedulePublishPart<'a>,
        service_date: NaiveDate,
        digests: &'a [(NaiveDate, DateDigest)],
    ) -> impl Future<Output = Result<PublishPartResult>> + Send + 'a {
        finish_schedule_destination_departures_publish_without_rows_with_digests(
            pool,
            part,
            Some(service_date),
            digests,
        )
    }
}

impl PublishRow for ScheduleCallingPointsFullRow {
    fn publish_part<'a>(
        pool: &'a PgPool,
        rows: &'a [Self],
        part: SchedulePublishPart<'a>,
        digests: &'a [(NaiveDate, DateDigest)],
    ) -> impl Future<Output = Result<PublishPartResult>> + Send + 'a {
        upsert_schedule_calling_points_full_publish_part_with_digests(pool, rows, part, digests)
    }

    fn publish_empty_final<'a>(
        pool: &'a PgPool,
        part: SchedulePublishPart<'a>,
        service_date: NaiveDate,
        digests: &'a [(NaiveDate, DateDigest)],
    ) -> impl Future<Output = Result<PublishPartResult>> + Send + 'a {
        finish_schedule_calling_points_full_publish_without_rows_with_digests(
            pool,
            part,
            Some(service_date),
            digests,
        )
    }
}

/// Publishes one service date's COMPLETE row set as one publish
/// (`publish_id`, unique to it), in chunks of at most `chunk_rows` rows
/// through the diff protocol -- or skips it.
///
/// `stored` is [`load_digests_if_enabled`]'s map, read once before the
/// first date. With `options.skip_unchanged_dates` on and not `force_full`,
/// a date whose digest equals its stored one is skipped entirely and the
/// database is not touched; otherwise the diff path runs and, with
/// `skip_unchanged_dates` on, the final chunk stores the digest. With the
/// option off this is exactly the plain chunked publish and the digest table
/// is not touched. `rows` must all be of `service_date`, in the publisher's
/// emission order (the digest is order-sensitive); an empty `rows` clears
/// the date, as an empty final publish does.
pub async fn publish_date<R: PublishRow, S: std::hash::BuildHasher>(
    pool: &PgPool,
    service_date: NaiveDate,
    rows: &[R],
    publish_id: &str,
    chunk_rows: usize,
    options: PublishOptions,
    stored: &HashMap<NaiveDate, Vec<u8>, S>,
) -> Result<DatePublishOutcome> {
    if let Some(stray) = rows.iter().find(|r| r.service_date() != service_date) {
        bail!(
            "publish_date({service_date}) was given a row of {}",
            stray.service_date()
        );
    }
    let mut outcome = DatePublishOutcome {
        product: R::PRODUCT,
        service_date,
        skipped: false,
        rows_incoming: rows.len() as u64,
        keys_staged: 0,
        rows_written: 0,
        rows_deleted: 0,
        digest_stored: false,
    };

    let digest = options
        .skip_unchanged_dates
        .then(|| digest_rows(service_date, rows));
    if let Some(digest) = &digest
        && !options.force_full
        && stored.get(&service_date).map(Vec::as_slice) == Some(digest.as_bytes())
    {
        outcome.skipped = true;
        count_date(R::PRODUCT, "skipped", 1);
        return Ok(outcome);
    }
    let digests: Vec<(NaiveDate, DateDigest)> =
        digest.into_iter().map(|d| (service_date, d)).collect();

    if rows.is_empty() {
        let part = SchedulePublishPart {
            publish_id,
            first_chunk: true,
            final_total_rows: Some(0),
        };
        let result = R::publish_empty_final(pool, part, service_date, &digests).await?;
        add_part(&mut outcome, &result);
    } else {
        let total = rows.len() as u64;
        let chunks: Vec<&[R]> = rows.chunks(chunk_rows.max(1)).collect();
        let last = chunks.len() - 1;
        for (i, chunk) in chunks.into_iter().enumerate() {
            let part = SchedulePublishPart {
                publish_id,
                first_chunk: i == 0,
                final_total_rows: (i == last).then_some(total),
            };
            // Only the final chunk stores digests; earlier ones ignore them.
            let result = R::publish_part(pool, chunk, part, &digests).await?;
            add_part(&mut outcome, &result);
        }
    }
    count_date(
        R::PRODUCT,
        if outcome.changed() {
            "changed"
        } else {
            "unchanged"
        },
        1,
    );
    Ok(outcome)
}

fn add_part(outcome: &mut DatePublishOutcome, part: &PublishPartResult) {
    outcome.keys_staged += part.keys_staged;
    outcome.rows_written += part.written;
    outcome.rows_deleted += part.deleted;
    outcome.digest_stored |= !part.digests_stored.is_empty();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2099, 8, day).expect("valid fixture date")
    }

    fn time(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).expect("valid fixture time")
    }

    fn departure(day: u32, uid: &str, at: NaiveTime) -> ScheduleDestinationDeparturesRow {
        ScheduleDestinationDeparturesRow {
            service_date: date(day),
            destination_crs: "ZRD".to_string(),
            scheduled: at,
            train_uid: uid.to_string(),
            origin_crs: "EUS".to_string(),
            ..Default::default()
        }
    }

    fn rows() -> Vec<ScheduleDestinationDeparturesRow> {
        vec![
            departure(1, "A", time(8, 0)),
            departure(1, "B", time(9, 0)),
            departure(1, "C", time(10, 0)),
        ]
    }

    #[test]
    fn a_digest_is_stable() {
        let first = digest_rows(date(1), &rows());
        assert_eq!(first, digest_rows(date(1), &rows()));
        assert_eq!(first.as_bytes().len(), DIGEST_LEN);
        assert_eq!(first.to_hex().len(), DIGEST_LEN * 2);
        assert_eq!(DateDigest::from_slice(first.as_bytes()), Some(first));
        assert_eq!(DateDigest::from_slice(&[0; 5]), None);
    }

    /// Pinned values, worked out from the encoding documented above by an
    /// unrelated implementation. The stored digests outlive a release: if
    /// one of these changes, every date is republished once, so a change
    /// must be meant and must bump [`PUBLISHER_VERSION`]. A new date or time
    /// type must hash the same bytes.
    #[test]
    fn digests_match_the_pinned_values() {
        let time_s = |h, m, s| NaiveTime::from_hms_opt(h, m, s).expect("valid fixture time");
        let full = ScheduleDestinationDeparturesRow {
            true_origin_crs: Some("WFJ".to_string()),
            calling_point_arrival: Some(time_s(0, 5, 30)),
            destination_arrival: Some(time(0, 10)),
            destination_arrival_day_offset: 1,
            operator_atoc: Some("LM".to_string()),
            headcode: Some("1A23".to_string()),
            rsid: Some("LM123400".to_string()),
            public_departure: Some(time(23, 51)),
            public_calling_point_arrival: Some(time(0, 6)),
            public_destination_arrival: Some(time(0, 11)),
            can_board: Some(true),
            can_alight: Some(false),
            ..departure(1, "A", time(23, 50))
        };
        assert_eq!(
            digest_rows(date(1), &[full, departure(1, "B", time(8, 0))]).to_hex(),
            "95aa80c59f592d9fdb2e9182915cdd0a3d50339df5ba159186e3564b32823f96"
        );

        let call = ScheduleCallingPointsFullRow {
            service_date: date(1),
            uid: "U".to_string(),
            seq: 3,
            tiploc: "EUSTON".to_string(),
            kind: "intermediate".to_string(),
            booked_arrival: Some(time(23, 58)),
            booked_departure: Some(time(0, 1)),
            day_offset: 1,
            platform: Some("3".to_string()),
            public_arrival: Some(time(23, 59)),
            public_departure: Some(time(0, 2)),
            working_arrival: Some(time_s(23, 58, 30)),
            working_departure: Some(time_s(0, 1, 30)),
            working_pass: None,
            can_board: Some(true),
            can_alight: Some(false),
            request_stop: Some(true),
        };
        let pass = ScheduleCallingPointsFullRow {
            service_date: date(1),
            uid: "U".to_string(),
            seq: 4,
            tiploc: "CAMDENJ".to_string(),
            kind: "intermediate".to_string(),
            working_pass: Some(time_s(0, 4, 30)),
            ..Default::default()
        };
        assert_eq!(
            digest_rows(date(1), &[call, pass]).to_hex(),
            "7ba378182d69b2358af16d028c5fbd4622f77e367c6e7525e54763890efa7a0b"
        );
    }

    #[test]
    fn streaming_equals_hashing_the_slice() {
        let mut digester = DateDigester::new(ScheduleDestinationDeparturesRow::PRODUCT, date(1));
        for row in rows() {
            digester.push(&row);
        }
        assert_eq!(digester.finish(), digest_rows(date(1), &rows()));
    }

    #[test]
    fn a_digest_is_order_sensitive() {
        let mut swapped = rows();
        swapped.swap(0, 2);
        assert_ne!(
            digest_rows(date(1), &rows()),
            digest_rows(date(1), &swapped)
        );
    }

    #[test]
    fn any_changed_row_changes_the_digest() {
        let base = digest_rows(date(1), &rows());
        let mut changed = rows();
        changed[1].headcode = Some("1A23".to_string());
        assert_ne!(base, digest_rows(date(1), &changed));
        let mut dropped = rows();
        dropped.pop();
        assert_ne!(base, digest_rows(date(1), &dropped));
        let mut extra = rows();
        extra.push(departure(1, "D", time(11, 0)));
        assert_ne!(base, digest_rows(date(1), &extra));
    }

    #[test]
    fn null_differs_from_every_value_and_fields_do_not_run_together() {
        let mut none = departure(1, "A", time(8, 0));
        let mut empty = none.clone();
        none.headcode = None;
        empty.headcode = Some(String::new());
        assert_ne!(
            digest_rows(date(1), &[none]),
            digest_rows(date(1), &[empty])
        );

        // "AB" + "C" against "A" + "BC" across two adjacent text fields.
        let mut left = departure(1, "AB", time(8, 0));
        left.origin_crs = "C".to_string();
        let mut right = departure(1, "A", time(8, 0));
        right.origin_crs = "BC".to_string();
        assert_ne!(
            digest_rows(date(1), &[left]),
            digest_rows(date(1), &[right])
        );
    }

    #[test]
    fn a_digest_depends_on_the_date_the_product_and_an_empty_stream() {
        assert_ne!(digest_rows(date(1), &rows()), digest_rows(date(2), &rows()));
        let none: Vec<ScheduleDestinationDeparturesRow> = Vec::new();
        let no_cp: Vec<ScheduleCallingPointsFullRow> = Vec::new();
        assert_ne!(digest_rows(date(1), &none), digest_rows(date(2), &none));
        assert_ne!(
            digest_rows(date(1), &none).as_bytes(),
            digest_rows(date(1), &no_cp).as_bytes(),
            "the product name is part of the digest"
        );
    }

    #[test]
    fn a_digest_depends_on_the_publisher_version() {
        // The same bytes as `DateDigester` hashes, under the next version.
        let mut digester = DateDigester::new(ScheduleDestinationDeparturesRow::PRODUCT, date(1));
        for row in rows() {
            digester.push(&row);
        }
        let current = digester.finish();

        let mut hasher = Sha256::new();
        hasher.update(DOMAIN_TAG);
        hasher.update((PUBLISHER_VERSION + 1).to_be_bytes());
        let mut header = RowEncoder::default();
        header.str(ScheduleDestinationDeparturesRow::PRODUCT);
        header.date(date(1));
        hasher.update(&header.buf);
        let mut enc = RowEncoder::default();
        for row in rows() {
            enc.buf.clear();
            row.encode(&mut enc);
            hasher.update(u32::try_from(enc.buf.len()).expect("small").to_be_bytes());
            hasher.update(&enc.buf);
        }
        hasher.update(3u64.to_be_bytes());
        let bumped = DateDigest(hasher.finalize().into());

        assert_ne!(
            current, bumped,
            "bumping PUBLISHER_VERSION must invalidate every stored digest"
        );
    }

    #[test]
    fn calling_point_rows_are_hashed_in_full() {
        let base = ScheduleCallingPointsFullRow {
            service_date: date(1),
            uid: "U".to_string(),
            tiploc: "EUSTON".to_string(),
            kind: "origin".to_string(),
            ..Default::default()
        };
        let mut moved = base.clone();
        moved.platform = Some("3".to_string());
        let mut requests = base.clone();
        requests.request_stop = Some(true);
        let d = |r: &ScheduleCallingPointsFullRow| digest_rows(date(1), std::slice::from_ref(r));
        assert_ne!(d(&base), d(&moved));
        assert_ne!(d(&base), d(&requests));
        assert_ne!(d(&moved), d(&requests));
    }

    #[test]
    fn options_default_to_off_and_build_additively() {
        let off = PublishOptions::default();
        assert!(!off.skip_unchanged_dates && !off.force_full);
        let on = PublishOptions::new()
            .with_skip_unchanged_dates(true)
            .with_force_full(true);
        assert!(on.skip_unchanged_dates && on.force_full);
    }

    #[test]
    fn the_outcome_counts_each_date_once() {
        let date_outcome = |skipped, written, deleted| DatePublishOutcome {
            product: "p",
            service_date: date(1),
            skipped,
            rows_incoming: 10,
            keys_staged: if skipped { 0 } else { 10 },
            rows_written: written,
            rows_deleted: deleted,
            digest_stored: !skipped,
        };
        let mut outcome = PublishOutcome::default();
        outcome.record(date_outcome(true, 0, 0));
        outcome.record(date_outcome(false, 2, 0));
        outcome.record(date_outcome(false, 0, 1));
        outcome.record(date_outcome(false, 0, 0));
        assert_eq!(outcome.dates_skipped, 1);
        assert_eq!(outcome.dates_changed, 2);
        assert_eq!(outcome.dates_unchanged, 1);
        assert_eq!(outcome.keys_staged, 30);
        assert_eq!((outcome.rows_written, outcome.rows_deleted), (2, 1));
        assert_eq!(outcome.dates.len(), 4);
    }
}

/// DB tests: `DATABASE_URL=... cargo test -p ds-store schedule_digest_db --
/// --ignored --test-threads=1`. Fixture dates are August 2099, used by no
/// other test module.
#[cfg(test)]
mod schedule_digest_db_tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;

    const DD: &str = ScheduleDestinationDeparturesRow::PRODUCT;
    const CP: &str = ScheduleCallingPointsFullRow::PRODUCT;

    async fn test_pool() -> PgPool {
        let database_url =
            std::env::var("DATABASE_URL").expect("DATABASE_URL must be set to run this test");
        PgPoolOptions::new()
            .connect(&database_url)
            .await
            .expect("connect to postgres")
    }

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2099, 8, day).expect("valid fixture date")
    }

    fn time(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).expect("valid fixture time")
    }

    fn departure(
        day: u32,
        uid: &str,
        at: NaiveTime,
        operator: Option<&str>,
    ) -> ScheduleDestinationDeparturesRow {
        ScheduleDestinationDeparturesRow {
            service_date: date(day),
            destination_crs: "ZRD".to_string(),
            scheduled: at,
            train_uid: uid.to_string(),
            origin_crs: "EUS".to_string(),
            operator_atoc: operator.map(str::to_string),
            ..Default::default()
        }
    }

    fn calling_point(day: u32, uid: &str, seq: i16) -> ScheduleCallingPointsFullRow {
        ScheduleCallingPointsFullRow {
            service_date: date(day),
            uid: uid.to_string(),
            seq,
            tiploc: "EUSTON".to_string(),
            kind: "intermediate".to_string(),
            ..Default::default()
        }
    }

    async fn clear(pool: &PgPool, days: &[u32]) {
        let dates: Vec<NaiveDate> = days.iter().map(|d| date(*d)).collect();
        for table in [
            "schedule_destination_departures",
            "schedule_calling_points_full",
            "schedule_destination_departures_publish_keys",
            "schedule_calling_points_full_publish_keys",
            "schedule_publish_digests",
        ] {
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE service_date = ANY($1::date[])"
            ))
            .bind(&dates)
            .execute(pool)
            .await
            .expect("cleanup fixture rows");
        }
    }

    /// A stored departure without its date, so two dates can be compared.
    type Stored = (String, NaiveTime, Option<String>);

    async fn stored(pool: &PgPool, day: u32) -> Vec<Stored> {
        sqlx::query_as(
            "SELECT train_uid, scheduled, operator_atoc FROM schedule_destination_departures \
             WHERE service_date = $1 ORDER BY train_uid, scheduled",
        )
        .bind(date(day))
        .fetch_all(pool)
        .await
        .expect("read back departures")
    }

    async fn xmins(pool: &PgPool, day: u32) -> Vec<(String, String, String)> {
        sqlx::query_as(
            "SELECT train_uid, xmin::text, ctid::text FROM schedule_destination_departures \
             WHERE service_date = $1 ORDER BY train_uid",
        )
        .bind(date(day))
        .fetch_all(pool)
        .await
        .expect("read back tuples")
    }

    async fn staged_keys(pool: &PgPool, table: &str, day: u32) -> i64 {
        sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM {table} WHERE service_date = $1"
        ))
        .bind(date(day))
        .fetch_one(pool)
        .await
        .expect("count staged keys")
    }

    async fn stored_digest(pool: &PgPool, product: &str, day: u32) -> Option<Vec<u8>> {
        load_digests(pool, product)
            .await
            .expect("load digests")
            .remove(&date(day))
    }

    const ON: PublishOptions = PublishOptions {
        skip_unchanged_dates: true,
        force_full: false,
    };

    async fn publish(
        pool: &PgPool,
        day: u32,
        rows: &[ScheduleDestinationDeparturesRow],
        id: &str,
        options: PublishOptions,
    ) -> DatePublishOutcome {
        let digests = load_digests_if_enabled(pool, DD, options)
            .await
            .expect("load digests");
        publish_date(pool, date(day), rows, id, 2, options, &digests)
            .await
            .expect("publish the date")
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                schedule_digest_db -- --ignored --test-threads=1`"]
    async fn an_unchanged_date_is_skipped_without_staging_or_writing() {
        let pool = test_pool().await;
        clear(&pool, &[1]).await;
        let rows = vec![
            departure(1, "SK-A", time(8, 0), Some("VT")),
            departure(1, "SK-B", time(9, 0), None),
            departure(1, "SK-C", time(10, 0), Some("LM")),
        ];

        let first = publish(&pool, 1, &rows, "skip-1", ON).await;
        assert!(!first.skipped);
        assert_eq!(first.rows_written, 3);
        assert_eq!(first.keys_staged, 3);
        assert!(first.digest_stored, "the final chunk stores the digest");
        assert_eq!(stored(&pool, 1).await.len(), 3);
        assert!(stored_digest(&pool, DD, 1).await.is_some());
        let before = xmins(&pool, 1).await;

        // A skipped date stages nothing and writes no tuple.
        let again = publish(&pool, 1, &rows, "skip-2", ON).await;
        assert!(again.skipped);
        assert_eq!(
            (again.keys_staged, again.rows_written, again.rows_deleted),
            (0, 0, 0)
        );
        assert_eq!(
            staged_keys(&pool, "schedule_destination_departures_publish_keys", 1).await,
            0
        );
        assert_eq!(xmins(&pool, 1).await, before, "no tuple was written");

        let mut outcome = PublishOutcome::default();
        outcome.record(first);
        outcome.record(again);
        assert_eq!((outcome.dates_skipped, outcome.dates_changed), (1, 1));

        clear(&pool, &[1]).await;
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                schedule_digest_db -- --ignored --test-threads=1`"]
    async fn a_changed_date_converges_to_what_a_full_pass_writes() {
        let pool = test_pool().await;
        clear(&pool, &[2, 3]).await;

        // Successive publishes of date 2 with skipping on, and of date 3
        // with it off (today's behaviour): they must end up identical after
        // every step, whether a step changes a value, drops a row, adds one,
        // reorders, republishes unchanged, or empties the date.
        let steps: Vec<Vec<(&str, u32, Option<&str>)>> = vec![
            vec![("CV-A", 8, Some("VT")), ("CV-B", 9, None)],
            vec![("CV-A", 8, Some("VT")), ("CV-B", 9, None)],
            vec![("CV-A", 8, Some("LM")), ("CV-B", 9, None)],
            vec![("CV-A", 8, Some("LM"))],
            vec![
                ("CV-A", 8, Some("LM")),
                ("CV-C", 7, Some("XC")),
                ("CV-D", 6, None),
            ],
            vec![
                ("CV-D", 6, None),
                ("CV-C", 7, Some("XC")),
                ("CV-A", 8, Some("LM")),
            ],
            vec![],
            vec![("CV-A", 8, Some("LM"))],
        ];
        for (i, step) in steps.iter().enumerate() {
            let build = |day: u32| -> Vec<ScheduleDestinationDeparturesRow> {
                step.iter()
                    .map(|(uid, hour, op)| departure(day, uid, time(*hour, 0), *op))
                    .collect()
            };
            let skip_run = publish(&pool, 2, &build(2), &format!("conv-a-{i}"), ON).await;
            let full_run = publish(
                &pool,
                3,
                &build(3),
                &format!("conv-b-{i}"),
                PublishOptions::default(),
            )
            .await;
            assert!(!full_run.skipped, "skipping is off by default");
            assert_eq!(
                stored(&pool, 2).await,
                stored(&pool, 3).await,
                "step {i}: skipping left different content from a full pass"
            );
            assert_eq!(stored(&pool, 2).await.len(), step.len(), "step {i}");
            if i == 1 {
                assert!(skip_run.skipped, "step 1 republishes step 0 unchanged");
            }
        }
        // With skipping off the digest table is never written for date 3.
        assert!(stored_digest(&pool, DD, 3).await.is_none());

        clear(&pool, &[2, 3]).await;
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                schedule_digest_db -- --ignored --test-threads=1`"]
    async fn clear_digest_forces_a_rewrite_and_force_full_ignores_the_digest() {
        let pool = test_pool().await;
        clear(&pool, &[4]).await;
        let rows = vec![
            departure(4, "CL-A", time(8, 0), Some("VT")),
            departure(4, "CL-B", time(9, 0), Some("LM")),
        ];
        publish(&pool, 4, &rows, "clear-1", ON).await;

        // An out-of-band writer changes a row and, being well behaved,
        // clears the date's digest: the next publish repairs the row.
        sqlx::query(
            "UPDATE schedule_destination_departures SET operator_atoc = 'ZZ' \
             WHERE service_date = $1 AND train_uid = 'CL-A'",
        )
        .bind(date(4))
        .execute(&pool)
        .await
        .expect("out-of-band write");
        assert!(
            clear_digest(&pool, DD, date(4)).await.expect("clear"),
            "a digest was removed"
        );
        assert!(
            !clear_digest(&pool, DD, date(4)).await.expect("clear again"),
            "clearing again removes nothing"
        );
        let repaired = publish(&pool, 4, &rows, "clear-2", ON).await;
        assert!(!repaired.skipped);
        assert_eq!(
            repaired.rows_written, 1,
            "only the damaged row is rewritten"
        );
        assert_eq!(stored(&pool, 4).await[0].2.as_deref(), Some("VT"));

        // A writer that forgot to clear: the digest still matches, the date
        // is skipped (the documented hazard), and the forced pass repairs it.
        sqlx::query(
            "UPDATE schedule_destination_departures SET operator_atoc = 'ZZ' \
             WHERE service_date = $1 AND train_uid = 'CL-A'",
        )
        .bind(date(4))
        .execute(&pool)
        .await
        .expect("out-of-band write");
        assert!(publish(&pool, 4, &rows, "clear-3", ON).await.skipped);
        assert_eq!(stored(&pool, 4).await[0].2.as_deref(), Some("ZZ"));
        let forced = publish(
            &pool,
            4,
            &rows,
            "clear-4",
            PublishOptions::new()
                .with_skip_unchanged_dates(true)
                .with_force_full(true),
        )
        .await;
        assert!(!forced.skipped);
        assert_eq!(forced.rows_written, 1);
        assert!(forced.digest_stored, "a forced pass re-records the digest");
        assert_eq!(stored(&pool, 4).await[0].2.as_deref(), Some("VT"));

        // clear_digests / clear_all_digests / prune_digests_before.
        let mut tx = pool.begin().await.expect("begin");
        assert_eq!(
            clear_digests(&mut *tx, DD, &[date(4), date(5)])
                .await
                .expect("clear many"),
            1
        );
        tx.rollback().await.expect("rollback");
        assert_eq!(
            prune_digests_before(&pool, DD, date(5))
                .await
                .expect("prune"),
            1
        );
        assert!(stored_digest(&pool, DD, 4).await.is_none());

        clear(&pool, &[4]).await;
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                schedule_digest_db -- --ignored --test-threads=1`"]
    async fn skip_off_never_touches_the_digest_table() {
        let pool = test_pool().await;
        clear(&pool, &[6]).await;
        let rows = vec![departure(6, "OFF-A", time(8, 0), None)];
        // A planted digest equal to the content's must be ignored when off.
        let planted = digest_rows(date(6), &rows);
        let mut tx = pool.begin().await.expect("begin");
        store_digest(&mut tx, DD, date(6), &planted, "planted")
            .await
            .expect("plant");
        tx.commit().await.expect("commit");

        let off = publish(&pool, 6, &rows, "off-1", PublishOptions::default()).await;
        assert!(!off.skipped);
        assert_eq!(off.rows_written, 1);
        assert!(!off.digest_stored);
        let row: (Vec<u8>, String) = sqlx::query_as(
            "SELECT digest, publish_id FROM schedule_publish_digests \
             WHERE product = $1 AND service_date = $2",
        )
        .bind(DD)
        .bind(date(6))
        .fetch_one(&pool)
        .await
        .expect("planted row");
        assert_eq!(row.1, "planted", "the row was left as it was");

        clear(&pool, &[6]).await;
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                schedule_digest_db -- --ignored --test-threads=1`"]
    async fn a_mismatched_final_chunk_stores_no_digest() {
        let pool = test_pool().await;
        clear(&pool, &[7]).await;
        let rows = vec![
            departure(7, "MM-A", time(8, 0), None),
            departure(7, "MM-B", time(9, 0), None),
        ];
        let digests = vec![(date(7), digest_rows(date(7), &rows))];
        // The publisher claims 3 rows but sent 2: the delete is skipped and
        // so must the digest be.
        let result = upsert_schedule_destination_departures_publish_part_with_digests(
            &pool,
            &rows,
            SchedulePublishPart {
                publish_id: "mm-1",
                first_chunk: true,
                final_total_rows: Some(3),
            },
            &digests,
        )
        .await
        .expect("publish part");
        assert_eq!(result.written, 2);
        assert_eq!(result.digests_stored, Vec::<NaiveDate>::new());
        assert!(stored_digest(&pool, DD, 7).await.is_none());

        // A complete publish stores it; a digest for a date the publish did
        // not cover is ignored.
        let other = (date(8), digest_rows(date(8), &rows));
        let result = upsert_schedule_destination_departures_publish_part_with_digests(
            &pool,
            &rows,
            SchedulePublishPart {
                publish_id: "mm-2",
                first_chunk: true,
                final_total_rows: Some(2),
            },
            &[digests[0], other],
        )
        .await
        .expect("publish part");
        assert_eq!(result.digests_stored, vec![date(7)]);
        assert!(stored_digest(&pool, DD, 7).await.is_some());
        assert!(stored_digest(&pool, DD, 8).await.is_none());

        clear(&pool, &[7, 8]).await;
    }

    #[tokio::test]
    #[ignore = "requires a live database; run with `DATABASE_URL=... cargo test -p ds-store \
                schedule_digest_db -- --ignored --test-threads=1`"]
    async fn calling_points_skip_and_an_empty_date_clears_and_records() {
        let pool = test_pool().await;
        clear(&pool, &[9]).await;
        let rows = vec![
            calling_point(9, "CPS-A", 0),
            calling_point(9, "CPS-A", 1),
            calling_point(9, "CPS-B", 0),
        ];
        let run = |rows: Vec<ScheduleCallingPointsFullRow>, id: &'static str| {
            let pool = pool.clone();
            async move {
                let digests = load_digests(&pool, CP).await.expect("load");
                publish_date(&pool, date(9), &rows, id, 2, ON, &digests)
                    .await
                    .expect("publish")
            }
        };

        let first = run(rows.clone(), "cps-1").await;
        assert_eq!(
            (first.skipped, first.rows_written, first.keys_staged),
            (false, 3, 3)
        );
        assert!(first.digest_stored);
        let second = run(rows.clone(), "cps-2").await;
        assert!(second.skipped);
        assert_eq!(second.keys_staged, 0);

        // The date empties (Christmas Day): rows are deleted, the empty
        // stream's digest is recorded, and republishing it skips.
        let emptied = run(Vec::new(), "cps-3").await;
        assert!(!emptied.skipped);
        assert_eq!(emptied.rows_deleted, 3);
        assert!(emptied.digest_stored);
        let remaining: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM schedule_calling_points_full WHERE service_date = $1",
        )
        .bind(date(9))
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(remaining, 0);
        assert!(run(Vec::new(), "cps-4").await.skipped);

        // A row of another date is refused before anything is written.
        let stray = vec![calling_point(10, "CPS-X", 0)];
        let digests = load_digests(&pool, CP).await.expect("load");
        assert!(
            publish_date(&pool, date(9), &stray, "cps-5", 2, ON, &digests)
                .await
                .is_err()
        );

        clear(&pool, &[9, 10]).await;
    }
}
