//! The Darwin-derived station sample: the same [`StationSample`] shape the
//! LDBWS board poller stores, built from `darwin_services` and
//! `darwin_calls`
//! (distant-signal's
//! docs/superpowers/specs/2026-12-04-darwin-sample-layer-design.md). Phase 1
//! is shadow only: the aggregator compares it with `station_samples` and
//! nothing user-visible reads it.
//!
//! What a row is, per station: a public departure that has not left, at one
//! of the station's TIPLOCs, in the newest schedule of the train's newest
//! RID, booked at most [`DarwinSampleOpts::window_minutes`] ahead and
//! [`DarwinSampleOpts::lookback_minutes`] ago, and not expected to have gone.
//! At most [`DarwinSampleOpts::rows`] rows, by booked time. The window is
//! measured between instants, so it holds across a clock change.
//!
//! - **Stations and CRS codes.** A sample station's TIPLOCs are its
//!   `tiploc_crs` ones, those of its `station_crs_groups` members (a public
//!   CRS only) and of its aliases, plus the Darwin-only TIPLOCs of
//!   [`DARWIN_TIPLOCS`]. Every CRS written is canonical
//!   ([`CrsCanon::canonical`]).
//! - **Places without a CRS** (coach, bus and ferry ends) take
//!   `tiploc_locations.ti_crs`, else `parent_crs`.
//! - **Cancellations.** A call is cancelled when it is, or when every later
//!   public call of the service is (Darwin often leaves the last call it
//!   still reaches uncancelled; ds-api's station board does the same).
//! - **"Delayed".** Darwin's `departure_delayed` wins over a forecast, as a
//!   board shows "Delayed": no delay minutes.
//! - **Destination.** Where the service is timetabled to end, also when it
//!   is cancelled short of it. LDBWS rows are taken to store the original
//!   destination; that is still to be confirmed on a captured row.
//! - **Suppressed locations** still give rows; they are listed in
//!   [`DarwinSamples::suppressed_rows`] so a comparison can count them.
//! - **Deactivated services** showing "Delayed" may be stale. They still
//!   give rows, listed in [`DarwinSamples::deactivated_delayed_rows`].
//! - **Platforms** hidden by `platsup`, `cisPlatsup` or a suppressed
//!   location are absent, as are a cancelled departure's.
//! - **Buses and ferries** (headcodes `0B00`, `0S00`) carry their
//!   [`ServiceMode`], so a consumer drops them like a board's bus rows.
//!
//! Reads `darwin_services`, `darwin_calls`, `tiploc_crs`,
//! `tiploc_locations`, `station_crs_groups` and `ingest_freshness`. The
//! board query needs `darwin_calls_tiploc_ssd_ptd`. Every cycle reads the
//! calls of every matching service afresh (no cache of patterns).

use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, Days, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use common::zone::LocalTime;
use common::{BoardCallingPoint, ServiceMode, StationDeparture, StationSample};
use sqlx::PgPool;

use crate::freshness::normalize_code;
use crate::station_groups::StationGroups;

/// Public CRS and the Darwin TIPLOC of calls the CIF timetable books at
/// another TIPLOC (the High Speed 1 stations; ds-api's
/// `station_tiploc_aliases`).
const DARWIN_TIPLOCS: &[(&str, &str)] =
    &[("EBD", "EBSFLTI"), ("SFA", "STFORDI"), ("STP", "STPANCI")];

/// CRS codes no board prints, and the station they are: not in
/// `station_crs_groups` or any line's `crs_aliases`.
const EXTRA_CRS_ALIASES: &[(&str, &str)] = &[("XGQ", "SGB"), ("ZBK", "BHO"), ("ZKB", "BKG")];

/// TIPLOCs whose board code is not the one their reference rows give.
/// Heathrow Terminal 3's coach stop has `parent_crs` HXX (a rail station of
/// its own), and boards call it HWE.
const TIPLOC_CRS_OVERRIDES: &[(&str, &str)] = &[("HTRBUS3", "HWE")];

/// The shape of the board built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DarwinSampleOpts {
    /// Rows kept per station (an LDBWS board asks for 10).
    pub rows: usize,
    /// How far ahead a booked departure may be.
    pub window_minutes: i64,
    /// How long ago a late departure may have been booked.
    pub lookback_minutes: i64,
}

impl Default for DarwinSampleOpts {
    fn default() -> Self {
        Self {
            rows: 10,
            window_minutes: 120,
            lookback_minutes: 180,
        }
    }
}

/// Which CRS codes are one station, as the one public code a board prints.
#[derive(Debug, Clone, Default)]
pub struct CrsCanon {
    aliases: HashMap<String, String>,
}

impl CrsCanon {
    /// From `station_crs_groups` and the line catalogue's `crs_aliases`
    /// (`alias -> station`). A group's member maps to its public CRS.
    pub fn new<I, A, B>(groups: &StationGroups, line_aliases: I) -> Self
    where
        I: IntoIterator<Item = (A, B)>,
        A: AsRef<str>,
        B: AsRef<str>,
    {
        let mut aliases: HashMap<String, String> = EXTRA_CRS_ALIASES
            .iter()
            .map(|(alias, station)| ((*alias).to_string(), (*station).to_string()))
            .collect();
        for (alias, station) in line_aliases {
            let (alias, station) = (
                normalize_code(alias.as_ref()),
                normalize_code(station.as_ref()),
            );
            if alias != station {
                aliases.insert(alias, station);
            }
        }
        // The groups win: they name each station's public code.
        for (member, public) in groups.members_and_groups() {
            if member == public {
                aliases.remove(member);
            } else {
                aliases.insert(member.to_string(), public.to_string());
            }
        }
        Self { aliases }
    }

    /// `crs`'s public code (trimmed, upper-cased): itself when it has no
    /// other.
    #[must_use]
    pub fn canonical(&self, crs: &str) -> String {
        let mut code = normalize_code(crs);
        // An alias of a member (two steps) at most; the bound stops a loop.
        for _ in 0..3 {
            match self.aliases.get(&code) {
                Some(next) => code.clone_from(next),
                None => break,
            }
        }
        code
    }

    /// Every code whose public code is `station`'s own, itself first.
    fn aliases_of<'a>(&'a self, station: &'a str) -> impl Iterator<Item = &'a str> {
        std::iter::once(station).chain(
            self.aliases
                .keys()
                .map(String::as_str)
                .filter(move |alias| self.canonical(alias) == station),
        )
    }
}

/// The static tables a sample is built from. Small; reload every few
/// minutes.
#[derive(Debug, Clone, Default)]
pub struct DarwinReference {
    /// TIPLOC -> CRS, not yet canonical.
    tiploc_crs: HashMap<String, String>,
    /// The `tiploc_crs` rows alone: a station's own TIPLOCs.
    station_tiplocs: HashMap<String, Vec<String>>,
    canon: CrsCanon,
}

