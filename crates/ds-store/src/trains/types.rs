//! The journey stop domain types (`JourneyStop`, `StopStatus`,
//! `StopTimetable` and what they carry), moved from the api's `journey.rs`
//! (which re-exports them), with the stored calling-point shape they are
//! built from. `StopBoard` comes from the api's `stop_board.rs`.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::trains::london_to_utc;

/// Mirrors `schedule_matching::ScheduleCallingPointDto`'s exact camelCase
/// wire shape (the format `trains.calling_points` is stored in) -- a
/// separate, `Deserialize`-only type rather than importing that module's
/// private struct, matching this codebase's "each layer owns its own wire
/// shape" posture (the same relationship `frontend/lib/types.ts`'s
/// `ScheduleCallingPoint` already has to it, just on the Rust side).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawCallingPoint {
    pub tiploc: String,
    pub kind: schedule_query::CallingPointKind,
    pub booked_arrival: Option<chrono::NaiveTime>,
    pub booked_departure: Option<chrono::NaiveTime>,
    /// Mirrors `schedule_matching::ScheduleCallingPointDto::day_offset` /
    /// `schedule_query::CallingPoint::day_offset` -- how many calendar days
    /// past `service_date` this calling point's booked times actually fall
    /// on (a real overnight service crosses midnight mid-schedule; see that
    /// field's own doc comment). `#[serde(default)]` so a `trains.calling_points`
    /// row written before this field existed still deserializes, as `0`
    /// (the previous, buggy "always same day" behavior) rather than
    /// failing outright.
    #[serde(default)]
    pub day_offset: u8,
    /// Mirrors `schedule_matching::ScheduleCallingPointDto::platform` /
    /// `schedule_query::CallingPoint::platform` -- the CIF booked platform.
    /// `#[serde(default)]` for the same pre-existing-row reason as
    /// `day_offset` above: an older row reads as `None` ("not known").
    #[serde(default)]
    pub platform: Option<String>,
    /// Public times, exact working times and direction. Every field
    /// defaults, so a stored blob that predates them still deserializes.
    #[serde(flatten)]
    pub timetable: RawTimetable,
}

/// The public-time, working-time and direction fields of a
/// [`RawCallingPoint`] -- mirrors `schedule_matching::ScheduleCallingPointDto`
/// and the matching `schedule_calling_points_full` columns. See
/// docs/superpowers/specs/2026-10-01-working-vs-public-times-design.md.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RawTimetable {
    pub public_arrival: Option<chrono::NaiveTime>,
    pub public_departure: Option<chrono::NaiveTime>,
    /// Exact WTT times (`:30` for a half-minute). When absent (an older
    /// blob), the WTT time is rebuilt from `booked_*` plus the stored
    /// half-minute flags.
    pub working_arrival: Option<chrono::NaiveTime>,
    pub working_departure: Option<chrono::NaiveTime>,
    pub working_pass: Option<chrono::NaiveTime>,
    pub is_half_minute_arrival: bool,
    pub is_half_minute_departure: bool,
    /// `None` = not known (a row published before direction was); see
    /// [`direction_or_default`].
    pub can_board: Option<bool>,
    pub can_alight: Option<bool>,
    pub request_stop: Option<bool>,
}

/// `JourneyStop`'s timetable: its scheduled, public and working times and
/// its direction, flattened into it on the wire (`scheduledArrival`,
/// `scheduledDeparture`, `publicArrival`, `publicDeparture`,
/// `workingArrival`, `workingDeparture`, `workingPass`, `canBoard`,
/// `canAlight`, `requestStop`, `passingPoint`).
///
/// * `scheduled*` (served only, see [`StopTimetable::scheduled_arrival`]):
///   the time a passenger timetable shows, the public time, falling back to
///   the working time (truncated to the minute) only on a side with no
///   public time -- the departure of a set-down-only stop, the arrival of a
///   pick-up-only one, a schedule stored before public times were. The same
///   rule as `schedule_query::Connection::departure_min`. Until 2026-10-20
///   these were the working time (design doc §9 decision 1).
/// * `public*`: the public (GBTT) times -- what a passenger timetable and
///   the station screens show. `null` when there is no public call in that
///   direction (e.g. the departure of a set-down-only stop), and until the
///   next schedule publish for a schedule stored before these existed.
/// * `working*`: the exact working-timetable (WTT) times, with `:30`
///   seconds for a half-minute. `workingPass` is set only on a passing point
///   (the train runs through without stopping), which has no other time.
/// * `canBoard`/`canAlight`/`requestStop`: from the CIF Activity field. A
///   set-down-only stop has `canBoard: false`, a pick-up-only stop
///   `canAlight: false`.
/// * `passingPoint`: the schedule books no stop here (no arrival or
///   departure, only a pass time or none). It never changes with live data:
///   a TRUST movement at a passing point fills `actual*` and `delayMinutes`
///   (the train's progress) but never makes it a stop. A passenger stop
///   list leaves these rows out.
#[derive(Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "a wire shape: each bool is an independent CIF schedule flag served as its own field"
)]
pub struct StopTimetable {
    /// The working-timetable (WTT) arrival truncated to the minute. Internal,
    /// never served under this name: what TRUST and Darwin facts are matched
    /// on and what `estimated*` (this time plus TRUST's running delay) is
    /// built from. Set from TRUST's own planned time for a call the schedule
    /// lacks. The wire's `scheduledArrival` is
    /// [`StopTimetable::scheduled_arrival`].
    pub working_minute_arrival: Option<DateTime<Utc>>,
    /// The departure counterpart of `working_minute_arrival`.
    pub working_minute_departure: Option<DateTime<Utc>>,
    pub public_arrival: Option<DateTime<Utc>>,
    pub public_departure: Option<DateTime<Utc>>,
    pub working_arrival: Option<DateTime<Utc>>,
    pub working_departure: Option<DateTime<Utc>>,
    pub working_pass: Option<DateTime<Utc>>,
    pub can_board: bool,
    pub can_alight: bool,
    pub request_stop: bool,
    pub passing_point: bool,
}