impl DarwinReference {
    /// `tiploc_crs` rows, `(tiploc, ti_crs, parent_crs)` rows of
    /// `tiploc_locations`, and the canonical codes.
    pub fn new(
        tiploc_crs: impl IntoIterator<Item = (String, String)>,
        locations: impl IntoIterator<Item = (String, Option<String>, Option<String>)>,
        canon: CrsCanon,
    ) -> Self {
        let mut station_tiplocs: HashMap<String, Vec<String>> = HashMap::new();
        let mut map: HashMap<String, String> = HashMap::new();
        for (tiploc, crs) in tiploc_crs {
            let crs = normalize_code(&crs);
            station_tiplocs
                .entry(crs.clone())
                .or_default()
                .push(tiploc.clone());
            map.insert(tiploc, crs);
        }
        for (tiploc, ti_crs, parent_crs) in locations {
            let fallback = [ti_crs, parent_crs]
                .into_iter()
                .flatten()
                .map(|crs| normalize_code(&crs))
                .find(|crs| !crs.is_empty());
            if let Some(crs) = fallback {
                map.entry(tiploc).or_insert(crs);
            }
        }
        for (tiploc, crs) in TIPLOC_CRS_OVERRIDES {
            map.insert((*tiploc).to_string(), (*crs).to_string());
        }
        Self {
            tiploc_crs: map,
            station_tiplocs,
            canon,
        }
    }

    /// Read the tables. `line_aliases` are the catalogue's `crs_aliases`.
    pub async fn load<I, A, B>(pool: &PgPool, line_aliases: I) -> Result<Self>
    where
        I: IntoIterator<Item = (A, B)>,
        A: AsRef<str>,
        B: AsRef<str>,
    {
        let groups = StationGroups::load(pool).await?;
        let canon = CrsCanon::new(&groups, line_aliases);
        let tiploc_crs: Vec<(String, String)> =
            sqlx::query_as("SELECT tiploc, crs FROM tiploc_crs WHERE crs IS NOT NULL")
                .fetch_all(pool)
                .await?;
        let locations: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT tiploc, ti_crs, parent_crs FROM tiploc_locations \
             WHERE ti_crs IS NOT NULL OR parent_crs IS NOT NULL",
        )
        .fetch_all(pool)
        .await?;
        Ok(Self::new(tiploc_crs, locations, canon))
    }

    #[must_use]
    pub fn canon(&self) -> &CrsCanon {
        &self.canon
    }

    /// The public code of the place at `tiploc`, if it has one.
    #[must_use]
    pub fn crs_of(&self, tiploc: &str) -> Option<String> {
        self.tiploc_crs
            .get(tiploc)
            .map(|crs| self.canon.canonical(crs))
    }

    /// The TIPLOCs a board at `station` covers. A group's member CRS covers
    /// only itself and its aliases.
    #[must_use]
    pub fn tiplocs_of(&self, station: &str) -> BTreeSet<String> {
        let station = normalize_code(station);
        let mut codes: HashSet<&str> = self.canon.aliases_of(&station).collect();
        codes.insert(station.as_str());
        let mut tiplocs: BTreeSet<String> = codes
            .iter()
            .filter_map(|code| self.station_tiplocs.get(*code))
            .flatten()
            .cloned()
            .collect();
        tiplocs.extend(
            DARWIN_TIPLOCS
                .iter()
                .filter(|(crs, _)| *crs == station)
                .map(|(_, tiploc)| (*tiploc).to_string()),
        );
        tiplocs
    }
}

/// A `darwin_services` row, as the sample reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SampleService {
    pub rid: String,
    pub uid: String,
    pub ssd: NaiveDate,
    pub toc: Option<String>,
    pub train_id: Option<String>,
    pub rsid: Option<String>,
    pub message_ts: DateTime<Utc>,
    /// Darwin stopped tracking the service. A finished service can lack it
    /// ([`crate::darwin`], "An open service may have finished").
    pub deactivated: bool,
}

/// A `darwin_calls` row, as the sample reads it.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the table's own independent flags, as stored"
)]
pub struct SampleCall {
    pub rid: String,
    pub tiploc: String,
    pub wta: String,
    pub wtd: String,
    pub wtp: String,
    pub pta: Option<String>,
    pub ptd: Option<String>,
    pub is_cancelled: bool,
    pub arrival_et: Option<String>,
    pub arrival_at: Option<String>,
    pub departure_et: Option<String>,
    pub departure_at: Option<String>,
    pub departure_delayed: bool,
    pub platform: Option<String>,
    pub platform_suppressed: bool,
    pub platform_cis_suppressed: bool,
    pub is_suppressed: bool,
    pub schedule_ts: Option<DateTime<Utc>>,
    pub ts_ts: Option<DateTime<Utc>>,
}

/// What [`darwin_station_samples`] built.
#[derive(Debug, Clone, Default)]
pub struct DarwinSamples {
    /// Keyed by the requested station. Every station with a TIPLOC has an
    /// entry, with no departures when Darwin has none for it. Empty when the
    /// feed has never been applied.
    pub samples: HashMap<String, StationSample>,
    /// Requested stations with no TIPLOC, sorted.
    pub unmapped: Vec<String>,
    /// Kept rows whose destination has no CRS.
    pub unresolved_destinations: u64,
    /// Kept rows at a location suppressed from public display, as
    /// `(station, service_id)`.
    pub suppressed_rows: HashSet<(String, String)>,
    /// Kept "Delayed" rows of a deactivated service, as
    /// `(station, service_id)`.
    pub deactivated_delayed_rows: HashSet<(String, String)>,
}

/// The Darwin sample of each of `stations` as of `now`. Each sample's
/// `polled_at` is the feed's own freshness, so a consumer's stale gate drops
/// every station when the feed stalls.
pub async fn darwin_station_samples(
    pool: &PgPool,
    reference: &DarwinReference,
    stations: &[String],
    opts: &DarwinSampleOpts,
    now: DateTime<Utc>,
) -> Result<DarwinSamples> {
    let fetched_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT fetched_at FROM ingest_freshness WHERE source = $1")
            .bind(common::darwin::FRESHNESS_SOURCE)
            .fetch_optional(pool)
            .await?;
    let Some(fetched_at) = fetched_at else {
        return Ok(assemble(reference, stations, &[], &[], None, opts, now));
    };
    let tiplocs: Vec<String> = stations
        .iter()
        .flat_map(|station| reference.tiplocs_of(station))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let (dates, from, to): (Vec<NaiveDate>, Vec<String>, Vec<String>) =
        board_ranges(now, opts).into_iter().fold(
            (Vec::new(), Vec::new(), Vec::new()),
            |(mut dates, mut from, mut to), (date, lo, hi)| {
                dates.push(date);
                from.push(lo);
                to.push(hi);
                (dates, from, to)
            },
        );
    let rids: Vec<String> = sqlx::query_scalar(BOARD_RIDS_SQL)
        .bind(&tiplocs)
        .bind(&dates)
        .bind(&from)
        .bind(&to)
        .fetch_all(pool)
        .await?;
    let services: Vec<SampleService> = sqlx::query_as(SERVICES_SQL)
        .bind(&rids)
        .fetch_all(pool)
        .await?;
    let rids: Vec<&str> = services.iter().map(|s| s.rid.as_str()).collect();
    let calls: Vec<SampleCall> = sqlx::query_as(
        "SELECT rid, tiploc, wta, wtd, wtp, pta, ptd, is_cancelled, arrival_et, arrival_at, \
                departure_et, departure_at, departure_delayed, platform, platform_suppressed, \
                platform_cis_suppressed, is_suppressed, schedule_ts, ts_ts \
         FROM darwin_calls WHERE rid = ANY($1)",
    )
    .bind(&rids)
    .fetch_all(pool)
    .await?;
    Ok(assemble(
        reference,
        stations,
        &services,
        &calls,
        Some(fetched_at),
        opts,
        now,
    ))
}

/// The services with a public departure at one of the TIPLOCs (`$1`) not yet
/// left, in one of the `(service date, from, to)` ranges (`$2` to `$4`).
/// `darwin_calls_tiploc_ssd_ptd`.
const BOARD_RIDS_SQL: &str = "\
SELECT DISTINCT c.rid \
FROM UNNEST($2::date[], $3::text[], $4::text[]) AS k(ssd, lo, hi) \
CROSS JOIN UNNEST($1::text[]) AS t(tiploc) \
JOIN darwin_calls c ON c.tiploc = t.tiploc AND c.ssd = k.ssd AND c.ptd >= k.lo AND c.ptd <= k.hi \
WHERE c.ptd IS NOT NULL AND c.departure_at IS NULL";

/// The services of the trains behind the RIDs (`$1`): the newest heard of
/// per `(uid, ssd)`, which need not be one of those RIDs, when it carries
/// passengers. As `darwin::calls_for_trains` picks it.
const SERVICES_SQL: &str = "\
WITH k AS (SELECT DISTINCT uid, ssd FROM darwin_services WHERE rid = ANY($1)), \
s AS ( \
    SELECT DISTINCT ON (d.uid, d.ssd) d.rid, d.uid, d.ssd, d.toc, d.train_id, d.rsid, \
           d.is_passenger, d.message_ts, d.deactivated \
    FROM k JOIN darwin_services d ON d.uid = k.uid AND d.ssd = k.ssd \
    WHERE NOT d.is_deleted \
    ORDER BY d.uid, d.ssd, d.message_ts DESC, d.rid DESC \
) \
SELECT rid, uid, ssd, toc, train_id, rsid, message_ts, deactivated FROM s \
WHERE is_passenger IS NOT FALSE";

/// A service that started the day before is only looked for in a range that
/// begins before this: later, none is still running.
const PREVIOUS_DATE_UNTIL: &str = "12:00";

/// The London clock ranges of the board's window, split at midnight, each
/// for the services that started that day and, early in the day, the day
/// before (Darwin times carry no day). A superset: [`assemble`] places each
/// call exactly.
fn board_ranges(now: DateTime<Utc>, opts: &DarwinSampleOpts) -> Vec<(NaiveDate, String, String)> {
    let start = now - Duration::minutes(opts.lookback_minutes);
    let end = now + Duration::minutes(opts.window_minutes);
    // The clock repeats an hour in autumn: take the widest readings within an
    // hour of each end.
    let hour = Duration::hours(1);
    let from =
        common::zone::london_naive(start).min(common::zone::london_naive(start + hour) - hour);
    let to = common::zone::london_naive(end).max(common::zone::london_naive(end - hour) + hour);
    let mut out = Vec::new();
    let mut date = from.date();
    while date <= to.date() {
        let lo = if date == from.date() {
            from.format("%H:%M").to_string()
        } else {
            "00:00".to_string()
        };
        let hi = if date == to.date() {
            to.format("%H:%M").to_string()
        } else {
            "23:59".to_string()
        };
        out.push((date, lo.clone(), hi.clone()));
        if lo.as_str() < PREVIOUS_DATE_UNTIL
            && let Some(before) = date.checked_sub_days(Days::new(1))
        {
            out.push((before, lo, hi));
        }
        let Some(next) = date.succ_opt() else { break };
        date = next;
    }
    out
}

/// A Darwin time (`HH:MM` or `HH:MM:SS`) as seconds of the day.
fn second(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    let time = NaiveTime::parse_from_str(raw, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(raw, "%H:%M"))
        .ok()?;
    Some(i64::from(time.num_seconds_from_midnight()))
}

/// [`second`] in whole minutes.
fn minute(raw: &str) -> Option<i64> {
    second(raw).map(|s| s / 60)
}

/// The instant a London clock reading means: of a repeated one, the reading
/// nearer `now`.
fn instant(at: NaiveDateTime, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match common::zone::london_resolve(at) {
        LocalTime::Single(t) => Some(t),
        LocalTime::Ambiguous { earliest, latest } => {
            Some(if (now - earliest).abs() <= (latest - now).abs() {
                earliest
            } else {
                latest
            })
        }
        LocalTime::Gap => common::zone::london_to_utc_gap_shifted(at),
    }
}

/// `to - from` on the clock, in `-720..720`.
fn clock_diff(from: i64, to: i64) -> i64 {
    (to - from + 720).rem_euclid(1440) - 720
}

/// The first of the working departure, pass and arrival.
fn working(call: &SampleCall) -> Option<i64> {
    [&call.wtd, &call.wtp, &call.wta]
        .into_iter()
        .find_map(|t| second(t))
}

/// One location of a service's newest schedule, placed in time.
struct Placed<'a> {
    call: &'a SampleCall,
    /// London clock time of the working time.
    at: NaiveDateTime,
}

impl Placed<'_> {
    /// The public or forecast time `raw`, on the day nearest this location's
    /// working time.
    fn clock(&self, raw: &str) -> Option<NaiveDateTime> {
        let working = i64::from(self.at.time().hour() * 60 + self.at.time().minute());
        let diff = clock_diff(working, minute(raw)?);
        let at = self.at.date().and_hms_opt(0, 0, 0)?;
        Some(at + Duration::minutes(working + diff))
    }

    fn is_public(&self) -> bool {
        self.call.pta.is_some() || self.call.ptd.is_some()
    }
}

/// A service's newest schedule in running order: locations older than the
/// newest schedule message are dropped (as `darwin::calls_for_trains`), and
/// the rest ordered by working time from the origin, across midnight.
fn in_order<'a>(ssd: NaiveDate, calls: &[&'a SampleCall]) -> Vec<Placed<'a>> {
    let newest = calls.iter().filter_map(|c| c.schedule_ts).max();
    let live: Vec<(&SampleCall, i64)> = calls
        .iter()
        .filter(|c| newest.is_none_or(|n| c.schedule_ts.max(c.ts_ts).is_some_and(|t| t >= n)))
        .filter_map(|c| Some((*c, working(c)?)))
        .collect();
    // The origin only departs. Without one (never expected), the earliest
    // departure time stands in.
    let origin = live
        .iter()
        .filter(|(c, _)| c.wta.is_empty() && c.wtp.is_empty())
        .map(|(_, t)| *t)
        .min()
        .or_else(|| live.iter().map(|(_, t)| *t).min());
    let (Some(origin), Some(midnight)) = (origin, ssd.and_hms_opt(0, 0, 0)) else {
        return Vec::new();
    };
    let mut placed: Vec<Placed<'a>> = live
        .into_iter()
        .map(|(call, t)| Placed {
            call,
            at: midnight + Duration::seconds(origin + (t - origin).rem_euclid(86_400)),
        })
        .collect();
    placed.sort_by(|a, b| (a.at, &a.call.tiploc).cmp(&(b.at, &b.call.tiploc)));
    placed
}

/// A board row before the station's rows are cut to `opts.rows`.
struct Row {
    booked: DateTime<Utc>,
    suppressed: bool,
    deactivated_delayed: bool,
    departure: StationDeparture,
}