impl StopTimetable {
    /// The served `scheduledArrival`: the public arrival, else the working
    /// one (to the minute) when this call has no public arrival.
    pub fn scheduled_arrival(&self) -> Option<DateTime<Utc>> {
        self.public_arrival.or(self.working_minute_arrival)
    }

    /// The served `scheduledDeparture`: the public departure, else the
    /// working one (to the minute) when this call has no public departure.
    pub fn scheduled_departure(&self) -> Option<DateTime<Utc>> {
        self.public_departure.or(self.working_minute_departure)
    }
}

/// [`StopTimetable`]'s wire shape: what its `Serialize` writes, and its
/// generated TypeScript (the api's `api_types`).
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(rename = "StopTimetable"))]
#[cfg_attr(
    feature = "ts",
    derive(schemars::JsonSchema),
    schemars(rename = "StopTimetable")
)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors StopTimetable's wire shape"
)]
pub struct StopTimetableWire {
    pub scheduled_arrival: Option<DateTime<Utc>>,
    pub scheduled_departure: Option<DateTime<Utc>>,
    pub public_arrival: Option<DateTime<Utc>>,
    pub public_departure: Option<DateTime<Utc>>,
    pub working_arrival: Option<DateTime<Utc>>,
    pub working_departure: Option<DateTime<Utc>>,
    pub working_pass: Option<DateTime<Utc>>,
    pub can_board: bool,
    pub can_alight: bool,
    pub request_stop: bool,
    pub passing_point: bool,
}

/// `ts_rs::TS` by way of [`StopTimetableWire`], written out because `#[ts(as)]` cannot
/// be flattened, and this type is `#[serde(flatten)]`ed into response types.
#[cfg(feature = "ts")]
impl ts_rs::TS for StopTimetable {
    type WithoutGenerics = <StopTimetableWire as ts_rs::TS>::WithoutGenerics;
    type OptionInnerType = Self;

    fn docs() -> Option<String> {
        <StopTimetableWire as ts_rs::TS>::docs()
    }
    fn ident(cfg: &ts_rs::Config) -> String {
        <StopTimetableWire as ts_rs::TS>::ident(cfg)
    }
    fn name(cfg: &ts_rs::Config) -> String {
        <StopTimetableWire as ts_rs::TS>::name(cfg)
    }
    fn inline(cfg: &ts_rs::Config) -> String {
        <StopTimetableWire as ts_rs::TS>::inline(cfg)
    }
    fn inline_flattened(cfg: &ts_rs::Config) -> String {
        <StopTimetableWire as ts_rs::TS>::inline_flattened(cfg)
    }
    fn decl(cfg: &ts_rs::Config) -> String {
        <StopTimetableWire as ts_rs::TS>::decl(cfg)
    }
    fn decl_concrete(cfg: &ts_rs::Config) -> String {
        <StopTimetableWire as ts_rs::TS>::decl_concrete(cfg)
    }
    fn visit_dependencies(v: &mut impl ts_rs::TypeVisitor) {
        <StopTimetableWire as ts_rs::TS>::visit_dependencies(v);
    }
    fn output_path() -> Option<std::path::PathBuf> {
        <StopTimetableWire as ts_rs::TS>::output_path()
    }
}

/// `schedule_query::CallingPointKind`'s values, for [`JourneyStop`]'s
/// JSON Schema only (that crate has no `schemars`). Never built.
#[cfg(feature = "ts")]
#[derive(schemars::JsonSchema)]
#[schemars(rename = "CallingPointKind")]
pub enum CallingPointKindSchema {
    Origin,
    Intermediate,
    Terminate,
}

/// `schemars::JsonSchema` by way of [`StopTimetableWire`], for the same
/// reason as its `ts_rs::TS` above (the api's `OpenAPI` document).
#[cfg(feature = "ts")]
impl schemars::JsonSchema for StopTimetable {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        <StopTimetableWire as schemars::JsonSchema>::schema_name()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <StopTimetableWire as schemars::JsonSchema>::json_schema(generator)
    }
}

impl Serialize for StopTimetable {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        StopTimetableWire {
            scheduled_arrival: self.scheduled_arrival(),
            scheduled_departure: self.scheduled_departure(),
            public_arrival: self.public_arrival,
            public_departure: self.public_departure,
            working_arrival: self.working_arrival,
            working_departure: self.working_departure,
            working_pass: self.working_pass,
            can_board: self.can_board,
            can_alight: self.can_alight,
            request_stop: self.request_stop,
            passing_point: self.passing_point,
        }
        .serialize(serializer)
    }
}

/// `booked` plus 30 seconds when `half_minute`.
fn with_half_minute(
    booked: Option<chrono::NaiveTime>,
    half_minute: bool,
) -> Option<chrono::NaiveTime> {
    booked.map(|time| {
        if half_minute {
            time + Duration::seconds(30)
        } else {
            time
        }
    })
}