/// The row of the departure at `placed[index]`, if it belongs on a board at
/// `now`.
fn board_row(
    reference: &DarwinReference,
    service: &SampleService,
    placed: &[Placed<'_>],
    index: usize,
    opts: &DarwinSampleOpts,
    now: DateTime<Utc>,
) -> Option<Row> {
    let here = &placed[index];
    let call = here.call;
    if call.departure_at.is_some() {
        return None;
    }
    let ptd = call.ptd.as_deref()?;
    let booked_clock = here.clock(ptd)?;
    let booked = instant(booked_clock, now)?;
    if booked > now + Duration::minutes(opts.window_minutes)
        || booked < now - Duration::minutes(opts.lookback_minutes)
    {
        return None;
    }
    let later: Vec<&Placed<'_>> = placed[index + 1..]
        .iter()
        .filter(|p| p.is_public())
        .collect();
    // No later public arrival: the service terminates here.
    let scheduled_end = later.iter().rfind(|p| p.call.pta.is_some())?;
    let cancelled = call.is_cancelled || later.iter().all(|p| p.call.is_cancelled);
    let delayed = !cancelled && call.departure_delayed;
    let forecast = call.departure_et.as_deref().filter(|_| !cancelled);
    let expected_clock = forecast
        .and_then(|et| here.clock(et))
        .unwrap_or(booked_clock);
    let expected = instant(expected_clock, now)?;
    if !delayed && expected < now - Duration::minutes(1) {
        return None;
    }
    let (estimated, delay_minutes) = if cancelled {
        ("Cancelled".to_string(), 0)
    } else if delayed {
        ("Delayed".to_string(), 0)
    } else if expected_clock == booked_clock {
        ("On time".to_string(), 0)
    } else {
        (
            expected_clock.format("%H:%M").to_string(),
            (expected - booked).num_minutes().max(0),
        )
    };
    let mut calling_points: Vec<BoardCallingPoint> = Vec::new();
    let mut skipped_stations = Vec::new();
    for next in &later {
        let Some(crs) = reference.crs_of(&next.call.tiploc) else {
            continue;
        };
        if next.call.is_cancelled && !cancelled {
            skipped_stations.push(crs.clone());
        }
        calling_points.push(BoardCallingPoint {
            crs,
            location_name: None,
            st: next.call.pta.clone().or_else(|| next.call.ptd.clone()),
            et: next.call.arrival_et.clone(),
            at: next.call.arrival_at.clone(),
            is_cancelled: cancelled || next.call.is_cancelled,
        });
    }
    let hidden = call.platform_suppressed || call.platform_cis_suppressed || call.is_suppressed;
    let platform = call
        .platform
        .clone()
        .filter(|p| !hidden && !cancelled && !p.trim().is_empty());
    let mode = match service.train_id.as_deref() {
        Some("0B00") => Some(ServiceMode::Bus),
        Some("0S00") => Some(ServiceMode::Ferry),
        _ => None,
    };
    Some(Row {
        booked,
        suppressed: call.is_suppressed,
        deactivated_delayed: delayed && service.deactivated,
        departure: StationDeparture {
            service_id: service.rid.clone(),
            operator: service.toc.clone().unwrap_or_default(),
            destination_crs: reference
                .crs_of(&scheduled_end.call.tiploc)
                .unwrap_or_default(),
            scheduled: booked_clock.format("%H:%M").to_string(),
            estimated,
            is_cancelled: cancelled,
            delay_minutes: i32::try_from(delay_minutes).unwrap_or(i32::MAX),
            cancel_reason: None,
            delay_reason: None,
            headcode: None,
            skipped_stations,
            platform,
            planned_platform: None,
            rsid: service.rsid.clone(),
            calling_points,
            mode,
        },
    })
}

/// The pure part of [`darwin_station_samples`]: `services` and `calls` as
/// read, `fetched_at` the feed's freshness (`None`: never applied).
#[must_use]
pub fn assemble(
    reference: &DarwinReference,
    stations: &[String],
    services: &[SampleService],
    calls: &[SampleCall],
    fetched_at: Option<DateTime<Utc>>,
    opts: &DarwinSampleOpts,
    now: DateTime<Utc>,
) -> DarwinSamples {
    let mut out = DarwinSamples::default();
    // TIPLOC -> the requested stations whose board covers it.
    let mut boards: HashMap<String, Vec<&str>> = HashMap::new();
    let mut rows: HashMap<&str, Vec<Row>> = HashMap::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for station in stations {
        if !seen.insert(station) {
            continue;
        }
        let tiplocs = reference.tiplocs_of(station);
        if tiplocs.is_empty() {
            out.unmapped.push(station.clone());
            continue;
        }
        rows.insert(station, Vec::new());
        for tiploc in tiplocs {
            boards.entry(tiploc).or_default().push(station);
        }
    }
    out.unmapped.sort();
    let Some(fetched_at) = fetched_at else {
        return out;
    };

    // Darwin can hold several live RIDs for one train: the newest heard of.
    let mut newest: HashMap<(&str, NaiveDate), &SampleService> = HashMap::new();
    for service in services {
        newest
            .entry((service.uid.as_str(), service.ssd))
            .and_modify(|held| {
                if (service.message_ts, &service.rid) > (held.message_ts, &held.rid) {
                    *held = service;
                }
            })
            .or_insert(service);
    }
    let mut calls_of: HashMap<&str, Vec<&SampleCall>> = HashMap::new();
    for call in calls {
        calls_of.entry(&call.rid).or_default().push(call);
    }
    for service in newest.values() {
        let Some(calls) = calls_of.get(service.rid.as_str()) else {
            continue;
        };
        let placed = in_order(service.ssd, calls);
        for (index, here) in placed.iter().enumerate() {
            let Some(stations) = boards.get(&here.call.tiploc) else {
                continue;
            };
            let Some(row) = board_row(reference, service, &placed, index, opts, now) else {
                continue;
            };
            for station in stations {
                rows.entry(station).or_default().push(Row {
                    booked: row.booked,
                    suppressed: row.suppressed,
                    deactivated_delayed: row.deactivated_delayed,
                    departure: row.departure.clone(),
                });
            }
        }
    }
    for (station, mut rows) in rows {
        rows.sort_by(|a, b| {
            (a.booked, &a.departure.service_id).cmp(&(b.booked, &b.departure.service_id))
        });
        rows.truncate(opts.rows);
        out.unresolved_destinations += rows
            .iter()
            .filter(|r| r.departure.destination_crs.is_empty())
            .count() as u64;
        out.suppressed_rows.extend(
            rows.iter()
                .filter(|r| r.suppressed)
                .map(|r| (station.to_string(), r.departure.service_id.clone())),
        );
        out.deactivated_delayed_rows.extend(
            rows.iter()
                .filter(|r| r.deactivated_delayed)
                .map(|r| (station.to_string(), r.departure.service_id.clone())),
        );
        out.samples.insert(
            station.to_string(),
            StationSample {
                crs: station.to_string(),
                polled_at: fetched_at,
                departures: rows.into_iter().map(|r| r.departure).collect(),
                truncated_to: None,
            },
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn text(codes: &[(&str, &str)]) -> Vec<(String, String)> {
        codes
            .iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect()
    }

    fn groups() -> StationGroups {
        StationGroups::from_rows([
            ("STP", "STP", "public"),
            ("STP", "SPL", "member"),
            ("STP", "SPX", "member"),
            ("PAD", "PAD", "public"),
            ("PAD", "PDX", "member"),
        ])
        .expect("valid groups")
    }

    fn reference() -> DarwinReference {
        let canon = CrsCanon::new(&groups(), [("ABX", "ABW"), ("XHZ", "HHY")]);
        DarwinReference::new(
            text(&[
                ("AAA", "AAA"),
                ("BBB", "BBB"),
                ("CCC", "CCC"),
                ("DDD", "DDD"),
                ("PADTON", "PAD"),
                ("PADTLL", "PDX"),
                ("STPADOM", "STP"),
                ("STPXBOX", "SPL"),
                ("ABWDLL", "ABX"),
                ("GALTILL", "XGQ"),
                ("HTRWAPT", "HXX"),
            ]),
            [
                ("COACH".to_string(), Some("EMA".to_string()), None),
                ("STOP".to_string(), None, Some("BBB".to_string())),
                ("HTRBUS3".to_string(), None, Some("HXX".to_string())),
                // tiploc_crs wins over tiploc_locations.
                ("AAA".to_string(), Some("ZZZ".to_string()), None),
            ],
            canon,
        )
    }

    /// 2026-07-10 12:00 London (BST).
    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 7, 10, 11, 0, 0)
            .single()
            .expect("valid instant")
    }

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 7, day).expect("valid date")
    }

    fn service(rid: &str) -> SampleService {
        SampleService {
            rid: rid.to_string(),
            uid: format!("U{rid}"),
            ssd: date(10),
            toc: Some("XX".to_string()),
            train_id: Some("1A01".to_string()),
            rsid: None,
            message_ts: now(),
            deactivated: false,
        }
    }

    fn at(base: &str, add: i64) -> String {
        let m = (minute(base).expect("time") + add).rem_euclid(1440);
        format!("{:02}:{:02}", m / 60, m % 60)
    }

    /// A service calling at `stops` (`(tiploc, time)`): the first departs
    /// only, the last arrives only.
    fn calls(rid: &str, stops: &[(&str, &str)]) -> Vec<SampleCall> {
        stops
            .iter()
            .enumerate()
            .map(|(i, (tiploc, time))| {
                let (first, last) = (i == 0, i + 1 == stops.len());
                let departure = at(time, 1);
                SampleCall {
                    rid: rid.to_string(),
                    tiploc: (*tiploc).to_string(),
                    wta: if first {
                        String::new()
                    } else {
                        (*time).to_string()
                    },
                    wtd: if last {
                        String::new()
                    } else {
                        departure.clone()
                    },
                    pta: (!first).then(|| (*time).to_string()),
                    ptd: (!last).then_some(departure),
                    ..SampleCall::default()
                }
            })
            .collect()
    }

    fn build(stations: &[&str], services: &[SampleService], calls: &[SampleCall]) -> DarwinSamples {
        let stations: Vec<String> = stations.iter().map(|s| (*s).to_string()).collect();
        assemble(
            &reference(),
            &stations,
            services,
            calls,
            Some(now()),
            &DarwinSampleOpts::default(),
            now(),
        )
    }

    fn only(out: &DarwinSamples, station: &str) -> StationDeparture {
        let departures = &out.samples[station].departures;
        assert_eq!(departures.len(), 1, "{departures:?}");
        departures[0].clone()
    }

    #[test]
    fn every_code_of_a_station_is_its_public_one() {
        let canon = reference().canon().clone();
        assert_eq!(canon.canonical("pdx "), "PAD");
        assert_eq!(canon.canonical("SPX"), "STP");
        assert_eq!(canon.canonical("ABX"), "ABW");
        assert_eq!(canon.canonical("XGQ"), "SGB");
        assert_eq!(canon.canonical("ZBK"), "BHO");
        assert_eq!(canon.canonical("PAD"), "PAD");
        assert_eq!(canon.canonical("QQQ"), "QQQ");
    }

    #[test]
    fn a_public_station_covers_its_members_and_aliases_and_a_member_itself() {
        let reference = reference();
        let tiplocs = |s: &str| reference.tiplocs_of(s).into_iter().collect::<Vec<_>>();
        assert_eq!(tiplocs("PAD"), ["PADTLL", "PADTON"]);
        assert_eq!(tiplocs("PDX"), ["PADTLL"]);
        assert_eq!(tiplocs("STP"), ["STPADOM", "STPANCI", "STPXBOX"]);
        assert_eq!(tiplocs("ABW"), ["ABWDLL"]);
        assert_eq!(tiplocs("SGB"), ["GALTILL"]);
        assert_eq!(tiplocs("QQQ"), [""; 0]);
    }

    #[test]
    fn places_without_a_tiploc_crs_row_take_the_location_tables_code() {
        let reference = reference();
        assert_eq!(reference.crs_of("COACH").as_deref(), Some("EMA"));
        assert_eq!(reference.crs_of("STOP").as_deref(), Some("BBB"));
        assert_eq!(reference.crs_of("HTRBUS3").as_deref(), Some("HWE"));
        assert_eq!(reference.crs_of("AAA").as_deref(), Some("AAA"));
        assert_eq!(reference.crs_of("NOWHERE"), None);
    }

    #[test]
    fn a_departure_reads_as_a_board_row() {
        let stops = calls(
            "r1",
            &[("AAA", "12:09"), ("BBB", "12:30"), ("COACH", "12:50")],
        );
        let out = build(&["AAA", "QQQ"], &[service("r1")], &stops);
        assert_eq!(out.unmapped, ["QQQ"]);
        let dep = only(&out, "AAA");
        assert_eq!(dep.service_id, "r1");
        assert_eq!(dep.operator, "XX");
        assert_eq!(dep.scheduled, "12:10");
        assert_eq!(dep.estimated, "On time");
        assert_eq!(dep.destination_crs, "EMA");
        assert_eq!(
            dep.calling_points
                .iter()
                .map(|c| c.crs.as_str())
                .collect::<Vec<_>>(),
            ["BBB", "EMA"]
        );
        assert_eq!(out.samples["AAA"].polled_at, now());
    }

    #[test]
    fn a_forecast_gives_the_delay_and_a_delayed_flag_wins_over_it() {
        let mut stops = calls("r1", &[("AAA", "12:09"), ("BBB", "12:30")]);
        stops[0].departure_et = Some("12:17".to_string());
        let dep = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
        assert_eq!((dep.estimated.as_str(), dep.delay_minutes), ("12:17", 7));

        stops[0].departure_delayed = true;
        let dep = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
        assert_eq!((dep.estimated.as_str(), dep.delay_minutes), ("Delayed", 0));
    }

    #[test]
    fn a_service_with_every_later_call_cancelled_departs_cancelled() {
        let mut stops = calls(
            "r1",
            &[("AAA", "12:09"), ("BBB", "12:30"), ("CCC", "12:50")],
        );
        stops[0].platform = Some("2".to_string());
        stops[1].is_cancelled = true;
        stops[2].is_cancelled = true;
        let dep = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
        assert!(dep.is_cancelled);
        assert_eq!(dep.estimated, "Cancelled");
        assert_eq!(dep.platform, None);
        assert_eq!(dep.skipped_stations, [""; 0]);
        assert_eq!(dep.destination_crs, "CCC");
    }

    #[test]
    fn a_part_cancelled_service_skips_stops_and_ends_where_it_still_runs_to() {
        let mut stops = calls(
            "r1",
            &[("AAA", "12:09"), ("BBB", "12:30"), ("CCC", "12:50")],
        );
        stops[2].is_cancelled = true;
        let dep = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
        assert!(!dep.is_cancelled);
        assert_eq!(dep.skipped_stations, ["CCC"]);
        assert_eq!(dep.destination_crs, "CCC");
    }

    #[test]
    fn a_suppressed_platform_is_absent() {
        for flag in 0..3 {
            let mut stops = calls("r1", &[("AAA", "12:09"), ("BBB", "12:30")]);
            stops[0].platform = Some("2".to_string());
            let shown = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
            assert_eq!(shown.platform.as_deref(), Some("2"));
            match flag {
                0 => stops[0].platform_suppressed = true,
                1 => stops[0].platform_cis_suppressed = true,
                _ => stops[0].is_suppressed = true,
            }
            let hidden = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
            assert_eq!(hidden.platform, None);
        }
    }

    #[test]
    fn departed_past_far_ahead_and_terminating_calls_are_not_rows() {
        let row = |stops: &[SampleCall]| {
            build(&["AAA"], &[service("r1")], stops).samples["AAA"]
                .departures
                .len()
        };
        let mut left = calls("r1", &[("AAA", "12:09"), ("BBB", "12:30")]);
        left[0].departure_at = Some("12:10".to_string());
        assert_eq!(row(&left), 0);
        assert_eq!(row(&calls("r1", &[("AAA", "08:30"), ("BBB", "12:30")])), 0);
        // A very late train, booked over two hours ago, stays.
        let mut very_late = calls("r1", &[("AAA", "09:29"), ("BBB", "12:30")]);
        very_late[0].departure_et = Some("12:05".to_string());
        assert_eq!(row(&very_late), 1);
        assert_eq!(row(&calls("r1", &[("AAA", "14:30"), ("BBB", "15:30")])), 0);
        assert_eq!(row(&calls("r1", &[("BBB", "11:50"), ("AAA", "12:30")])), 0);
        // Booked in the past and still expected: a late train stays.
        let mut late = calls("r1", &[("AAA", "11:29"), ("BBB", "12:30")]);
        late[0].departure_et = Some("12:05".to_string());
        assert_eq!(row(&late), 1);
    }

    #[test]
    fn a_call_after_midnight_belongs_to_the_day_the_service_started() {
        // 2026-07-11 00:05 London; the service started on the 10th.
        let now = Utc
            .with_ymd_and_hms(2026, 7, 10, 23, 5, 0)
            .single()
            .expect("valid instant");
        let stops = calls(
            "r1",
            &[("BBB", "23:40"), ("AAA", "00:19"), ("CCC", "00:40")],
        );
        let out = assemble(
            &reference(),
            &["AAA".to_string()],
            &[service("r1")],
            &stops,
            Some(now),
            &DarwinSampleOpts::default(),
            now,
        );
        let dep = only(&out, "AAA");
        assert_eq!(dep.scheduled, "00:20");
        assert_eq!(dep.destination_crs, "CCC");
    }

    #[test]
    fn the_board_ranges_split_at_midnight_for_both_service_dates() {
        let now = Utc
            .with_ymd_and_hms(2026, 7, 10, 22, 30, 0)
            .single()
            .expect("valid instant");
        let range = |day, lo: &str, hi: &str| (date(day), lo.to_string(), hi.to_string());
        assert_eq!(
            board_ranges(now, &DarwinSampleOpts::default()),
            [
                range(10, "20:30", "23:59"),
                range(11, "00:00", "01:30"),
                range(10, "00:00", "01:30"),
            ]
        );
    }

    #[test]
    fn the_previous_service_date_is_read_only_before_noon() {
        let range = |day, lo: &str, hi: &str| (date(day), lo.to_string(), hi.to_string());
        let at_utc = |hour| {
            Utc.with_ymd_and_hms(2026, 7, 10, hour, 0, 0)
                .single()
                .expect("valid instant")
        };
        // 09:00 London: services that started on the 9th may still run.
        assert_eq!(
            board_ranges(at_utc(8), &DarwinSampleOpts::default()),
            [range(10, "06:00", "11:00"), range(9, "06:00", "11:00")]
        );
        // 16:00 London.
        assert_eq!(
            board_ranges(at_utc(15), &DarwinSampleOpts::default()),
            [range(10, "13:00", "18:00")]
        );
    }

    #[test]
    fn the_window_is_measured_across_the_autumn_clock_change() {
        // 2026-10-25, 01:05 GMT (the second 01:05 of the night).
        let now = Utc
            .with_ymd_and_hms(2026, 10, 25, 1, 5, 0)
            .single()
            .expect("valid instant");
        let night = NaiveDate::from_ymd_opt(2026, 10, 25).expect("valid date");
        let mut late = service("r1");
        late.ssd = night;
        // Booked 01:50 BST, fifteen minutes before `now`; expected 01:05 GMT
        // plus one.
        let mut stops = calls("r1", &[("AAA", "01:49"), ("BBB", "02:30")]);
        stops[0].departure_et = Some("01:06".to_string());
        let out = assemble(
            &reference(),
            &["AAA".to_string()],
            &[late],
            &stops,
            Some(now),
            &DarwinSampleOpts::default(),
            now,
        );
        let dep = only(&out, "AAA");
        assert_eq!(
            (dep.scheduled.as_str(), dep.estimated.as_str()),
            ("01:50", "01:06")
        );
        assert_eq!(dep.delay_minutes, 16);

        // The clock ranges cover both readings of the repeated hour.
        let short = DarwinSampleOpts {
            window_minutes: 5,
            lookback_minutes: 30,
            ..DarwinSampleOpts::default()
        };
        let (_, lo, hi) = board_ranges(now, &short)[0].clone();
        assert_eq!((lo.as_str(), hi.as_str()), ("00:35", "02:10"));
    }

    #[test]
    fn delayed_rows_of_deactivated_services_are_listed() {
        let mut stops = calls("r1", &[("AAA", "12:09"), ("BBB", "12:30")]);
        let mut gone = service("r1");
        gone.deactivated = true;
        let listed = |stops: &[SampleCall], service: &SampleService| {
            let out = build(&["AAA"], std::slice::from_ref(service), stops);
            assert_eq!(out.samples["AAA"].departures.len(), 1);
            out.deactivated_delayed_rows
                .contains(&("AAA".to_string(), "r1".to_string()))
        };
        assert!(!listed(&stops, &gone));
        stops[0].departure_delayed = true;
        assert!(listed(&stops, &gone));
        assert!(!listed(&stops, &service("r1")));
    }

    #[test]
    fn the_window_is_measured_across_the_spring_clock_change() {
        // 2026-03-29, 00:50 GMT: ten minutes before 01:00 becomes 02:00 BST.
        let now = Utc
            .with_ymd_and_hms(2026, 3, 29, 0, 50, 0)
            .single()
            .expect("valid instant");
        let night = NaiveDate::from_ymd_opt(2026, 3, 29).expect("valid date");
        let (mut late, mut next) = (service("r1"), service("r2"));
        late.ssd = night;
        next.ssd = night;
        // Booked 00:40, expected 02:00: twenty minutes, not eighty.
        let mut stops = calls("r1", &[("AAA", "00:39"), ("BBB", "02:30")]);
        stops[0].departure_et = Some("02:00".to_string());
        // Booked 02:05: fifteen minutes ahead, not seventy-five.
        stops.extend(calls("r2", &[("AAA", "02:04"), ("BBB", "02:30")]));
        let opts = DarwinSampleOpts {
            window_minutes: 20,
            ..DarwinSampleOpts::default()
        };
        let out = assemble(
            &reference(),
            &["AAA".to_string()],
            &[late, next],
            &stops,
            Some(now),
            &opts,
            now,
        );
        let rows: Vec<(&str, &str, i32)> = out.samples["AAA"]
            .departures
            .iter()
            .map(|d| (d.scheduled.as_str(), d.estimated.as_str(), d.delay_minutes))
            .collect();
        assert_eq!(rows, [("00:40", "02:00", 20), ("02:05", "On time", 0)]);
        // The ranges for the day of the change reach 02:10 BST, past both.
        let day = (night, "00:00".to_string(), "02:10".to_string());
        assert!(board_ranges(now, &opts).contains(&day));
    }

    #[test]
    fn working_times_order_calls_to_the_second() {
        let mut stops = calls(
            "r1",
            &[("AAA", "12:09"), ("CCC", "12:30"), ("BBB", "12:30")],
        );
        stops[1].wta = "12:30".to_string();
        stops[1].wtd = "12:30".to_string();
        stops[1].ptd = Some("12:30".to_string());
        stops[2].wta = "12:30:30".to_string();
        let dep = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
        assert_eq!(dep.destination_crs, "BBB");
    }

    #[test]
    fn a_circular_service_departs_each_time_it_calls_and_ends_where_it_began() {
        let stops = calls(
            "r1",
            &[
                ("BBB", "11:59"),
                ("AAA", "12:09"),
                ("CCC", "12:30"),
                ("BBB", "12:50"),
            ],
        );
        let twice = calls(
            "r2",
            &[
                ("AAA", "12:19"),
                ("CCC", "12:30"),
                ("AAA", "12:40"),
                ("BBB", "12:50"),
            ],
        );
        let out = build(&["BBB"], &[service("r1")], &stops);
        assert_eq!(only(&out, "BBB").destination_crs, "BBB");
        let out = build(&["AAA"], &[service("r2")], &twice);
        let booked: Vec<&str> = out.samples["AAA"]
            .departures
            .iter()
            .map(|d| d.scheduled.as_str())
            .collect();
        assert_eq!(booked, ["12:20", "12:41"]);
    }

    #[test]
    fn a_group_station_shows_every_members_departures() {
        let mut stops = calls("r1", &[("STPADOM", "12:09"), ("BBB", "12:30")]);
        stops.extend(calls("r2", &[("STPXBOX", "12:19"), ("CCC", "12:40")]));
        stops.extend(calls("r3", &[("STPANCI", "12:29"), ("DDD", "12:50")]));
        let services = [service("r1"), service("r2"), service("r3")];
        let out = build(&["STP", "SPL"], &services, &stops);
        let ids = |station: &str| {
            out.samples[station]
                .departures
                .iter()
                .map(|d| d.service_id.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("STP"), ["r1", "r2", "r3"]);
        assert_eq!(ids("SPL"), ["r2"]);
    }

    #[test]
    fn rows_at_a_suppressed_location_are_listed() {
        let mut stops = calls("r1", &[("AAA", "12:09"), ("BBB", "12:30")]);
        assert!(
            build(&["AAA"], &[service("r1")], &stops)
                .suppressed_rows
                .is_empty()
        );
        stops[0].is_suppressed = true;
        let out = build(&["AAA"], &[service("r1")], &stops);
        assert_eq!(only(&out, "AAA").service_id, "r1");
        assert!(
            out.suppressed_rows
                .contains(&("AAA".to_string(), "r1".to_string()))
        );
    }

    #[test]
    fn locations_of_an_older_schedule_are_ignored() {
        let mut stops = calls(
            "r1",
            &[("AAA", "12:09"), ("BBB", "12:30"), ("CCC", "12:50")],
        );
        for stop in &mut stops {
            stop.schedule_ts = Some(now());
        }
        stops[2].schedule_ts = Some(now() - Duration::hours(1));
        let dep = only(&build(&["AAA"], &[service("r1")], &stops), "AAA");
        assert_eq!(dep.destination_crs, "BBB");
    }

    #[test]
    fn one_train_with_two_rids_is_one_row_and_rows_are_cut_by_booked_time() {
        let mut newer = service("r2");
        newer.uid = "Ur1".to_string();
        newer.message_ts = now() + Duration::seconds(1);
        let mut stops = calls("r1", &[("AAA", "12:09"), ("BBB", "12:30")]);
        stops.extend(calls("r2", &[("AAA", "12:19"), ("BBB", "12:40")]));
        let out = build(&["AAA"], &[service("r1"), newer], &stops);
        assert_eq!(only(&out, "AAA").service_id, "r2");

        let mut services = Vec::new();
        let mut stops = Vec::new();
        for i in (0..12).rev() {
            let rid = format!("r{i:02}");
            services.push(service(&rid));
            stops.extend(calls(&rid, &[("AAA", &at("12:05", i)), ("BBB", "13:00")]));
        }
        let out = build(&["AAA"], &services, &stops);
        let ids: Vec<&str> = out.samples["AAA"]
            .departures
            .iter()
            .map(|d| d.service_id.as_str())
            .collect();
        assert_eq!(ids.len(), 10);
        assert_eq!((ids[0], ids[9]), ("r00", "r09"));
    }

    #[test]
    fn buses_and_ferries_carry_their_mode() {
        let mut bus = service("r1");
        bus.train_id = Some("0B00".to_string());
        let stops = calls("r1", &[("AAA", "12:09"), ("BBB", "12:30")]);
        let dep = only(&build(&["AAA"], &[bus], &stops), "AAA");
        assert_eq!(dep.mode, Some(ServiceMode::Bus));
    }

    #[test]
    fn a_feed_never_applied_gives_no_samples() {
        let out = assemble(
            &reference(),
            &["AAA".to_string()],
            &[],
            &[],
            None,
            &DarwinSampleOpts::default(),
            now(),
        );
        assert!(out.samples.is_empty());
    }
}