/// The calendar date a public (or working) time falls on, given the WTT time
/// of the same call and that call's date. The two are minutes apart, so a
/// gap of more than 12 hours means they straddle midnight: a 23:59H WTT
/// arrival rounds up to a 00:00 public arrival on the next day.
fn date_near(
    reference: Option<chrono::NaiveTime>,
    date: NaiveDate,
    time: chrono::NaiveTime,
) -> NaiveDate {
    let Some(reference) = reference else {
        return date;
    };
    let gap = time.signed_duration_since(reference);
    if gap < -Duration::hours(12) {
        date + Duration::days(1)
    } else if gap > Duration::hours(12) {
        date - Duration::days(1)
    } else {
        date
    }
}

/// `(can_board, can_alight)` for a stop, defaulting what a row published
/// before direction existed does not say: the origin is boardable only, the
/// terminus alightable only, an untimed passing point neither, and any other
/// call both (the behaviour before direction was published).
fn direction_or_default(cp: &RawCallingPoint) -> (bool, bool) {
    let untimed = cp.booked_arrival.is_none() && cp.booked_departure.is_none();
    let (board, alight) = match cp.kind {
        _ if untimed => (false, false),
        schedule_query::CallingPointKind::Origin => (true, false),
        schedule_query::CallingPointKind::Terminate => (false, true),
        schedule_query::CallingPointKind::Intermediate => (true, true),
    };
    (
        cp.timetable.can_board.unwrap_or(board),
        cp.timetable.can_alight.unwrap_or(alight),
    )
}

impl StopTimetable {
    /// `arrival_date` is the stop's own date (its arrival's day);
    /// `departure_date` is its departure's, a day later for a stop that
    /// dwells across midnight (R-043). Each public/working time is dated
    /// against the WTT time on the same side.
    pub fn from_calling_point(
        cp: &RawCallingPoint,
        arrival_date: NaiveDate,
        departure_date: NaiveDate,
    ) -> Self {
        let t = &cp.timetable;
        let instant = |date: NaiveDate,
                       reference: Option<chrono::NaiveTime>,
                       time: Option<chrono::NaiveTime>| {
            time.and_then(|time| london_to_utc(date_near(reference, date, time).and_time(time)))
        };
        let working_arrival = t
            .working_arrival
            .or_else(|| with_half_minute(cp.booked_arrival, t.is_half_minute_arrival));
        let working_departure = t
            .working_departure
            .or_else(|| with_half_minute(cp.booked_departure, t.is_half_minute_departure));
        let (can_board, can_alight) = direction_or_default(cp);
        Self {
            working_minute_arrival: cp
                .booked_arrival
                .and_then(|t| london_to_utc(arrival_date.and_time(t))),
            working_minute_departure: cp
                .booked_departure
                .and_then(|t| london_to_utc(departure_date.and_time(t))),
            public_arrival: instant(arrival_date, cp.booked_arrival, t.public_arrival),
            public_departure: instant(departure_date, cp.booked_departure, t.public_departure),
            working_arrival: instant(arrival_date, cp.booked_arrival, working_arrival),
            working_departure: instant(departure_date, cp.booked_departure, working_departure),
            working_pass: instant(arrival_date, None, t.working_pass),
            can_board,
            can_alight,
            request_stop: t.request_stop.unwrap_or(false),
            passing_point: cp.booked_arrival.is_none() && cp.booked_departure.is_none(),
        }
    }
}