#[cfg(test)]
mod db_tests {
    use chrono::SubsecRound;
    use sqlx::Row as _;

    use super::*;

    // Fixture codes are `ZQ` prefixed and dated 2099, so the cleanup cannot
    // touch real rows.
    const PREFIX: &str = "209907108Z9";

    async fn cleanup(pool: &PgPool) {
        for sql in [
            "DELETE FROM darwin_calls WHERE rid LIKE '209907108Z9%'",
            "DELETE FROM darwin_services WHERE rid LIKE '209907108Z9%'",
            "DELETE FROM tiploc_crs WHERE tiploc LIKE 'ZQS%'",
            "DELETE FROM station_crs_groups WHERE group_crs = 'ZQA'",
        ] {
            sqlx::query(sql).execute(pool).await.expect("cleanup");
        }
    }

    async fn pool() -> PgPool {
        let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
        PgPool::connect(&url).await.expect("connect")
    }

    /// One service of the fixture: `n` names its RID and UID, `uid` shares a
    /// train between two RIDs.
    async fn service(pool: &PgPool, n: u32, uid: u32, ssd: &str, flags: (bool, bool, u32)) {
        let (deleted, passenger, age) = flags;
        sqlx::query(
            "INSERT INTO darwin_services \
             (rid, uid, ssd, toc, train_id, is_deleted, is_passenger, message_ts) \
             VALUES ($1, $2, $3::date, 'XX', '1A01', $4, $5, now() - make_interval(secs => $6))",
        )
        .bind(format!("{PREFIX}{n:04}"))
        .bind(format!("Z9{uid:04}"))
        .bind(ssd)
        .bind(deleted)
        .bind(passenger)
        .bind(f64::from(age))
        .execute(pool)
        .await
        .expect("service");
    }