/// The single lookup key both sides of the TIPLOC->CRS join must agree on:
/// trimmed (via [`schedule_query::normalize_tiploc`]) and uppercased.
///
/// Both halves are load-bearing, and getting either wrong fails silently:
///
/// - **Trimming.** `trains.calling_points`'s `tiploc` is the CIF schedule
///   body's **fixed 7-character, space-padded** field, stored verbatim --
///   `schedule_query`'s `parse_calling_point` does `line[2..9].to_string()`
///   with no trim, `schedule_matching::ScheduleCallingPointDto` clones it
///   unchanged, and `schedule_query::CallingPoint::tiploc`'s own doc
///   comment says so explicitly ("Stored here exactly as decoded, still
///   padded; see `normalize_tiploc` for trimming it at query time, not
///   parse time"). `stanox_crs.tiploc`, by contrast, holds the **trimmed**
///   value -- `schedule-reference`'s `parse_ti_lines` does
///   `line[2..9].trim().to_string()`. So a TIPLOC shorter than 7
///   characters (`"PUTNEY "`, `"WDON   "`) never equalled its own
///   `stanox_crs` row, the stop came back with `crs: None` and therefore
///   `name: None`, and the train detail page rendered it as "Unknown
///   location". That is not a rare edge case: in a real CORPUS extract
///   roughly a third of CRS-bearing station TIPLOCs are shorter than 7
///   characters, so this silently hit about one calling point in three,
///   nationwide. Confirmed against live production data for train `L82877`
///   on 2026-09-14 (SWR's Kingston loop): of that journey's 30 stops, all
///   11 whose TIPLOC is genuinely 7 characters resolved (`WATRLMN`,
///   `RAYNSPK`, `NEWMLDN`, `NRBITON`, `HAMWICK`, `TEDNGTN`, `STRWBYH`,
///   `TWCKNHM`, `RICHMND`, `WDWTOWN`, `QTRDBAT`) and all 8 padded ones did
///   not (`"ERLFLD "` Earlsfield, `"WDON   "` Wimbledon, `"KGSTON "`
///   Kingston, `"STMGTS "` St Margarets, `"NSHEEN "` North Sheen,
///   `"MRTLKE "` Mortlake, `"BARNES "` Barnes, `"PUTNEY "` Putney) --
///   every one of them a large, obviously-real station, which is exactly
///   why the symptom read as missing reference data rather than as a
///   key-format bug.
/// - **Uppercasing.** [`queries::crs_for_tiplocs_batch`] keys its returned
///   map on the stored, `normalize_code`d (trimmed, upper-cased) TIPLOC, so
///   the Rust-side `get` has to produce the identical string.
///
/// Every other TIPLOC comparison in this codebase already normalizes
/// (`schedule_matching`'s own `crs_for_tiploc` call site,
/// `schedule_query::resolve`'s call sites, `schedule-reference`'s two) --
/// this module was the sole outlier.
///
/// **What this does NOT fix, and deliberately so.** Two further classes of
/// unresolved calling point remain, both visible in the same live journey
/// and neither one a key-format problem:
///
/// 1. **CLOSED, 2026-09-24: a real station reached via a line-group TIPLOC
///    the crosswalk does not hold.** `stanox_crs`'s primary key is `stanox`
///    (`migrations/20260901150000_stanox_crs.sql`), so that table stores at
///    most ONE TIPLOC per STANOX -- whichever one `schedule-reference`'s
///    `resolve` happened to pick as the CRS-bearing candidate. A station
///    whose STANOX covers several TIPLOCs therefore resolved for one of
///    them and silently missed for the rest. On `L82877` that was Vauxhall
///    (`VAUXHLM`, "Vauxhall Main Lines", STANOX 87214, called at twice) and
///    Clapham Junction (`CLPHMJM` main lines and `CLPHMJW` Windsor lines,
///    STANOX 87219) -- all 7 characters, so trimming could not help them.
///    Closing this needed a TIPLOC-keyed crosswalk (an ingestion and
///    reference-data-schema change, not a query fix), and this codebase's
///    own investigation found it needed no STANOX-inheritance policy at
///    all -- a naive "any TIPLOC sharing a STANOX inherits that STANOX's
///    one resolved CRS" design would indeed have wrongly handed Waterloo's
///    CRS to the junction TIPLOCs in case 2 below, but Vauxhall's and
///    Clapham Junction's siblings don't need inheritance: each TIPLOC
///    already carries its own CRS directly (its own `TI` record, or that
///    same TIPLOC's own `MSN` `A` record when `TI`'s CRS is blank), so a
///    crosswalk keyed on TIPLOC rather than STANOX resolves every one of
///    them with no tiebreaker or inheritance step required. The fix: a new
///    `tiploc_crs` table (`PRIMARY KEY (tiploc)`,
///    `crates/ds-store/migrations/20260924130000_tiploc_crs.sql`), populated by
///    a new `crates/schedule-reference::parser::resolve_tiploc_crs`
///    function that keeps EVERY TIPLOC with a resolvable CRS as its own
///    row -- no STANOX-based grouping or exclusion -- alongside the
///    existing `stanox_crs` table/`resolve` function, which are completely
///    unchanged. `queries::crs_for_tiploc`, `crs_for_tiplocs_batch`, and
///    `list_stanox_crs_for_crs` now read the UNION of both tables
///    (preferring a `tiploc_crs` row when a TIPLOC is present in both), so
///    every existing `stanox_crs`-only fixture still resolves exactly as
///    before and BOTH of Vauxhall's real TIPLOCs (`VAUXHLM`/`VAUXHLW`) and
///    BOTH of Clapham Junction's real TIPLOCs (`CLPHMJM`/`CLPHMJW`) now
///    resolve on the same journey. See
///    docs/superpowers/plans/2026-09-24-tiploc-crs-crosswalk-plan.md for
///    the full design and investigation findings, and
///    `both_of_vauxhalls_real_tiplocs_resolve_when_the_crosswalk_holds_both`/
///    `both_of_clapham_junctions_real_tiplocs_resolve_when_the_crosswalk_holds_both`
///    below for the regression tests proving it at this module's level.
/// 2. **A genuine non-station timing point.** A CIF `LI` passing record
///    carries its time in the pass field (bytes `20..24`), which
///    `schedule_query::parse_calling_point` does not decode, so such a stop
///    arrives here with no booked arrival AND no booked departure, and its
///    TIPLOC has no CRS anywhere because the location is a junction, not a
///    station. On `L82877` these are `SHCKLGJ` (Shacklegate Junction),
///    `TWCKNMJ` (Twickenham Junction), `NINELMJ` (Nine Elms Junction),
///    `WLNDNJW` and `WATRLWC`. These are correctly unresolvable; how (or
///    whether) they should appear in a passenger-facing calling-point list
///    is a product question, not a data-quality one.
pub fn tiploc_key(raw_tiploc: &str) -> String {
    schedule_query::normalize_tiploc(raw_tiploc).to_uppercase()
}

/// Whether -- and to what degree of confidence -- a stop was actually
/// called at, independent of (but computed from) `actual_arrival`/
/// `actual_departure`/`last_event_type` on [`JourneyStop`]. Exists because
/// those fields alone can no longer safely distinguish, for a genuine
/// booked calling point, "not yet reached" from "the train ran through
/// without calling" -- both now leave `actual_arrival`/`actual_departure`
/// `None` (see `overlay_movement_events`'s own doc comment on its `"PASS"`
/// arm, the fix this type is the planned follow-up to). `apply_stop_status`
/// (below) is the only place this is computed.
///
/// `Unknown` covers every stop this whole distinction does not apply to at
/// all: an `Origin`/`Terminate` call (no two-sided booked stop to begin
/// with) or an `Intermediate` entry missing a scheduled arrival or
/// departure (a CIF timing point with a blank public time, never a real
/// calling point) -- the exact same `booked_calling_point` gate
/// `overlay_movement_events`'s `"PASS"` arm already uses, so the two can
/// never disagree about which stops this applies to. Whether such a stop
/// was "reached" is still answered by `actual_arrival`/`actual_departure`
/// alone, exactly as before this type existed.
///
/// Plain `PascalCase` variant names on the wire, no `rename_all` override --
/// matching `schedule_query::CallingPointKind`'s own convention, the field
/// this one sits right next to on every `JourneyStop`
/// (`frontend/lib/types.ts`'s `JourneyStopKind` mirrors it the same way).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS, schemars::JsonSchema))]
pub enum StopStatus {
    /// Not a genuine booked calling point -- see this type's own doc
    /// comment.
    Unknown,
    /// A booked calling point, not yet reached, with no signal saying it
    /// will be skipped -- the ordinary state of every future booked stop.
    Scheduled,
    /// A booked calling point the train genuinely called at (a real
    /// ARRIVAL and/or DEPARTURE was reported here).
    Called,
    /// A booked calling point the train did NOT call at today. See
    /// `JourneyStop::skip_source` for which signal(s) say so.
    Skipped,
}

/// Which signal(s) support a [`StopStatus::Skipped`] verdict -- carried as
/// a SIBLING field on [`JourneyStop`] (`skip_source`), never nested inside
/// `StopStatus` itself. That mirrors this app's existing "surface
/// provenance as its own field, never collapse it into the primary value"
/// convention -- `EtaBadge.tsx`'s `etaSource` badge, shown alongside (never
/// instead of) the ETA it qualifies, is the precedent this follows -- so a
/// `Skipped` stop's `stop_status` always serializes as the same flat
/// string regardless of source, and a consumer that only cares "was this
/// stop skipped" never has to pattern-match a nested value to find out.
///
/// The two sources are not equally trustworthy, and this type exists so
/// that difference is never silently flattened away:
///
/// - `Darwin` is Darwin/LDBWS's own explicit per-calling-point
///   `isCancelled` flag for this specific service
///   (`common::StationDeparture.skipped_stations`) -- the operator's own
///   timetable system stating outright that this call will not happen
///   today. Treated as authoritative.
/// - `Trust` is inferred purely from a reported TRUST `PASS` event at a
///   booked stop -- real running data, but an INFERENCE about what a
///   `PASS` message means for a public calling point, not a first-party
///   "this call was withdrawn" signal (see
///   docs/superpowers/specs/2026-09-04-option-b-live-consumer-design.md's
///   still-open PASS-mapping caveat). A consumer must word this more
///   softly than the `Darwin` case.
/// - `Both` is the two signals independently agreeing -- as confident as
///   `Darwin` alone, just worth surfacing that TRUST's own running data
///   corroborates it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS, schemars::JsonSchema))]
pub enum SkipSource {
    Darwin,
    Trust,
    Both,
}

/// `JourneyStop.platformStatus`: what the stop's `platform` means for a
/// passenger. Serialized lowercase (`"active"`, `"cancelled"`); `null` when
/// there is no platform.
///
/// A string enum rather than a `platformCancelled` boolean so that further
/// states (e.g. "provisional" before Darwin confirms an allocation) can be
/// added without another field; clients should render an unknown value as
/// `active`. "Changed" is deliberately not a state: `platformChanged` is
/// orthogonal (a cancelled call can also have changed platform) and is
/// already served.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PlatformStatus {
    /// The train is expected to call at this platform.
    Active,
    /// Darwin's board lists this train as cancelled at this stop: this is
    /// the platform it was allocated, but it is no longer calling there.
    /// Served (and shown struck through) rather than hidden, so a passenger
    /// waiting on that platform can see that it is their train that is gone.
    Cancelled,
}

/// `JourneyStop.platformBasis` (DS-127): what the stop's `displayPlatform`
/// rests on. Serialized lowercase; `null` when there is no platform at
/// all. Clients must treat an unknown value as `board`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PlatformBasis {
    /// The timetable's (CIF) booked platform only: nothing live has shown
    /// it yet, so it is provisional ("booked, not confirmed").
    Booked,
    /// A live departure board shows it (`platform`). Boards show the
    /// booked platform until it changes, so this is not a confirmation.
    Board,
    /// Tracking data ties the train (or the unit that will form it) to
    /// this platform (DS-180): see [`PlatformEvidence`] for what counts.
    /// The Darwin Push Port's `conf` flag is one such source (DS-152).
    Confirmed,
}

/// Why a stop's platform is [`PlatformBasis::Confirmed`] (DS-180). Not
/// served: the wire only says `confirmed`. A new source (Darwin's
/// platform confirmation, DS-152) adds a variant and sets
/// `JourneyStop::platform_evidence` before `apply_platform_basis` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformEvidenceSource {
    /// This train's own automatic (train describer berth) TRUST arrival or
    /// departure at this call reported the platform.
    TrainReport,
    /// Origin only, before departure: the train that forms this one (its
    /// previous working) arrived at this platform, automatically reported,
    /// and has not moved since.
    PreviousWorkingArrival,
    /// The Darwin Push Port marks this call's platform confirmed (`conf`,
    /// DS-152): the operator confirmed it, and it is not suppressed from
    /// public display.
    DarwinConfirmed,
}