    /// Service `n` from `from` at `time` to ZQSB half an hour later.
    async fn run(pool: &PgPool, n: u32, ssd: &str, from: &str, times: (&str, &str)) {
        sqlx::query(
            "INSERT INTO darwin_calls (rid, tiploc, wta, wtd, ssd, pta, ptd) \
             VALUES ($1, $2, '', $4, $3::date, NULL, $4), \
                    ($1, 'ZQSB', $5, '', $3::date, $5, NULL)",
        )
        .bind(format!("{PREFIX}{n:04}"))
        .bind(from)
        .bind(ssd)
        .bind(times.0)
        .bind(times.1)
        .execute(pool)
        .await
        .expect("calls");
    }

    #[tokio::test]
    #[ignore = "requires DATABASE_URL with migrations applied"]
    async fn the_sample_is_read_from_the_darwin_tables() {
        let pool = pool().await;
        cleanup(&pool).await;
        // 2099-07-10 09:00 London.
        let now = DateTime::parse_from_rfc3339("2099-07-10T08:00:00Z")
            .expect("instant")
            .with_timezone(&Utc)
            .trunc_subsecs(0);
        for sql in [
            "INSERT INTO tiploc_crs (tiploc, crs, station_name, stanox, source_sequence) \
             VALUES ('ZQSA', 'ZQA', 'A', '00001', 0), ('ZQSB', 'ZQB', 'B', '00002', 0), \
                    ('ZQSM', 'ZQM', 'M', '00003', 0)",
            "INSERT INTO station_crs_groups (group_crs, member_crs, role) \
             VALUES ('ZQA', 'ZQA', 'public'), ('ZQA', 'ZQM', 'member')",
        ] {
            sqlx::query(sql).execute(&pool).await.expect("reference");
        }
        let day = "2099-07-10";
        // 1: on time but for a forecast.
        service(&pool, 1, 1, day, (false, true, 0)).await;
        run(&pool, 1, day, "ZQSA", ("09:10", "09:40")).await;
        sqlx::query(
            "UPDATE darwin_calls SET departure_et = '09:16' WHERE rid = $1 AND ptd IS NOT NULL",
        )
        .bind(format!("{PREFIX}0001"))
        .execute(&pool)
        .await
        .expect("forecast");
        // 2: deleted. 3: not a passenger service.
        service(&pool, 2, 2, day, (true, true, 0)).await;
        run(&pool, 2, day, "ZQSA", ("09:11", "09:41")).await;
        service(&pool, 3, 3, day, (false, false, 0)).await;
        run(&pool, 3, day, "ZQSA", ("09:12", "09:42")).await;
        // 4: already left.
        service(&pool, 4, 4, day, (false, true, 0)).await;
        run(&pool, 4, day, "ZQSA", ("09:13", "09:43")).await;
        sqlx::query(
            "UPDATE darwin_calls SET departure_at = '09:13' WHERE rid = $1 AND ptd IS NOT NULL",
        )
        .bind(format!("{PREFIX}0004"))
        .execute(&pool)
        .await
        .expect("departed");
        // 5: started the day before, calls after midnight.
        service(&pool, 5, 5, "2099-07-09", (false, true, 0)).await;
        for sql in [
            "INSERT INTO darwin_calls (rid, tiploc, wtd, ssd, ptd) \
             VALUES ($1, 'ZQSB', '23:00', '2099-07-09', '23:00')",
            "INSERT INTO darwin_calls (rid, tiploc, wta, wtd, ssd, pta, ptd) \
             VALUES ($1, 'ZQSA', '09:19', '09:20', '2099-07-09', '09:19', '09:20')",
            "INSERT INTO darwin_calls (rid, tiploc, wta, ssd, pta) \
             VALUES ($1, 'ZQSB', '09:50', '2099-07-09', '09:50')",
        ] {
            sqlx::query(sql)
                .bind(format!("{PREFIX}0005"))
                .execute(&pool)
                .await
                .expect("overnight");
        }
        // 7 and 8: one train, two RIDs; the newer has no call in the window,
        // so the older must not stand in for it.
        service(&pool, 7, 7, day, (false, true, 60)).await;
        run(&pool, 7, day, "ZQSA", ("09:25", "09:55")).await;
        service(&pool, 8, 7, day, (false, true, 0)).await;
        run(&pool, 8, day, "ZQSA", ("20:00", "20:30")).await;
        // 9: from the group's member station.
        service(&pool, 9, 9, day, (false, true, 0)).await;
        run(&pool, 9, day, "ZQSM", ("09:30", "09:59")).await;
        // Another test may have written the feed's marker; keep it.
        sqlx::query(
            "INSERT INTO ingest_freshness (source, fetched_at) VALUES ($1, now()) \
             ON CONFLICT (source) DO NOTHING",
        )
        .bind(common::darwin::FRESHNESS_SOURCE)
        .execute(&pool)
        .await
        .expect("marker");

        let reference = DarwinReference::load(&pool, [("", ""); 0])
            .await
            .expect("reference");
        let out = darwin_station_samples(
            &pool,
            &reference,
            &["ZQA".to_string()],
            &DarwinSampleOpts::default(),
            now,
        )
        .await;
        cleanup(&pool).await;

        let departures = &out.expect("samples").samples["ZQA"].departures;
        let found: Vec<(&str, &str)> = departures
            .iter()
            .map(|d| (&d.service_id[PREFIX.len()..], d.scheduled.as_str()))
            .collect();
        assert_eq!(
            found,
            [("0001", "09:10"), ("0005", "09:20"), ("0009", "09:30")]
        );
        assert_eq!(departures[0].delay_minutes, 6);
        assert_eq!(departures[0].destination_crs, "ZQB");
    }