/// A platform tracking data ties to this stop, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformEvidence {
    /// Normalized (trimmed, upper case), as TRUST reported it.
    pub platform: String,
    pub source: PlatformEvidenceSource,
}

/// One calling point of a train's journey, booked schedule merged with the
/// latest reported live data for that location -- see this module's own
/// doc comment and the design doc §2/§3.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "a wire type: each flag is its own field on the wire"
)]
pub struct JourneyStop {
    pub crs: Option<String>,
    /// The stop's display name: the station's name for a station, else the
    /// `tiploc_locations` (or CORPUS) name -- `Heathrow Terminal 3 (bus
    /// stop)`, `Marylebone 10 Signal`. `None` only for a TIPLOC no source
    /// knows.
    pub name: Option<String>,
    /// What kind of place this is (`station`, `bus_stop`, `ferry_terminal`,
    /// `junction`, `siding`, `passing_point`, `other`); `station` whenever
    /// `crs` is set, `None` when nothing is known.
    pub location_type: Option<common::location_naming::LocationType>,
    /// For a bus stop or ferry terminal, the station it belongs to (a
    /// `stations` CRS), to link to instead of a page of its own.
    pub parent_crs: Option<String>,
    pub tiploc: Option<String>,
    // `schedule_query::CallingPointKind`, which has no `TS` of its own.
    #[cfg_attr(
        feature = "ts",
        ts(type = "\"Origin\" | \"Intermediate\" | \"Terminate\" | null"),
        schemars(with = "Option<CallingPointKindSchema>")
    )]
    pub kind: Option<schedule_query::CallingPointKind>,
    pub actual_arrival: Option<DateTime<Utc>>,
    pub actual_departure: Option<DateTime<Utc>>,
    /// `true` exactly when `actual_arrival` was set from a TRUST movement
    /// report (a PASS's time included); `false` when it is `None`. Always
    /// present: `false` means "no recorded actual", never "on time" and
    /// never "estimated" (`estimated_arrival` is the estimate). `false` on a
    /// freshly-built stop, until the movement overlay sets it (DS-638).
    pub actual_arrival_is_actual: bool,
    /// As `actual_arrival_is_actual`, for `actual_departure`.
    pub actual_departure_is_actual: bool,
    /// The working time to the minute (`timetable.working_minute_arrival`)
    /// plus the train's current overall delay, filled in by
    /// `apply_delay_estimates` (below) ONLY while `actual_arrival` is still
    /// `None` -- i.e. only for a stop live movement data hasn't reported an
    /// actual arrival for yet. Always `None` on a freshly-built stop, same
    /// as `actual_arrival`/`actual_departure` above, until that pass runs.
    pub estimated_arrival: Option<DateTime<Utc>>,
    /// See `estimated_arrival`'s own doc comment -- same contract, gated on
    /// `actual_departure` instead.
    pub estimated_departure: Option<DateTime<Utc>>,
    /// Where `estimated_arrival`/`estimated_departure` came from when it is
    /// not the train's own TRUST delay: `"previous-working"` when they are a
    /// predicted late start from the incoming train (DS-127). `None` for
    /// the existing estimate (and for a stop with none).
    #[cfg_attr(feature = "ts", ts(type = "\"previous-working\" | null"))]
    pub estimate_source: Option<&'static str>,
    pub last_event_type: Option<String>,
    pub variation_status: Option<String>,
    /// How late the train was at this stop, in whole minutes (negative is
    /// early), measured against the PUBLIC timetable on the side the stop's
    /// latest TRUST report was for (an arrival against the public arrival,
    /// a departure against the public departure). `delay_basis` says which
    /// public time was used, or that none was known and the working
    /// timetable was used instead; see `common::public_delay` (design doc
    /// §9 decision 2, §11). `None` until the train reports here.
    ///
    /// See `apply_stop_status`'s own doc comment for the one exception:
    /// cleared to `None` for a [`StopStatus::Skipped`] stop even when a
    /// TRUST `PASS` event supplied a value here first.
    pub delay_minutes: Option<i32>,
    /// The baseline `delay_minutes` was measured against: `public` (TRUST's
    /// own public time), `publicSchedule` (the CIF public time, when TRUST
    /// sent none, e.g. a movement matched from the backlog) or `working`
    /// (no public time in that direction: a pass, or the departure of a
    /// set-down-only stop). `None` exactly when `delay_minutes` is.
    pub delay_basis: Option<common::public_delay::DelayBasis>,
    /// See [`StopStatus`]'s own doc comment. Computed by `apply_stop_status`,
    /// after the live movement overlay -- always `StopStatus::Unknown` on a
    /// freshly-built stop, same "None/default until the relevant pass runs"
    /// contract every other computed field on this struct already has.
    pub stop_status: StopStatus,
    /// `Some` only when `stop_status` is [`StopStatus::Skipped`] -- see
    /// [`SkipSource`]'s own doc comment for why this lives here rather than
    /// nested inside `stop_status` itself.
    pub skip_source: Option<SkipSource>,
    /// The CURRENT (live/expected) Darwin platform for this stop, from two
    /// sources: the origin's pin-time snapshot (`apply_origin_platform`)
    /// and, for ANY departing calling point whose station `poller-ldbws`
    /// samples, this train's row on that station's current departure board
    /// (`stop_board::apply_station_sample_board`, the same unique match as
    /// `board`, which wins when its row has a platform; a cancelled row's
    /// platform is served with `platform_status` `Cancelled`).
    /// Darwin/LDBWS's board only ever reports a station's OWN platform
    /// for a service departing FROM it
    /// (`poller-ldbws/src/schema.rs`'s `RdmCallingPoint` carries no
    /// platform field at all), so a terminating stop, a stop at an
    /// unsampled station, a stop whose board row is ambiguous or more than
    /// 10 minutes old, or a service that has already left a station's
    /// board is `None` -- exactly "not known", never a fabricated value and
    /// never another train's platform.
    pub platform: Option<String>,
    /// The EARLIEST Darwin platform observed for this stop, reconstructing
    /// "planned" the same way `common::StationDeparture.planned_platform`
    /// does -- see that field's own doc comment. NOT the CIF timetable's
    /// booked platform. `None` under the same conditions as `platform`
    /// above.
    pub planned_platform: Option<String>,
    /// Whether the live `platform` differs from the one the stop was meant
    /// to use. Since DS-127 the comparison is against the timetable's
    /// `booked_platform` whenever both are known (catching a change made
    /// before the poller first saw the row, and surviving poller
    /// restarts), ignoring case, spaces and a sub-platform letter on one
    /// side only ("4" against "4A"). Without a booked platform it falls
    /// back to `platform` against `planned_platform` (the first platform
    /// the poller saw). Always `false` for a stop with no live platform.
    pub platform_changed: bool,
    /// Whether the train still calls at `platform`: `Some` exactly when
    /// `platform` is, `None` otherwise. See [`PlatformStatus`].
    pub platform_status: Option<PlatformStatus>,
    /// The TIMETABLED platform from the CIF schedule itself
    /// (`schedule_query::CallingPoint::platform`: `LO`/`LT` `19..22`, `LI`
    /// `33..36`), independent of any Darwin data -- known for every calling
    /// point whose CIF record carries one, including stops at stations
    /// `poller-ldbws` never samples and the terminating stop. Deliberately a
    /// SEPARATE field from `planned_platform` (Darwin's earliest-observed
    /// reconstruction) and never folded into `platform_changed`: the two
    /// "planned" notions come from different systems, and a CIF platform
    /// can legitimately differ in form from Darwin's (e.g. a sub-platform
    /// suffix), so comparing them would risk a false "platform changed".
    /// `None` when the CIF field is blank, or the schedule row predates this
    /// field -- "not known", never guessed. Since DS-127 it is what
    /// `platform_changed` compares against when both are known.
    pub booked_platform: Option<String>,
    /// What `display_platform` rests on (DS-127): `confirmed` when
    /// `platform_evidence` is set (DS-180, or Darwin's confirmation, DS-152; `platform` is then that
    /// platform), else `board` when a live board shows `platform`, `booked`
    /// when only `booked_platform` is known (show it as provisional),
    /// `None` when none is. Set by
    /// `api::data::journey::apply_platform_basis`.
    pub platform_basis: Option<PlatformBasis>,
    /// Darwin's Push Port has a platform for this stop but suppresses it
    /// from public display (`platsup`, or a station CIS's `cisPlatsup`;
    /// DS-152). That platform is not served: `platform` stays as any board
    /// shows it (boards hide it too), and `displayPlatform` falls back to
    /// the booked one. So "hidden" and "not allocated" differ: `true` here
    /// means a platform exists but is not yet public.
    pub platform_suppressed: bool,
    /// The platform to show (DS-127): the live `platform` when known, else
    /// `booked_platform`. A server-side convenience so every client applies
    /// the same precedence; `platform` and `booked_platform` keep their
    /// meanings.
    pub display_platform: Option<String>,
    /// The platform tracking data confirms for this stop, if any (DS-180).
    /// Internal, never serialized: `apply_platform_basis` turns it into
    /// `platform`, `platform_changed` and `platform_basis: confirmed`. Set
    /// by `api::data::platform_confirmation`, and from the Darwin Push
    /// Port's confirmed flag by `api::data::pushport_platform` (DS-152).
    #[serde(skip)]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub platform_evidence: Option<PlatformEvidence>,
    /// LDBWS-style live status of this stop (`OnTime`, `Late`, `Cancelled`,
    /// `NoReport`, `Arrived`, `Departed`, `Scheduled`), served as `status`.
    /// See `data::stop_live_status` for the mapping. Computed last, by the
    /// train-detail routes once the train's own status is known, so it is
    /// `None` on a freshly built stop.
    #[serde(rename = "status")]
    pub live_status: Option<crate::trains::stop_live_status::LiveStopStatus>,
    /// How many minutes late this stop is expected to be; `Some` only when
    /// `live_status` is `Late`.
    pub late_minutes: Option<i32>,
    /// Whether this call is in a cancelled part of the train's run (DS-181):
    /// the train is cancelled, terminated short before it, starts after it,
    /// or is cancelled between two stations around it. Set with
    /// `live_status` by the train-detail routes from the train's
    /// `cancellation` (`api::data::cancellation`); `false` on a freshly built
    /// stop. A skipped call (`stop_status` `Skipped`) is not counted here.
    pub cancelled: bool,
    /// This train's row on the stop's current LDBWS departure board
    /// (Darwin's `delayReason`/`cancelReason`/`isCancelled`/`etd`), or
    /// `None` when there is no unique fresh match. Set by
    /// `stop_board::apply_station_sample_board`; see that module's doc for
    /// the matching rules and when it is null. Serialized as `null`, never
    /// omitted.
    pub board: Option<StopBoard>,
    /// Scheduled (public, else working), public and exact working times,
    /// and direction -- see [`StopTimetable`]. Flattened: its fields sit
    /// directly on the stop.
    #[serde(flatten)]
    pub timetable: StopTimetable,
}

impl JourneyStop {
    pub fn from_calling_point(
        cp: &RawCallingPoint,
        crs: Option<String>,
        service_date: NaiveDate,
    ) -> Self {
        // `day_offset` calendar days past `service_date` -- see
        // `RawCallingPoint::day_offset`'s own doc comment for why this
        // can't just be `service_date` unconditionally: a real overnight
        // service's post-midnight calling points are really the NEXT
        // calendar day.
        let calling_point_date = service_date + Duration::days(i64::from(cp.day_offset));
        // The departure's own day: a stop that dwells across midnight
        // (arrive 23:55, depart 00:02) departs the day after its stored
        // `day_offset`, which is its arrival's (R-043).
        let departure_date = service_date
            + Duration::days(i64::from(schedule_query::records::departure_day_offset(
                cp.booked_arrival.map(Into::into),
                cp.booked_departure.map(Into::into),
                cp.day_offset,
            )));
        Self {
            crs,
            name: None, // filled in by a batch station-name pass in `build_journey_stops`
            // Both filled in by `apply_locations`, after the name pass.
            location_type: None,
            parent_crs: None,
            // Normalized, not the raw padded field: `JourneyStop` is a wire
            // type (`frontend/lib/types.ts`'s `JourneyStop.tiploc`), and
            // emitting `"PUTNEY "` where every other TIPLOC-shaped value
            // this API serves is bare would just re-export the padding trap
            // `tiploc_key` exists to close. The raw, padded form stays
            // available verbatim on the separate `callingPoints` relay
            // (`render.rs`), which is documented as a pass-through of
            // exactly what was stored.
            tiploc: Some(tiploc_key(&cp.tiploc)),
            kind: Some(cp.kind),
            actual_arrival: None,
            actual_departure: None,
            actual_arrival_is_actual: false,
            actual_departure_is_actual: false,
            estimated_arrival: None,
            estimated_departure: None,
            estimate_source: None,
            last_event_type: None,
            variation_status: None,
            delay_minutes: None,
            delay_basis: None,
            // Overwritten by `apply_stop_status`, later in
            // `build_journey_stops` -- see that field's own doc comment.
            stop_status: StopStatus::Unknown,
            skip_source: None,
            // Overwritten for the origin stop by `apply_origin_platform`,
            // later in `build_journey_stops` -- see that function's own
            // doc comment.
            platform: None,
            planned_platform: None,
            platform_changed: false,
            platform_status: None,
            booked_platform: cp.platform.clone(),
            // Both set by `apply_platform_basis`, after the board overlay.
            platform_basis: None,
            platform_suppressed: false,
            display_platform: None,
            platform_evidence: None,
            live_status: None,
            late_minutes: None,
            cancelled: false,
            board: None,
            timetable: StopTimetable::from_calling_point(cp, calling_point_date, departure_date),
        }
    }
}