    /// The plan of `sql`, as text, with sequential scans priced out: the
    /// fixture tables are small.
    async fn plan(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, sql: &str) -> String {
        let explain = format!("EXPLAIN {sql}");
        sqlx::query(&explain)
            .bind(vec!["ZQS0001".to_string()])
            .bind(vec![NaiveDate::from_ymd_opt(2099, 7, 10).expect("date")])
            .bind(vec!["09:00".to_string()])
            .bind(vec!["11:00".to_string()])
            .fetch_all(&mut **tx)
            .await
            .expect("explain")
            .iter()
            .map(|row| row.get::<String, _>(0))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[tokio::test]
    #[ignore = "requires DATABASE_URL with migrations applied"]
    async fn the_station_indexes_serve_the_board_queries() {
        let pool = pool().await;
        let mut tx = pool.begin().await.expect("begin");
        // Rolled back: enough stations that a station-first index is the
        // cheap way in.
        sqlx::query(
            "INSERT INTO darwin_calls (rid, tiploc, wtd, wta, ssd, ptd, pta) \
             SELECT '209907108Z9X' || i, 'ZQS' || lpad((i % 2000)::text, 4, '0'), '10:00', \
                    '09:59', DATE '2099-07-10', \
                    CASE WHEN i % 10 > 0 THEN '10:00' END, '09:59' \
             FROM generate_series(1, 20000) AS i",
        )
        .execute(&mut *tx)
        .await
        .expect("rows");
        for sql in ["ANALYZE darwin_calls", "SET LOCAL enable_seqscan = off"] {
            sqlx::query(sql).execute(&mut *tx).await.expect(sql);
        }
        let departures = plan(&mut tx, BOARD_RIDS_SQL).await;
        // The arrivals board's terminating trains (ds-api).
        let terminating = plan(
            &mut tx,
            "SELECT c.rid \
             FROM UNNEST($2::date[], $3::text[], $4::text[]) AS k(ssd, lo, hi) \
             JOIN darwin_calls c ON c.ssd = k.ssd AND c.pta >= k.lo AND c.pta < k.hi \
             WHERE c.tiploc = ANY($1::text[]) AND c.pta IS NOT NULL AND c.ptd IS NULL",
        )
        .await;
        tx.rollback().await.expect("rollback");
        assert!(
            departures.contains("darwin_calls_tiploc_ssd_ptd"),
            "{departures}"
        );
        assert!(
            terminating.contains("darwin_calls_tiploc_ssd_pta_terminating"),
            "{terminating}"
        );
    }
}