/// `journeyStops[].board`. See the module doc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StopBoard {
    /// Darwin's passenger delay text, verbatim.
    pub delay_reason: Option<String>,
    /// Darwin's passenger cancellation text, verbatim.
    pub cancel_reason: Option<String>,
    /// The whole service is cancelled at this station.
    pub is_cancelled: bool,
    /// `etd - std` in minutes (0 for early), when `etd` is a time or
    /// "On time"; `null` when it is a status word ("Delayed",
    /// "Cancelled"), so an unknown delay never reads as on time.
    pub delay_minutes: Option<i32>,
    /// LDBWS `etd`, verbatim: `"HH:MM"` (London local), `"On time"`,
    /// `"Delayed"` or `"Cancelled"`.
    pub estimated: String,
    /// When the board was polled (`station_samples.polled_at`).
    pub observed_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiploc_key_trims_the_fixed_seven_char_schedule_body_padding() {
        // The real shape `schedule_query::parse_calling_point` produces and
        // `ScheduleCallingPointDto` stores verbatim, for a TIPLOC shorter
        // than the fixed 7-character field.
        assert_eq!(tiploc_key("PUTNEY "), "PUTNEY");
        assert_eq!(tiploc_key("WDON   "), "WDON");
        assert_eq!(tiploc_key("BARNES "), "BARNES");
    }

    #[test]
    fn tiploc_key_is_unchanged_for_an_exactly_seven_char_tiploc() {
        // The case that masked the bug in casual testing: a TIPLOC that
        // happens to be exactly 7 characters needs no padding, so it
        // resolved correctly even before this fix.
        assert_eq!(tiploc_key("WATRLMN"), "WATRLMN");
        assert_eq!(tiploc_key("RAYNSPK"), "RAYNSPK");
    }

    #[test]
    fn tiploc_key_uppercases_so_it_matches_the_sql_sides_upper_trim() {
        assert_eq!(tiploc_key("putney "), "PUTNEY");
    }
}
