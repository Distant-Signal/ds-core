use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, NaiveDate, Utc};
use glob::glob;
use serde::{Deserialize, Serialize};
use serde_inline_default::serde_inline_default;
use serde_repr::{Deserialize_repr, Serialize_repr};

pub mod config;
pub mod corpus_inference;
pub mod darwin;
pub mod full_coverage_window;
#[cfg(feature = "http")]
pub mod gcp_external_account;
#[cfg(feature = "redis")]
pub mod incident_text_changed;
pub mod incident_validity;
#[cfg(feature = "http")]
pub mod ingest;
pub mod island_of_ireland;
pub mod local_time;
pub mod location_naming;
pub mod matcher;
pub mod pass_through;
#[cfg(feature = "http")]
pub mod poller_loop;
pub mod public_delay;
pub mod rail_day;
pub mod schedule_delivery;
pub mod segments;
pub mod station_resolver;
pub mod supplementary_links;
pub mod test_paths;
pub mod text_hash;
pub mod tfl_routes;
pub mod tfl_stops;
pub mod tiploc_parents;
pub mod transit;
pub mod trust_feed;
pub mod trust_timestamp;
#[cfg(feature = "ts")]
pub mod ts_values;
pub mod zone;

pub use ds_time as time;
pub use full_coverage_window::{
    FullCoverageWindowCounts, FullCoverageWindowKind, FullCoverageWindowStatsRow,
};

/// Status severity scale. Mirrors `TfL`'s `statusSeverity` codes 0–14 where the
/// meanings carry over, with NR-specific extensions above 14. Lower is worse,
/// except 0 (Special Service) and 10 (Good Service) which are canonical "fine"
/// states. Sort ascending for disrupted-lines-first UI ordering.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize_repr, Deserialize_repr,
)]
#[repr(u8)]
pub enum Severity {
    SpecialService = 0,
    Closed = 1,
    Suspended = 2,
    PartSuspended = 3,
    PlannedClosure = 4,
    PartClosure = 5,
    SevereDelays = 6,
    ReducedService = 7,
    /// Rail replacement bus service.
    BusService = 8,
    MinorDelays = 9,
    GoodService = 10,
    PartClosed = 11,
    ExitOnly = 12,
    NoStepFree = 13,
    ChangeOfFrequency = 14,
    /// Post-incident catch-up (NR extension).
    Recovering = 20,
    /// Services running on an alternative route (NR extension).
    Diverted = 21,
    /// `TfL` code 20. The line is shut for the night (or has not started for
    /// the day) — the ordinary overnight state of the Underground, not a
    /// fault. Deliberately NOT discriminant 20: that is already the NR
    /// extension `Recovering`, and renumbering would change the meaning of
    /// every `statusSeverity` already stored in `line_status.statuses` and
    /// rendered by `frontend/lib/severity.ts`.
    ServiceClosed = 22,
    /// `TfL` code 16. Unlike `ServiceClosed`, this is a service that should
    /// be running and is not.
    NotRunning = 23,
    /// `TfL` code 17.
    IssuesReported = 24,
    /// `TfL` code 18. `TfL`'s own "everything is fine" wording for modes that
    /// don't use `Good Service`.
    NoIssues = 25,
    /// `TfL` code 19, and this crate's landing place for any future `TfL` code
    /// it has never heard of (see `severity_from_tfl_code`).
    Information = 26,
    /// A transit line with no current line-scoped situation (transit spec
    /// §10.2, open question Q1). Not "Good Service": DS cannot observe a
    /// tram network's service, only that nothing was published. Grouped
    /// "good" with `GoodService` and `NoIssues`.
    NoReportedDisruption = 27,
}

impl Severity {
    pub fn description(self) -> &'static str {
        match self {
            Self::SpecialService => "Special Service",
            Self::Closed => "Closed",
            Self::Suspended => "Suspended",
            Self::PartSuspended => "Part Suspended",
            Self::PlannedClosure => "Planned Closure",
            Self::PartClosure => "Part Closure",
            Self::SevereDelays => "Severe Delays",
            Self::ReducedService => "Reduced Service",
            Self::BusService => "Rail Replacement",
            Self::MinorDelays => "Minor Delays",
            Self::GoodService => "Good Service",
            Self::PartClosed => "Part Closed",
            Self::ExitOnly => "Exit Only",
            Self::NoStepFree => "No Step Free Access",
            Self::ChangeOfFrequency => "Change of Frequency",
            Self::Recovering => "Recovering",
            Self::Diverted => "Diverted",
            Self::ServiceClosed => "Service Closed",
            Self::NotRunning => "Not Running",
            Self::IssuesReported => "Issues Reported",
            Self::NoIssues => "No Issues",
            Self::Information => "Information",
            Self::NoReportedDisruption => "No Reported Disruption",
        }
    }
}

/// True severity rank for a `Severity`. **Higher is worse**, the opposite
/// direction from the discriminant.
///
/// `Severity`'s derived `Ord` sorts by declaration order / discriminant
/// value, and `TfL`'s `statusSeverity` codes are **not** monotonic with actual
/// severity: `Diverted = 21` and `PartClosed = 11` are numerically high (so
/// they compare as "mild") but are genuinely severe, while `GoodService = 10`
/// sits in the middle of the numeric range. Anywhere the real question is
/// "which of these is worse", rank through this function rather than
/// comparing discriminants.
///
/// The groups are the exact mirror of `frontend/lib/severity.ts`'s
/// `SEVERITY_TABLE` + `GROUP_RANK` (good=0, informational=1, planned=2,
/// mild=3, severe=4), so the two ends of the stack agree on ordering. The
/// `match` is exhaustive on purpose: a new `Severity` variant must not
/// silently acquire a default rank.
pub fn severity_rank(severity: Severity) -> u8 {
    match severity {
        Severity::GoodService | Severity::NoIssues | Severity::NoReportedDisruption => 0,
        Severity::SpecialService
        | Severity::ExitOnly
        | Severity::NoStepFree
        | Severity::ServiceClosed
        | Severity::Information => 1,
        Severity::PlannedClosure | Severity::PartClosure => 2,
        Severity::ReducedService
        | Severity::MinorDelays
        | Severity::ChangeOfFrequency
        | Severity::Recovering
        | Severity::IssuesReported => 3,
        Severity::Closed
        | Severity::Suspended
        | Severity::PartSuspended
        | Severity::SevereDelays
        | Severity::BusService
        | Severity::PartClosed
        | Severity::Diverted
        | Severity::NotRunning => 4,
    }
}

#[cfg(test)]
mod severity_rank_tests {
    use super::*;

    #[test]
    fn rank_matches_the_frontends_group_table() {
        // One assertion per row of frontend/lib/severity.ts's SEVERITY_TABLE,
        // in its numeric order, so drift between the two is a test failure
        // rather than a silently divergent passenger-facing ordering.
        for (severity, expected) in [
            (Severity::SpecialService, 1),
            (Severity::Closed, 4),
            (Severity::Suspended, 4),
            (Severity::PartSuspended, 4),
            (Severity::PlannedClosure, 2),
            (Severity::PartClosure, 2),
            (Severity::SevereDelays, 4),
            (Severity::ReducedService, 3),
            (Severity::BusService, 4),
            (Severity::MinorDelays, 3),
            (Severity::GoodService, 0),
            (Severity::PartClosed, 4),
            (Severity::ExitOnly, 1),
            (Severity::NoStepFree, 1),
            (Severity::ChangeOfFrequency, 3),
            (Severity::Recovering, 3),
            (Severity::Diverted, 4),
            (Severity::ServiceClosed, 1),
            (Severity::NotRunning, 4),
            (Severity::IssuesReported, 3),
            (Severity::NoIssues, 0),
            (Severity::Information, 1),
            (Severity::NoReportedDisruption, 0),
        ] {
            assert_eq!(severity_rank(severity), expected, "{severity:?}");
        }
    }

    #[test]
    fn rank_disagrees_with_the_discriminant_where_the_codes_are_non_monotonic() {
        // The whole reason this function exists. By discriminant, Diverted
        // (21) and PartClosed (11) sort as milder than MinorDelays (9); by
        // rank they are correctly more severe.
        assert!(Severity::Diverted > Severity::MinorDelays);
        assert!(Severity::PartClosed > Severity::MinorDelays);
        assert!(severity_rank(Severity::Diverted) > severity_rank(Severity::MinorDelays));
        assert!(severity_rank(Severity::PartClosed) > severity_rank(Severity::MinorDelays));
        // GoodService is the mildest thing there is despite sitting mid-range.
        assert_eq!(severity_rank(Severity::GoodService), 0);
    }
}

/// Maps a `TfL` Unified API `statusSeverity` code to this app's `Severity`.
///
/// Codes 0–14 are the same scale in both systems (ours was modelled on
/// `TfL`'s). 15–20 are not: `TfL` 15 is its own `Diverted` where ours is 21,
/// and `TfL` 20 is `Service Closed` where our 20 is the NR extension
/// `Recovering` — so a raw numeric passthrough would have mislabelled the
/// ordinary overnight closure of every Underground line as "Recovering".
///
/// `None` means `TfL` has published a code this table has never seen. Callers
/// must not drop the status (a line with no statuses renders as Good
/// Service) and must not guess a severity: `crates/poller-tfl` records it
/// as `Severity::Information` and carries `TfL`'s own description through in
/// the reason text.
pub fn severity_from_tfl_code(code: u8) -> Option<Severity> {
    Some(match code {
        0 => Severity::SpecialService,
        1 => Severity::Closed,
        2 => Severity::Suspended,
        3 => Severity::PartSuspended,
        4 => Severity::PlannedClosure,
        5 => Severity::PartClosure,
        6 => Severity::SevereDelays,
        7 => Severity::ReducedService,
        8 => Severity::BusService,
        9 => Severity::MinorDelays,
        10 => Severity::GoodService,
        11 => Severity::PartClosed,
        12 => Severity::ExitOnly,
        13 => Severity::NoStepFree,
        14 => Severity::ChangeOfFrequency,
        15 => Severity::Diverted,
        16 => Severity::NotRunning,
        17 => Severity::IssuesReported,
        18 => Severity::NoIssues,
        19 => Severity::Information,
        20 => Severity::ServiceClosed,
        _ => return None,
    })
}

/// The `operators` entry every TfL-sourced line carries. `TfL` has no
/// per-line ATOC-style operator code the way National Rail does — tube,
/// DLR, Overground, Elizabeth line and tram are all "`TfL`" — so this is a
/// constant rather than anything derived from the feed.
pub const TFL_OPERATOR: &str = "TfL";

/// How far apart a scheduled departure and a candidate departure (a live
/// TRUST Movement, or a CIF-booked calling point) can be and still be
/// considered the same real-world service. Shared by
/// `trust_consumer::matching::resolve_origin_departure` (live TRUST
/// Movement matching) and `api`'s `schedule_matching::attempt_schedule_match`
/// (CIF schedule matching) -- hoisted here, rather than duplicated with a
/// cross-reference comment, per Decision 3 step 3 of
/// docs/superpowers/specs/2026-09-05-schedule-first-train-tracking-design.md,
/// so the two matching paths can never silently drift onto different
/// tolerance values. The VALUE (20 minutes) is unchanged from
/// `trust-consumer`'s original constant -- this is a hoist, not a
/// behavior change.
pub const MATCH_TOLERANCE: chrono::Duration = chrono::Duration::minutes(20);

/// Prefix on every `TfL` line id. `line_status.line_id` is a primary key and
/// `TfL`'s tube line id is `northern`, which is also the id in
/// `lines/northern.toml`; without this prefix the two railways would fight
/// over one row. Applied once, in `crates/poller-tfl`.
pub const TFL_LINE_ID_PREFIX: &str = "tfl-";

/// Maps a `TfL` line id (already `TFL_LINE_ID_PREFIX`-namespaced) to the NR
/// catalogue line id covering the same railway, for the small set of lines
/// where a TfL-sourced `line_status` row and an NR/Darwin-sourced one exist
/// independently for what is, to a passenger, one railway. See
/// `docs/superpowers/specs/2026-08-22-tfl-service-metrics-v2-design.md`
/// Areas 1 and 2. Elizabeth line is Area 1; the six London Overground lines
/// (Area 2) were added once `lines/overground-*.toml` existed for them --
/// their `TfL` `id`s (`liberty`, `lioness`, `mildmay`, `suffragette`,
/// `weaver`, `windrush`) were verified against a live
/// `GET /Line/Mode/overground/Status` call rather than guessed.
/// `nr_line_id_for_tfl`/`tfl_line_id_for_nr` are written generically over
/// this table so extending it needs no code change beyond a new row.
pub const TFL_TO_NR_LINE_ID: &[(&str, &str)] = &[
    ("tfl-elizabeth", "elizabeth-line"),
    ("tfl-liberty", "overground-liberty"),
    ("tfl-lioness", "overground-lioness"),
    ("tfl-mildmay", "overground-mildmay"),
    ("tfl-suffragette", "overground-suffragette"),
    ("tfl-weaver", "overground-weaver"),
    ("tfl-windrush", "overground-windrush"),
];

/// The NR catalogue line id a `TfL` line's status should be merged into for
/// display, or `None` if this `TfL` line has no NR counterpart (true for
/// every `TfL` line except the ones in `TFL_TO_NR_LINE_ID`).
pub fn nr_line_id_for_tfl(tfl_line_id: &str) -> Option<&'static str> {
    TFL_TO_NR_LINE_ID
        .iter()
        .find(|(tfl, _)| *tfl == tfl_line_id)
        .map(|(_, nr)| *nr)
}

/// The `TfL` line id whose status should be overlaid onto this NR catalogue
/// line id's detail view, or `None` if this NR line has no `TfL` counterpart.
pub fn tfl_line_id_for_nr(nr_line_id: &str) -> Option<&'static str> {
    TFL_TO_NR_LINE_ID
        .iter()
        .find(|(_, nr)| *nr == nr_line_id)
        .map(|(tfl, _)| *tfl)
}

// --- dataclasses.rs ---

/// How confident are we in this status?
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum DataQuality {
    #[default]
    Knowledgebase,
    LdbwsInferred,
    /// Set by the full-coverage TRUST-vs-schedule consumer path ("Option B"
    /// — see
    /// `docs/superpowers/specs/2026-08-29-trust-schedule-delay-inference-design.md`
    /// and
    /// `docs/superpowers/specs/2026-09-03-full-coverage-metrics-transition-design.md`).
    ///
    /// This is LIVE, and this comment used to say the opposite ("**Not
    /// constructed anywhere in this codebase today**"). `crates/full-coverage-consumer`
    /// shipped, and `lines/tfw-conwy-valley.toml` set
    /// `full_coverage_enabled = true` on 2026-09-21, so
    /// `aggregator::aggregation::merge_full_coverage_stats` really does
    /// construct this for a catalogued line every cycle.
    ///
    /// It follows the same narrow rule `LdbwsInferred` already does: set only
    /// when a full-coverage status determines a line's severity with no
    /// active Knowledgebase incident present, never when full-coverage data
    /// merely escalates an incident-derived status's severity (which keeps
    /// its original `Knowledgebase`/`Planned` provenance, mirroring
    /// `escalate_from_sample_stats`'s existing behavior for LDBWS).
    TrustInferred,
    Planned,
    /// Published by `TfL` as line status, not inferred by this app from
    /// incidents or departure boards. The most authoritative quality there
    /// is for a `TfL` line, and deliberately not folded into
    /// `Knowledgebase` — that name means the National Rail RDM
    /// Knowledgebase feed specifically.
    Tfl,
    /// Derived from a transit network's published situations (SIRI-SX,
    /// transit spec §10.3), so a reader can tell it from a sampled status.
    Transit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidityPeriod {
    pub from_date: DateTime<Utc>,
    pub to_date: Option<DateTime<Utc>>,
    pub is_now: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AffectedRoute {
    pub from_crs: String,
    pub to_crs: String,
}

/// Fallback for a `Disruption` row written before `category` was added to
/// the schema. `line_status_history` stores this struct as JSONB and is
/// read back by `crates/api/src/data/queries.rs`'s
/// `line_status_history_for_range` -- a historical row predating this field
/// must still deserialize rather than 500ing the history endpoint, the same
/// backward-compatibility contract `impact_type` and `source` already
/// follow on this struct. `"Unknown"` is deliberately not one of the real
/// category values (`"RealTime"` | `"PlannedWork"` | `"Information"`) so it
/// reads unambiguously as "predates this field" rather than as a guessed
/// real category.
fn unknown_disruption_category_default() -> String {
    "Unknown".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Disruption {
    /// `"RealTime"` | `"PlannedWork"` | `"Information"`, or `"Unknown"` for
    /// a historical row written before this field existed -- see
    /// `unknown_disruption_category_default`.
    #[serde(default = "unknown_disruption_category_default")]
    pub category: String,
    pub description: String,
    #[serde(default)]
    pub affected_stops: Vec<String>,
    #[serde(default)]
    pub affected_routes: Vec<AffectedRoute>,
    /// e.g. `"knowledgebase-incident-12345"`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// `rail_replacement_bus` | `no_scheduled_service` | `diversion` | `null`
    /// -- the currently-governing period's `impact_type`, per
    /// `aggregator::governing_impact_type`. `None` for a disruption with no
    /// currently-Active period stating one of these facts (the overwhelming
    /// majority), and unconditionally `None` for a `TfL`- or LDBWS-derived
    /// disruption, which never runs the enricher's extraction pipeline at
    /// all. `#[serde(default, ...)]` matches `source`'s own attribute --
    /// load-bearing for deserializing `line_status_history` rows written
    /// before this field existed (see `crates/api/src/data/queries.rs`'s
    /// `line_status_history_for_range`, which reads this struct back from
    /// stored JSONB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact_type: Option<String>,
}

/// One status entry on a line. A line may have several simultaneously.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineStatus {
    pub severity: Severity,
    pub reason: String,
    pub validity: ValidityPeriod,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disruption: Option<Disruption>,
    #[serde(default)]
    pub data_quality: DataQuality,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_stats: Option<SampleStats>,
    #[serde(default = "SampleAvailability::no_coverage_default")]
    pub sample_availability: SampleAvailability,
    /// Full-coverage analog of `sample_stats` -- see `FullCoverageAvailability`'s
    /// own doc comment and
    /// docs/superpowers/specs/2026-09-03-full-coverage-metrics-transition-design.md
    /// Decision 1. Set by `aggregator::aggregation::merge_full_coverage_stats`
    /// for a full-coverage-enabled line (see
    /// `LineDefinition::full_coverage_enabled`) once `full-coverage-consumer`
    /// has stats for it; `None` otherwise. Additive, not a replacement for
    /// `sample_stats` -- see that design doc's Decision 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_coverage_stats: Option<SampleStats>,
    #[serde(default = "FullCoverageAvailability::not_enabled_default")]
    pub full_coverage_availability: FullCoverageAvailability,
}

/// A disruption announced for a line that has not started yet (2026-10-06
/// user decision 10): an unplanned incident's high-confidence, ongoing
/// period that starts in the future -- industrial action, or any dated
/// period starting within two weeks. A note beside the line's status,
/// never part of its severity. Written by the aggregator to
/// `line_status.upcoming`, rendered by the api as `upcoming`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpcomingDisruption {
    /// When the period starts.
    pub from: DateTime<Utc>,
    /// When it ends (exclusive), if stated.
    pub to: Option<DateTime<Utc>>,
    /// The incident's summary, as published.
    pub summary: String,
    pub incident_id: String,
}

/// Top-level object returned by the API for one line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineStatusReport {
    pub id: String,
    pub name: String,
    pub mode_name: String,
    pub operators: Vec<String>,
    pub statuses: Vec<LineStatus>,
}

impl LineStatusReport {
    /// The most severe of this report's statuses, or `GoodService` if there
    /// are none.
    ///
    /// Signal Box Audit, Finding #4 (common/lib.rs): this used to be
    /// `self.statuses.iter().map(|s| s.severity).min()`, picking the LOWEST
    /// `Severity` discriminant. That's exactly the mistake `severity_rank`'s
    /// own doc comment warns about: `Severity`'s derived `Ord` sorts by
    /// declaration order, which is non-monotonic with true severity
    /// (`Diverted = 21` and `PartClosed = 11` are numerically high but
    /// genuinely severe; `GoodService = 10` sits mid-range). A report with
    /// both `Diverted` and `MinorDelays` statuses would have picked
    /// `MinorDelays` (discriminant 9) as "worst" over `Diverted`
    /// (discriminant 21) -- backwards. `crates/api/src/data/operators.rs`'s
    /// `build_rollup` already gets this right, ranking via
    /// `common::severity_rank` with a `>=` (last-wins-on-tie) comparison;
    /// this mirrors that logic via `max_by_key` (which, like that `>=`,
    /// returns the LAST of several equally-maximum elements).
    pub fn worst_severity(&self) -> Severity {
        self.statuses
            .iter()
            .map(|s| s.severity)
            .max_by_key(|&severity| severity_rank(severity))
            .unwrap_or(Severity::GoodService)
    }
}

#[cfg(test)]
mod worst_severity_tests {
    use super::*;

    fn status(severity: Severity) -> LineStatus {
        LineStatus {
            severity,
            reason: String::new(),
            validity: ValidityPeriod {
                from_date: Utc::now(),
                to_date: None,
                is_now: true,
            },
            disruption: None,
            data_quality: DataQuality::default(),
            sample_stats: None,
            sample_availability: SampleAvailability::no_coverage_default(),
            full_coverage_stats: None,
            full_coverage_availability: FullCoverageAvailability::not_enabled_default(),
        }
    }

    fn report(statuses: Vec<LineStatus>) -> LineStatusReport {
        LineStatusReport {
            id: "test-line".to_string(),
            name: "Test Line".to_string(),
            mode_name: "national-rail".to_string(),
            operators: vec![],
            statuses,
        }
    }

    /// Finding #4 regression: `Diverted` (discriminant 21, rank 4) must beat
    /// `MinorDelays` (discriminant 9, rank 3) -- a raw `.min()` over
    /// discriminants would have picked `MinorDelays` instead, exactly
    /// backwards.
    #[test]
    fn worst_severity_uses_severity_rank_not_the_raw_discriminant() {
        let r = report(vec![
            status(Severity::Diverted),
            status(Severity::MinorDelays),
        ]);
        assert_eq!(r.worst_severity(), Severity::Diverted);

        // Same pair, reversed order -- order must not matter.
        let r = report(vec![
            status(Severity::MinorDelays),
            status(Severity::Diverted),
        ]);
        assert_eq!(r.worst_severity(), Severity::Diverted);
    }

    #[test]
    fn worst_severity_of_no_statuses_is_good_service() {
        assert_eq!(report(vec![]).worst_severity(), Severity::GoodService);
    }

    #[test]
    fn worst_severity_of_a_single_status_is_itself() {
        let r = report(vec![status(Severity::SevereDelays)]);
        assert_eq!(r.worst_severity(), Severity::SevereDelays);
    }
}

// --- Inputs the aggregator consumes ---

/// One service from an LDBWS departure board.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationDeparture {
    /// RDM/LDBWS's opaque, board-relative `serviceID` -- a transient token,
    /// not a durable key: it is neither Darwin's `rid` nor the CIF
    /// `train_uid`, and nothing in this app maps it to either. See
    /// `poller-ldbws::schema::RdmServiceItem::service_id`.
    pub service_id: String,
    pub operator: String,
    pub destination_crs: String,
    /// `std` field.
    pub scheduled: String,
    /// `etd` — may be `"On time"`, `"Cancelled"`, or `"HH:MM"`.
    pub estimated: String,
    pub is_cancelled: bool,
    pub delay_minutes: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_reason: Option<String>,
    /// e.g. `"1P23"`, from Darwin's `trainid`/`rid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headcode: Option<String>,
    /// CRS codes of scheduled calling points this specific service is
    /// skipping today (Darwin's per-calling-point `isCancelled`, not the
    /// same signal as the whole-service `is_cancelled`). Empty when the
    /// service reports no skipped calls.
    #[serde(default)]
    pub skipped_stations: Vec<String>,
    /// The CURRENT platform this station's own board reports for this
    /// service, straight from RDM's `platform` field
    /// (`poller-ldbws::schema::RdmServiceItem::platform`) -- `None` both
    /// when it's absent and when it's an unallocated `null`, since this
    /// feed gives no way to tell those apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// The EARLIEST platform this poller process has observed for this
    /// exact service at this station since it last started, filled in by
    /// `poller-ldbws::platform_history::PlatformHistory` -- a
    /// reconstruction of "planned" platform, since RDM/Darwin's live board
    /// exposes only ever the current merged value and never the originally
    /// published one. `None` until a platform has been observed at all
    /// (still unallocated), or after a poller restart until this service is
    /// next seen. `platform != planned_platform` (both `Some`) is this
    /// codebase's whole signal for "the platform changed" -- see
    /// `api::render::station_departure_json`, which derives that boolean at
    /// serialization time rather than storing it separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_platform: Option<String>,
    /// LDBWS's `rsid`: the Retail Service ID (e.g. `"GW123400"`) -- the
    /// same identifier the CIF `BX` record carries
    /// (`schedule_destination_departures.rsid`), so it is the join key
    /// between a board row and a CIF train (`api::data::train_resolve`,
    /// `api::data::stop_board`). Not unique per day on its own: pair it with
    /// the station and time. `None` when the board omitted it, and on every
    /// row stored before the poller decoded it (`#[serde(default)]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rsid: Option<String>,
    /// This service's calling points AFTER the sampled station, from
    /// LDBWS's `subsequentCallingPoints`, flattened in board order (a
    /// split/join service reports one list per portion; a stop repeated
    /// across lists is kept once). Empty when the board reported none, and
    /// on every row stored before the poller kept them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calling_points: Vec<BoardCallingPoint>,
    /// How this board row travels, when it is not a train: LDBWS returns
    /// `busServices` and `ferryServices` beside `trainServices` on the same
    /// board. `None` means a train (every row stored before the poller
    /// carried bus and ferry rows, and every ordinary train service), so
    /// `mode` is omitted from storage for trains. Consumers that match a row
    /// to a CIF train (by `rsid` and time) must skip rows whose mode is
    /// `Some`. An unrecognised mode string reads as [`ServiceMode::Other`]
    /// rather than failing the whole sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ServiceMode>,
}

/// The non-train modes an LDBWS board carries, as stored in
/// [`StationDeparture::mode`]. The wire form is the lower-case word
/// (`"bus"`, `"ferry"`). A string this version does not know deserializes
/// to [`ServiceMode::Other`] (`#[serde(other)]`), so a producer can add a
/// mode without making every older reader reject the whole board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceMode {
    Bus,
    Ferry,
    /// A mode newer than this reader.
    #[serde(other)]
    Other,
}

/// One subsequent calling point of a [`StationDeparture`], compacted from
/// LDBWS's `callingPoint` item. Stored inside `station_samples.departures`
/// (one JSONB row per station, overwritten every poll), so the keys are
/// short and absent values are omitted rather than stored as `null`; the
/// API re-expands them on the wire (`api::render::station_departure_json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardCallingPoint {
    pub crs: String,
    /// `locationName`.
    #[serde(default, rename = "n", skip_serializing_if = "Option::is_none")]
    pub location_name: Option<String>,
    /// `st`: the scheduled (public) time, `"HH:MM"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub st: Option<String>,
    /// `et`: the estimate, a time or a status word (`"On time"`,
    /// `"Delayed"`, `"Cancelled"`). Present until the train has left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub et: Option<String>,
    /// `at`: the actual time, once the train has called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Darwin's per-calling-point `isCancelled`.
    #[serde(default, rename = "x", skip_serializing_if = "std::ops::Not::not")]
    pub is_cancelled: bool,
}

impl StationDeparture {
    /// Whether this service calls at `crs` after the sampled station
    /// (case-insensitive). A cancelled calling point still counts: the
    /// service is booked to call there, and the caller sees
    /// `isCancelled` on it.
    pub fn calls_at(&self, crs: &str) -> bool {
        self.calling_points
            .iter()
            .any(|cp| cp.crs.eq_ignore_ascii_case(crs))
    }
}

/// The TIPLOC embedded in an LDBWS `serviceID`, when it has the observed
/// shape `^\d{7}<TIPLOC padded with '_' to 7><1 char>$` (e.g.
/// `9134470CLPHMJC_` -> `CLPHMJC`, `9136955LNDNBDE2` -> `LNDNBDE`). Darwin
/// documents the ID as opaque, so this is a hint only: `None` for anything
/// else, and callers must treat `None` as "no hint", never as a veto. The
/// TIPLOC is the sampled station's own TIPLOC for this call (measured on
/// prod 2026-09-27: 99.5% present in the matched CIF train's calls).
pub fn service_id_tiploc(service_id: &str) -> Option<&str> {
    let bytes = service_id.as_bytes();
    if bytes.len() != 15 || !bytes[..7].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let tiploc = service_id.get(7..14)?.trim_end_matches('_');
    (!tiploc.is_empty() && tiploc.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(tiploc)
}

#[cfg(test)]
mod station_departure_board_fields_tests {
    use super::*;

    #[test]
    fn a_row_stored_before_rsid_and_calling_points_existed_still_deserializes() {
        let old = serde_json::json!({
            "service_id": "9134470CLPHMJC_",
            "operator": "SW",
            "destination_crs": "WAT",
            "scheduled": "10:00",
            "estimated": "On time",
            "is_cancelled": false,
            "delay_minutes": 0,
            "skipped_stations": [],
        });
        let d: StationDeparture = serde_json::from_value(old).unwrap();
        assert_eq!(d.rsid, None);
        assert_eq!(d.calling_points, []);
        assert!(!d.calls_at("WAT"));
    }

    #[test]
    fn empty_new_fields_are_not_written_to_storage() {
        let d: StationDeparture = serde_json::from_value(serde_json::json!({
            "service_id": "x", "operator": "SW", "destination_crs": "WAT",
            "scheduled": "10:00", "estimated": "On time", "is_cancelled": false,
            "delay_minutes": 0,
        }))
        .unwrap();
        let stored = serde_json::to_value(&d).unwrap();
        assert!(stored.get("rsid").is_none());
        assert!(stored.get("calling_points").is_none());
    }

    fn minimal_departure() -> serde_json::Value {
        serde_json::json!({
            "service_id": "x", "operator": "SW", "destination_crs": "WAT",
            "scheduled": "10:00", "estimated": "On time", "is_cancelled": false,
            "delay_minutes": 0,
        })
    }

    #[test]
    fn a_row_without_mode_is_a_train_and_stores_no_mode() {
        let d: StationDeparture = serde_json::from_value(minimal_departure()).unwrap();
        assert_eq!(d.mode, None);
        assert!(serde_json::to_value(&d).unwrap().get("mode").is_none());
        let mut null_mode = minimal_departure();
        null_mode["mode"] = serde_json::Value::Null;
        let d: StationDeparture = serde_json::from_value(null_mode).unwrap();
        assert_eq!(d.mode, None);
    }

    #[test]
    fn bus_and_ferry_modes_round_trip_as_lower_case_words() {
        for (word, mode) in [("bus", ServiceMode::Bus), ("ferry", ServiceMode::Ferry)] {
            let mut v = minimal_departure();
            v["mode"] = serde_json::json!(word);
            let d: StationDeparture = serde_json::from_value(v).unwrap();
            assert_eq!(d.mode, Some(mode));
            assert_eq!(serde_json::to_value(&d).unwrap()["mode"], word);
        }
    }

    #[test]
    fn a_sample_without_truncated_to_reads_as_a_full_board_and_omits_it_again() {
        let sample: StationSample = serde_json::from_value(serde_json::json!({
            "crs": "WAT",
            "polled_at": "2026-11-29T10:00:00Z",
            "departures": [],
        }))
        .unwrap();
        assert_eq!(sample.truncated_to, None);
        assert!(
            serde_json::to_value(&sample)
                .unwrap()
                .get("truncated_to")
                .is_none()
        );
        let cut: StationSample = serde_json::from_value(serde_json::json!({
            "crs": "WAT",
            "polled_at": "2026-11-29T10:00:00Z",
            "departures": [],
            "truncated_to": 5,
        }))
        .unwrap();
        assert_eq!(cut.truncated_to, Some(5));
        assert_eq!(serde_json::to_value(&cut).unwrap()["truncated_to"], 5);
    }

    #[test]
    fn a_failure_reason_round_trips_and_an_unknown_word_is_other() {
        for r in [
            StationFetchFailure::Network,
            StationFetchFailure::Timeout,
            StationFetchFailure::RateLimited,
            StationFetchFailure::UpstreamError,
            StationFetchFailure::Other,
        ] {
            assert_eq!(StationFetchFailure::from_word(r.as_str()), r);
            assert_eq!(serde_json::to_value(r).unwrap(), r.as_str());
        }
        let f: StationSampleFailure = serde_json::from_value(serde_json::json!({
            "crs": "BDI",
            "failed_at": "2026-11-30T20:00:00Z",
            "reason": "a_future_word",
        }))
        .unwrap();
        assert_eq!(f.reason, StationFetchFailure::Other);
    }

    #[test]
    fn an_unknown_mode_does_not_fail_the_whole_sample() {
        let mut v = minimal_departure();
        v["mode"] = serde_json::json!("hovercraft");
        let sample: StationSample = serde_json::from_value(serde_json::json!({
            "crs": "WAT",
            "polled_at": "2026-11-29T10:00:00Z",
            "departures": [minimal_departure(), v],
        }))
        .unwrap();
        assert_eq!(sample.departures[0].mode, None);
        assert_eq!(sample.departures[1].mode, Some(ServiceMode::Other));
    }

    #[test]
    fn a_reader_without_mode_ignores_it() {
        // The shape an older reader sees: the struct has no `mode` and no
        // `deny_unknown_fields`, so a new row still parses (as a train).
        #[derive(Deserialize)]
        struct Old {
            service_id: String,
        }
        let mut v = minimal_departure();
        v["mode"] = serde_json::json!("bus");
        assert_eq!(serde_json::from_value::<Old>(v).unwrap().service_id, "x");
    }

    #[test]
    fn calls_at_is_case_insensitive_and_counts_a_cancelled_call() {
        let d: StationDeparture = serde_json::from_value(serde_json::json!({
            "service_id": "x", "operator": "SW", "destination_crs": "WOK",
            "scheduled": "10:00", "estimated": "On time", "is_cancelled": false,
            "delay_minutes": 0, "rsid": "SW123400",
            "calling_points": [{"crs": "CLJ", "st": "10:07"}, {"crs": "WOK", "x": true}],
        }))
        .unwrap();
        assert_eq!(d.rsid.as_deref(), Some("SW123400"));
        assert!(d.calls_at("clj"));
        assert!(d.calls_at("WOK"));
        assert!(d.calling_points[1].is_cancelled);
        assert!(!d.calls_at("WAT"));
    }

    #[test]
    fn service_id_tiploc_decodes_the_observed_shape_only() {
        assert_eq!(service_id_tiploc("9134470CLPHMJC_"), Some("CLPHMJC"));
        assert_eq!(service_id_tiploc("9136955LNDNBDE2"), Some("LNDNBDE"));
        assert_eq!(service_id_tiploc("9136955WDON___A"), Some("WDON"));
        assert_eq!(service_id_tiploc("yjnJDu6rXAM6MhtwfOUZZg=="), None);
        assert_eq!(service_id_tiploc("913695_WDON___A"), None);
        assert_eq!(service_id_tiploc("9136955_______A"), None);
        assert_eq!(service_id_tiploc(""), None);
    }
}

/// Finds the live Darwin/LDBWS departure-board sample matching a specific
/// service among several sampled at one station, by its reported
/// destination CRS. This is the shared matching step behind both
/// `eta_blend::find_darwin_eta`'s ETA overlay (`crates/api`) and this
/// crate's own `departure_skips_station` (used by both `crates/api`'s
/// journey-view skip badge and `crates/notifier`'s skip notification) --
/// it lives here, not in `eta_blend.rs`, because `crates/notifier` cannot
/// depend on `crates/api` (see that crate's own `skip_check.rs` doc
/// comment) but both crates already depend on this one. Never matches an
/// already-cancelled departure -- whole-service cancellation is a distinct,
/// already-handled signal (`train_current_state.status = 'cancelled'`, via
/// TRUST, not Darwin), not this function's job. Case-insensitive
/// (`eq_ignore_ascii_case`), matching every other CRS comparison in this
/// codebase that isn't guaranteed pre-normalized.
pub fn match_darwin_departure<'a>(
    samples: &'a [StationDeparture],
    target_destination: Option<&str>,
) -> Option<&'a StationDeparture> {
    let target = target_destination?;
    samples
        .iter()
        .find(|d| !d.is_cancelled && d.destination_crs.eq_ignore_ascii_case(target))
}

/// [`match_darwin_departure`]'s TIME-SCOPED sibling: the non-cancelled
/// departure heading to `target_destination` whose own SCHEDULED time is
/// closest to `target_scheduled`, and only if that is within `tolerance`.
///
/// Exists because destination alone does not identify a service (2026-09-25
/// review finding, High 3). `crates/api`'s `eta_blend::find_darwin_eta` used
/// [`match_darwin_departure`] -- first non-cancelled row to that destination,
/// no time comparison at all -- to overlay a tracked train's ETA. Once the
/// tracked train has actually departed and dropped off its origin's board,
/// the NEXT service to the same destination is the first (and only) row that
/// matches, so the tracked train's ETA silently became a DIFFERENT train's
/// estimate, presented with full confidence as "Live departure board". A
/// tracked 18:32 to Woking showing the 19:02's estimate is not a degraded
/// answer, it is a wrong one; declining is strictly better, which is why no
/// row within `tolerance` yields `None` rather than a fallback.
///
/// `to_utc` resolves a board row's `"HH:MM"` (Darwin publishes Europe/London
/// local wall-clock, never UTC) to the instant it names, exactly as
/// `schedule_query::match_pin` takes its own `to_utc` closure and for the
/// same reason: the caller owns the timezone/date resolution -- including
/// which calendar DAY a post-midnight `"00:07"` belongs to -- and this crate
/// stays free of that decision. A row whose `scheduled` is unparseable, or
/// whose `to_utc` declines (a local time that does not exist on a
/// spring-forward Sunday), is skipped rather than guessed at.
///
/// Matches on `scheduled`, never on `estimated`: `scheduled` is the stable
/// identifier of WHICH service a board row is (it is what the pin itself was
/// created from), while `estimated` is the live value that moves -- matching
/// on a value that moves would make a heavily-delayed service stop matching
/// its own pin precisely when the overlay matters most.
pub fn match_darwin_departure_near_time<'a>(
    samples: &'a [StationDeparture],
    target_destination: Option<&str>,
    target_scheduled: DateTime<Utc>,
    tolerance: chrono::Duration,
    to_utc: impl Fn(chrono::NaiveTime) -> Option<DateTime<Utc>>,
) -> Option<&'a StationDeparture> {
    let target = target_destination?;
    let mut best: Option<(&'a StationDeparture, chrono::Duration)> = None;
    for departure in samples {
        if departure.is_cancelled || !departure.destination_crs.eq_ignore_ascii_case(target) {
            continue;
        }
        let Ok(scheduled) = chrono::NaiveTime::parse_from_str(&departure.scheduled, "%H:%M") else {
            continue;
        };
        let Some(scheduled_utc) = to_utc(scheduled) else {
            continue;
        };
        let delta = (scheduled_utc - target_scheduled).abs();
        if delta > tolerance {
            continue;
        }
        match &best {
            Some((_, best_delta)) if *best_delta <= delta => {}
            _ => best = Some((departure, delta)),
        }
    }
    best.map(|(departure, _)| departure)
}

/// Whether a matched Darwin departure reports `crs` as one of today's
/// skipped calling points (Darwin's per-calling-point `isCancelled`,
/// `StationDeparture::skipped_stations`) -- the one-line predicate shared
/// by every caller of [`match_darwin_departure`] that cares about skips, so
/// "how do we test `skipped_stations` membership" has exactly one
/// implementation, not several independently-written
/// `eq_ignore_ascii_case` loops that could quietly drift apart.
pub fn departure_skips_station(matched: &StationDeparture, crs: &str) -> bool {
    matched
        .skipped_stations
        .iter()
        .any(|skipped| skipped.eq_ignore_ascii_case(crs))
}

#[cfg(test)]
mod darwin_departure_matching_tests {
    use super::*;

    fn departure(
        destination_crs: &str,
        is_cancelled: bool,
        skipped: Vec<&str>,
    ) -> StationDeparture {
        StationDeparture {
            service_id: "test".to_string(),
            operator: "SW".to_string(),
            destination_crs: destination_crs.to_string(),
            scheduled: "18:32".to_string(),
            estimated: "18:41".to_string(),
            is_cancelled,
            delay_minutes: 0,
            cancel_reason: None,
            delay_reason: None,
            headcode: None,
            skipped_stations: skipped.into_iter().map(str::to_string).collect(),
            // These tests are about destination/skip matching only and never
            // read the platform fields -- `None` ("platform not known") keeps
            // the fixture honest rather than inventing a value.
            platform: None,
            planned_platform: None,
            rsid: None,
            calling_points: Vec::new(),
            mode: None,
        }
    }

    #[test]
    fn matches_by_destination_case_insensitively() {
        let samples = vec![departure("wok", false, vec![])];
        assert!(match_darwin_departure(&samples, Some("WOK")).is_some());
    }

    #[test]
    fn never_matches_a_cancelled_departure() {
        let samples = vec![departure("WOK", true, vec![])];
        assert!(match_darwin_departure(&samples, Some("WOK")).is_none());
    }

    #[test]
    fn no_target_destination_means_no_match() {
        let samples = vec![departure("WOK", false, vec![])];
        assert!(match_darwin_departure(&samples, None).is_none());
    }

    #[test]
    fn departure_skips_station_is_case_insensitive() {
        let matched = departure("WOK", false, vec!["rdg"]);
        assert!(departure_skips_station(&matched, "RDG"));
        assert!(!departure_skips_station(&matched, "WAT"));
    }

    #[test]
    fn empty_skipped_stations_never_matches_anything() {
        let matched = departure("WOK", false, vec![]);
        assert!(!departure_skips_station(&matched, "RDG"));
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthStatus {
    pub message: String,
}

// --- data/lines.rs ---

/// A station as it appears on one specific line.
///
/// `segment` groups consecutive stations into a named section of track.
/// Segments shared between lines represent shared trunks; segments unique to a
/// line are that line's exclusive sections.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Station {
    pub crs: String,
    /// Purely documentation/display metadata (see `lines/SCHEMA.md`) --
    /// NOT load-bearing for whether this station (or its line) participates
    /// in schedule matching or `schedule_line_population` publishing. Both
    /// of those resolve real TIPLOCs from the CIF-derived `stanox_crs`
    /// table at runtime instead (see
    /// `api::data::schedule_matching::crs_to_line_ids` and
    /// `schedule-reference`'s `lines_to_publish`/`crs_to_tiploc_map`).
    /// Fixed 2026-09-09: this field used to gate both of those, which
    /// meant a station -- or an entire line, if none of its stations had
    /// this set -- with no `tiploc` here could never schedule-match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiploc: Option<String>,
    #[serde(default = "Station::default_role")]
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment: Option<String>,
}

impl Station {
    fn default_role() -> String {
        "minor".to_string()
    }
}

/// A user-facing "line" the aggregator reports status for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineDefinition {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub category: String,
    pub operators: Vec<String>,
    pub stations: Vec<Station>,
    #[serde(default)]
    pub sample_stations: Vec<String>,
    #[serde(default)]
    pub match_keywords: Vec<String>,
    #[serde(default)]
    pub excluded_keywords: Vec<String>,
    #[serde(default)]
    pub severity_overrides: HashMap<String, f64>,
    // Signal Box Audit, Finding #7 (common/lib.rs): this struct used to carry
    // an `exclusive_segments: Vec<String>` field, documented as "segments
    // this line considers exclusive... if empty, the matcher derives
    // exclusivity by comparing segment usage across all loaded lines" --
    // implying a non-empty value would override that derivation. No code
    // anywhere ever read `.exclusive_segments`: `SegmentRegistry::new`
    // (`crate::segments`) always derives exclusivity purely from cross-line
    // segment usage, with no override hook. `lines/SCHEMA.md` already
    // labelled the catalogue field "Reserved" (never implemented), no
    // `lines/*.toml` in this repo ever set it, and every Rust call site that
    // built a `LineDefinition` literal just set it to `vec![]`. A doc
    // comment describing behavior no code path implements is worse than no
    // comment at all, so the field is removed rather than wired up: wiring
    // it would mean designing and testing a real segment-exclusivity
    // override with zero real-world callers asking for one. If a genuine
    // need for a per-line exclusivity override shows up, reintroduce it
    // alongside the `SegmentRegistry` change that actually reads it.
    /// Destination CRS filters used during LDBWS inference.
    #[serde(default)]
    pub destination_crs_filter: Vec<String>,
    /// Headcode prefix filters used during LDBWS inference.
    #[serde(default)]
    pub headcode_prefixes: Vec<String>,
    /// Opt-in per line, catalogue-authored -- mirrors `severity_overrides`'s
    /// existing per-line-TOML-field precedent. Gates whether the
    /// full-coverage (TRUST-vs-schedule) path even attempts this line,
    /// not merely whether its result is shown once resolved -- so a
    /// line's `LineStatus.full_coverage_availability` genuinely stays
    /// `NotEnabled` (not `Pending` forever) until this flag is set,
    /// distinguishing "not rolled out to yet" from "rolled out, still
    /// resolving." See
    /// docs/superpowers/specs/2026-09-03-full-coverage-metrics-transition-design.md
    /// Decision 3. Consumed by `aggregator::aggregation::merge_full_coverage`,
    /// OR'd with the aggregator's `--full-coverage-enabled-default`
    /// (binary default `false`; the Helm chart's
    /// `aggregator.fullCoverageEnabledDefault` defaults it to `true`). Only
    /// `lines/tfw-conwy-valley.toml` sets it in this repo's catalogue.
    #[serde(default)]
    pub full_coverage_enabled: bool,
    /// Stations this line's trains run through between two of its
    /// consecutive `stations` without the catalogue listing them, from
    /// `lines/generated/pass-through.toml` ([`crate::pass_through`];
    /// attached by [`Self::from_dir`]). For the incident matcher ONLY
    /// ([`Self::holds_place`]): never a stop, never sampled, never in a
    /// segment, and never serialised, so no API response or page shows it.
    /// Not read from a line's own TOML file (`skip`), and empty for custom
    /// lines.
    #[serde(skip)]
    pub pass_through: Vec<pass_through::PassThroughLeg>,
    /// CIF CRS -> one of this line's own `stations` CRS: a sub-CRS the
    /// timetable gives some platforms of a catalogue station (the Elizabeth
    /// line's `PADTLL` is `PDX`, not `PAD`; Thameslink's `STPXBOX` is
    /// `SPL`, not `STP`). Read ONLY by the schedule line-population
    /// publisher (`schedule-reference`) and its train membership
    /// (`schedule_query::line_membership`): a train calling at an aliased
    /// TIPLOC counts as calling at the catalogue station. Station pages,
    /// LDBWS sampling and the incident matcher keep the catalogue CRS.
    /// Validated by `line-catalogue-validator` (key a real CRS not itself
    /// on the line, value one of the line's stations).
    #[serde(default)]
    pub crs_aliases: BTreeMap<String, String>,
    /// Ids of lines this line is the trunk of: a train whose best-fit line
    /// (`schedule_query::line_membership`) is one of these is a `line`
    /// member here too, wherever it leaves the trunk. LNER's East Coast
    /// main line lists `lner-leeds`, `lner-lincoln` and `lner-hull`.
    /// Validated by `line-catalogue-validator` (ids exist, and each shares
    /// an operator with this line). See `lines/SCHEMA.md`.
    #[serde(default)]
    pub trunk_for: Vec<String>,
    /// The London date the line opens to the public, for a line defined
    /// before its route opens (`lines/SCHEMA.md`, "Lines that have not
    /// opened"). `None`, every line until one sets it, is open. The
    /// catalogue loaders (`ds_lines::embedded`, `ds_lines::parse_lines`)
    /// leave out a line whose date is still to come ([`Self::is_open`]), so
    /// no service matches, samples, reports or lists it; only
    /// `line-catalogue-validator` and the `*_unfiltered` loaders see it.
    /// A quoted `"YYYY-MM-DD"` string in the TOML. Never serialised when
    /// `None`, so every existing line serialises as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opens: Option<NaiveDate>,
}

impl LineDefinition {
    /// Whether the line is open on London date `today`: it has no
    /// [`Self::opens`], or that date is `today` or earlier. A line that
    /// opens tomorrow is not open today; one that opens today is open from
    /// London midnight.
    pub fn is_open(&self, today: NaiveDate) -> bool {
        self.opens.is_none_or(|opens| opens <= today)
    }

    pub fn from_file(path: &Path) -> Result<Self> {
        Self::from_toml(&std::fs::read_to_string(path)?, path)
    }

    /// One line from the text of its TOML file; `path` names the file in
    /// warnings.
    pub fn from_toml(text: &str, path: &Path) -> Result<Self> {
        let mut line: Self = toml::from_str(text)?;
        line.drop_empty_keywords(path);
        Ok(line)
    }

    /// [`Self::from_dir`] over files already read: `files` is each line
    /// file's name and text, in the order `from_dir` would read them, and
    /// `pass_through` the text of the generated pass-through file, if any.
    /// The `ds-lines` crate builds its embedded catalogue with this.
    pub fn from_files<'a>(
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
        pass_through: Option<&str>,
    ) -> Result<Vec<Self>> {
        let mut lines: Vec<Self> = files
            .into_iter()
            .map(|(name, text)| Self::from_toml(text, Path::new(name)))
            .collect::<Result<_>>()?;
        if let Some(text) = pass_through {
            let pass_through = pass_through::PassThrough::parse(text)
                .map_err(|e| e.context(format!("parsing {}", pass_through::PASS_THROUGH_FILE)))?;
            attach_pass_through(&mut lines, &pass_through);
        }
        Ok(lines)
    }

    /// Every `*.toml` line in `dir_path`, with the generated pass-through
    /// stations (`generated/pass-through.toml`, in a subdirectory so this
    /// glob never reads it as a line) attached when the file exists.
    pub fn from_dir(dir_path: &Path) -> Result<Vec<Self>> {
        let paths = glob(&format!("{}/*.toml", dir_path.display()))?;
        let mut lines: Vec<Self> = paths
            .map(|path| Self::from_file(&path?))
            .collect::<Result<_>>()?;
        if let Some(pass_through) = pass_through::PassThrough::load(dir_path)? {
            attach_pass_through(&mut lines, &pass_through);
        }
        Ok(lines)
    }

    /// Whether `crs` is on this line for resolving the places an incident
    /// names: one of its `stations`, or a station its trains run through
    /// between two of them ([`Self::pass_through`]).
    pub fn holds_place(&self, crs: &str) -> bool {
        self.has_station(crs)
            || self
                .pass_through
                .iter()
                .any(|leg| leg.via.iter().any(|v| v == crs))
    }

    /// The line's route for matching, as the stretches its trains really
    /// run: its stations in catalogue order with the stations its trains
    /// pass between each consecutive pair ([`Self::pass_through`]) in
    /// between, split at every break (consecutive catalogue stations none
    /// of its trains runs between: a branch boundary in the station order).
    /// Never shown: see `pass_through`.
    pub fn route_runs(&self) -> Vec<Vec<&str>> {
        let mut runs: Vec<Vec<&str>> = Vec::new();
        let mut current: Vec<&str> = Vec::new();
        for (i, station) in self.stations.iter().enumerate() {
            current.push(station.crs.as_str());
            let Some(next) = self.stations.get(i + 1) else {
                continue;
            };
            for leg in self
                .pass_through
                .iter()
                .filter(|leg| leg.from == station.crs && leg.to == next.crs)
            {
                if leg.runs {
                    current.extend(leg.via.iter().map(String::as_str));
                } else {
                    runs.push(std::mem::take(&mut current));
                }
            }
        }
        runs.push(current);
        runs
    }

    /// The line's own stations standing for place `crs`: `crs` itself when
    /// it is one of them, else the catalogue stations either side of every
    /// leg its trains run through it on (so evidence, affected stops and
    /// routes only ever name the line's own stations). Empty when the line
    /// does not hold it.
    pub fn stations_for_place(&self, crs: &str) -> Vec<String> {
        if self.has_station(crs) {
            return vec![crs.to_string()];
        }
        let mut out: Vec<String> = Vec::new();
        for leg in &self.pass_through {
            if leg.via.iter().any(|v| v == crs) {
                for end in [&leg.from, &leg.to] {
                    if !out.contains(end) {
                        out.push(end.clone());
                    }
                }
            }
        }
        out
    }

    /// Signal Box Audit, Finding #6 (common/matcher.rs): both
    /// `crate::matcher::match_one`'s keyword tier and its `is_excluded`
    /// veto checked a keyword via `haystack.contains(&kw.to_lowercase())`
    /// (now `matcher::contains_keyword`, whole words, which also rejects an
    /// empty keyword). `str::contains("")` is always `true` -- an empty
    /// string is a substring of every haystack -- so a stray empty string in
    /// `match_keywords` (or `excluded_keywords`) turns that tier into an
    /// unconditional match (or veto) for every single incident this line is
    /// ever checked against. A trailing comma in a catalogue TOML array
    /// (`match_keywords = ["Reading", "Slough",]`) does NOT itself produce
    /// this -- TOML rejects the trailing comma cleanly -- but a stray empty
    /// element (`match_keywords = ["Reading", ""]`) parses without error and
    /// would silently do this. Filtered here, at load time, so a typo'd
    /// catalogue file fails loudly (via the warning below) instead of
    /// surfacing only once it visibly over-matches (or wrongly excludes)
    /// incidents in production.
    fn drop_empty_keywords(&mut self, path: &Path) {
        let before = self.match_keywords.len();
        self.match_keywords.retain(|kw| !kw.is_empty());
        if self.match_keywords.len() != before {
            tracing::warn!(
                path = %path.display(),
                line_id = %self.id,
                dropped = before - self.match_keywords.len(),
                "catalogue line has empty string(s) in `match_keywords` -- dropped, since an \
                 empty keyword is a substring of every incident's text and would match \
                 unconditionally"
            );
        }

        let before = self.excluded_keywords.len();
        self.excluded_keywords.retain(|kw| !kw.is_empty());
        if self.excluded_keywords.len() != before {
            tracing::warn!(
                path = %path.display(),
                line_id = %self.id,
                dropped = before - self.excluded_keywords.len(),
                "catalogue line has empty string(s) in `excluded_keywords` -- dropped, since an \
                 empty keyword is a substring of every incident's text and would veto every match \
                 unconditionally"
            );
        }
    }

    pub fn has_station(&self, crs: &str) -> bool {
        self.stations.iter().any(|s| s.crs == crs)
    }

    pub fn segment_for(&self, crs: &str) -> Option<&str> {
        self.stations
            .iter()
            .find(|s| s.crs == crs)
            .and_then(|s| s.segment.as_deref())
    }

    pub fn segments(&self) -> HashSet<&str> {
        self.stations
            .iter()
            .filter_map(|s| s.segment.as_deref())
            .collect()
    }

    /// Returns CRS codes between two stations inclusive, in order.
    pub fn stations_between(&self, from_crs: &str, to_crs: &str) -> Vec<&str> {
        let crs_list: Vec<&str> = self.stations.iter().map(|s| s.crs.as_str()).collect();
        let Some(i) = crs_list.iter().position(|&c| c == from_crs) else {
            return vec![];
        };
        let Some(j) = crs_list.iter().position(|&c| c == to_crs) else {
            return vec![];
        };
        let (lo, hi) = if i <= j { (i, j) } else { (j, i) };
        crs_list[lo..=hi].to_vec()
    }
}

/// Gives each line its legs from the generated pass-through file. A leg
/// whose ends are no longer two consecutive stations of the line (its
/// stations changed since the file was generated: an end removed, or a
/// station inserted between them) is dropped, as is a line id the catalogue
/// does not have; both are logged, and `line-catalogue-validator` reports
/// them in CI. A non-consecutive leg is dropped rather than kept for
/// [`LineDefinition::holds_place`] alone: [`LineDefinition::route_runs`]
/// already ignores it, so keeping it would let its via stations count as
/// on the line with no track to put them on. The file is regenerated with
/// `scripts/generate-pass-through.py`.
fn attach_pass_through(lines: &mut [LineDefinition], file: &pass_through::PassThrough) {
    let known: HashSet<String> = lines.iter().map(|l| l.id.clone()).collect();
    for unknown in file.lines.keys().filter(|id| !known.contains(*id)) {
        tracing::warn!(
            line_id = %unknown,
            "lines/generated/pass-through.toml names a line the catalogue does not have -- \
             ignored; regenerate it with scripts/generate-pass-through.py"
        );
    }
    for line in lines.iter_mut() {
        let Some(legs) = file.lines.get(&line.id) else {
            continue;
        };
        let (fresh, stale): (Vec<_>, Vec<_>) = legs.iter().cloned().partition(|leg| {
            line.stations
                .windows(2)
                .any(|pair| pair[0].crs == leg.from && pair[1].crs == leg.to)
        });
        if !stale.is_empty() {
            tracing::warn!(
                line_id = %line.id,
                stale = stale.len(),
                "lines/generated/pass-through.toml has legs whose ends are no longer two \
                 consecutive stations of this line -- ignored; regenerate it with \
                 scripts/generate-pass-through.py"
            );
        }
        line.pass_through = fresh
            .into_iter()
            .map(|mut leg| {
                leg.via
                    .retain(|crs| !line.stations.iter().any(|s| s.crs == *crs));
                leg
            })
            .filter(|leg| !leg.runs || !leg.via.is_empty())
            .collect();
    }
}

// --- data/database.rs ---
//
// The old shape here was never wired into the crate (data/mod.rs never
// declared `pub mod database;`), so this is a clean rename to match the
// actual Knowledgebase/LDBWS schemas, not a breaking migration.

/// A parsed Knowledgebase incident.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncidentMessage {
    pub incident_id: String, // maps IncidentNumber
    pub summary: String,
    pub description: String,
    pub operators: Vec<String>, // ATOC codes, flattened from Affects.Operators.AffectedOperator[].OperatorRef
    // Left empty by pollers — no CRS field exists in the Incidents schema,
    // only free-text RoutesAffected. Nothing downstream may assume this is
    // populated: which lines an incident affects is answered by
    // `matcher::lines_affected_by` from the prose and `operators`, and
    // persisted as `incidents.affected_lines`. (`match_one`'s station tier
    // reads this field, so a future CRS extractor would improve matching
    // by filling it — but no production incident reaches that tier today.)
    pub affected_stations: Vec<String>,
    pub priority: i32, // raw IncidentPriority integer — no documented enum, do not re-invent "major"/"minor"
    pub validity: Vec<ValidityPeriod>, // schema allows repeated ValidityPeriod, not a single from/to pair
    pub is_planned: bool,              // maps Planned
    pub is_cleared: bool, // maps ClearedIncident (spec: feed retains cleared incidents for a time)
}

/// `POST /private/incidents`' body since 2026-10-06: one poll of the whole
/// Knowledgebase feed, plus whether that poll saw ALL of it.
///
/// The api infers that an incident has left the feed ("Ended (no longer
/// listed)", `incidents.source_removed_at`) only from snapshots it can trust
/// to be whole, so the poller says so explicitly rather than the api
/// guessing from the batch alone. See
/// docs/superpowers/specs/2026-10-06-incident-source-removal-design.md.
///
/// The api still accepts the old bare `[IncidentMessage, ...]` array, read as
/// `complete: false`; so does a missing `complete` here. Either way an older
/// poller can never trigger removal inference.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IncidentSnapshot {
    pub incidents: Vec<IncidentMessage>,
    /// True only if the feed document was well-formed through its closing
    /// root tag and every `<PtIncident>` in it parsed (`skipped == 0`).
    #[serde(default)]
    pub complete: bool,
    /// `<PtIncident>` elements dropped as malformed by the poller.
    #[serde(default)]
    pub skipped: u64,
}

/// An LDBWS poll result for one station along a line.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationSample {
    pub crs: String,
    pub polled_at: DateTime<Utc>,
    pub departures: Vec<StationDeparture>,
    /// The `numRows` the poller actually used when it retried a failed board
    /// request with a smaller one (10, then 5, 2, 1) and stored that
    /// truncated board: `departures` may then be missing later services.
    /// `None` is a full board, and what an older poller (which never sends
    /// the key) means. Stored in `station_samples.truncated_to` (DS-638).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_to: Option<u16>,
}

/// Why a station's LDBWS board fetch failed, as the poller classifies it.
/// The wire form is the snake-case word. A word an older reader does not
/// know reads as [`StationFetchFailure::Other`], so adding a variant is
/// additive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StationFetchFailure {
    /// DNS, connect or TLS failure before any response.
    Network,
    /// No response within the poller's timeout.
    Timeout,
    /// The upstream's rate limit (HTTP 429 spike arrest).
    RateLimited,
    /// An upstream 5xx, after the poller's retries.
    UpstreamError,
    /// Anything else, and any word this version does not know.
    #[serde(other)]
    Other,
}

impl StationFetchFailure {
    /// The stored and wire word (`station_sample_failures.last_reason`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::RateLimited => "rate_limited",
            Self::UpstreamError => "upstream_error",
            Self::Other => "other",
        }
    }

    /// Reads a stored word; an unknown one is [`Self::Other`].
    pub fn from_word(word: &str) -> Self {
        match word {
            "network" => Self::Network,
            "timeout" => Self::Timeout,
            "rate_limited" => Self::RateLimited,
            "upstream_error" => Self::UpstreamError,
            _ => Self::Other,
        }
    }
}

/// A station whose LDBWS board could not be fetched this visit, instead of
/// the poller silently skipping it (DS-638). Applied to
/// `station_sample_failures` by ingest-writer (schema
/// `station-sample-failures/1`, on the station-samples stream); the last
/// good `station_samples` row is left untouched. The next successful sample
/// supersedes it (readers compare `failed_at` with the sample's
/// `polled_at`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationSampleFailure {
    pub crs: String,
    pub failed_at: DateTime<Utc>,
    pub reason: StationFetchFailure,
}

/// The stream schema name of [`StationSampleFailure`] snapshots.
pub const STATION_SAMPLE_FAILURES_SCHEMA: &str = "station-sample-failures";

/// One targeted LDBWS board for a tracked train's own stop (pre-departure
/// prediction phase 1, DS-127): the departures at `crs` in a narrow window
/// around that train's booked time there, polled by `poller-ldbws`'s
/// tracked-stop lane and applied to `tracked_stop_boards` by ingest-writer
/// (schema `tracked-stop-boards/1`, on the station-samples stream).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedStopBoard {
    pub train_uid: String,
    pub service_date: NaiveDate,
    pub crs: String,
    pub polled_at: DateTime<Utc>,
    pub departures: Vec<StationDeparture>,
}

/// The stream schema name of [`TrackedStopBoard`] snapshots.
pub const TRACKED_STOP_BOARDS_SCHEMA: &str = "tracked-stop-boards";

/// One row of an LDBWS arrival board (`GetArrBoardWithDetails`), compacted
/// to what the api's per-stop match needs (pre-departure prediction phase
/// 3, DS-152). Stored inside `tracked_stop_arrival_boards.arrivals`, so
/// absent values are omitted rather than stored as `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StationArrival {
    /// LDBWS's board-relative `serviceID` (see
    /// [`StationDeparture::service_id`]).
    pub service_id: String,
    /// `operatorCode` (ATOC).
    pub operator: String,
    /// The first `origin` CRS, when the board gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_crs: Option<String>,
    /// `sta`: the scheduled (public) arrival, `"HH:MM"`.
    pub scheduled: String,
    /// `eta`: `"HH:MM"`, `"On time"`, `"Delayed"` or `"Cancelled"`.
    pub estimated: String,
    pub is_cancelled: bool,
    /// The current platform for this arrival; `None` when absent, `null`
    /// or hidden (the public board cannot tell those apart).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// The Retail Service ID, as on [`StationDeparture::rsid`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rsid: Option<String>,
}

/// One targeted LDBWS arrival board for a tracked train's alighting stop
/// (DS-152): the arrivals at `crs` in a narrow window around that train's
/// booked arrival there, polled by `poller-ldbws`'s tracked-stop lane and
/// applied to `tracked_stop_arrival_boards` by ingest-writer (schema
/// `tracked-stop-arrival-boards/1`, on the station-samples stream).
/// Departure boards never list a terminating or set-down-only call; this is
/// how such a stop gets a live platform without the Darwin Push Port.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedStopArrivalBoard {
    pub train_uid: String,
    pub service_date: NaiveDate,
    pub crs: String,
    pub polled_at: DateTime<Utc>,
    pub arrivals: Vec<StationArrival>,
}

/// The stream schema name of [`TrackedStopArrivalBoard`] snapshots.
pub const TRACKED_STOP_ARRIVAL_BOARDS_SCHEMA: &str = "tracked-stop-arrival-boards";

/// How old a [`StationSample`] may be (by `polled_at`) and still count as
/// live data. The aggregator ignores older `station_samples` rows; see
/// `aggregator::aggregation::drop_stale_samples` for why 15 minutes.
/// `poller-ldbws` warns when a full station rotation takes longer than
/// this, since stations would then go stale between visits.
pub const STATION_SAMPLE_MAX_AGE_MINUTES: u32 = 15;

/// One resolved `(crs, operator)` full-coverage row, mirroring
/// `StationSample`'s own per-station shape one level finer. Written
/// directly by a future `full-coverage-consumer` to `POST
/// /private/station-full-coverage-samples` (not built by this plan — see
/// docs/superpowers/specs/2026-09-04-option-b-live-consumer-design.md
/// Decision 2h/3, converged on
/// docs/superpowers/specs/2026-09-04-per-station-full-coverage-stats-design.md
/// Decision 2's own guess verbatim), read at request time by
/// `queries::latest_station_full_coverage_samples`. `stats` stores
/// serialized JSONB in `station_full_coverage_samples.stats` -- same
/// storage posture as `StationSample.departures`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationFullCoverageSample {
    pub crs: String,
    pub operator: String,
    pub resolved_at: DateTime<Utc>,
    pub stats: SampleStats,
}

/// Pin-creation payload for `POST /Train/track` (`crates/api/src/routes/train.rs`).
/// Deliberately does NOT include `train_uid` -- per the design doc's
/// Tracking semantics, the pinned service is only ever known by what a
/// departure-board view already has (RDM's ephemeral `serviceID`-adjacent
/// fields), never by a durable train identity at pin time. Resolution to
/// `(train_uid, service_date)` happens later, out of band: api's
/// schedule-first match (`crates/api/src/data/schedule_matching.rs`), or
/// trust-consumer's live TRUST matching (`crates/trust-consumer/src/matching.rs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct TrackPinRequest {
    pub service_date: NaiveDate,
    pub origin_crs: String,
    pub scheduled_departure: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_crs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    /// CRS codes of scheduled calling points the departure-board row the
    /// user picked (`TrackTrainForm.tsx`'s `pickDeparture`) reported as
    /// skipped TODAY, per Darwin's own per-calling-point `isCancelled` flag
    /// -- a same-shape copy of `StationDeparture.skipped_stations`' own
    /// doc comment, carried through this request so the pin's snapshot of
    /// that signal survives past the moment the picker's live board result
    /// itself expires. `#[serde(default)]` so an older frontend build (or
    /// the CIF-picker/manual-entry path, which has no such signal at all)
    /// omitting this field entirely still deserializes, as an empty list --
    /// "no known skip" -- rather than failing the whole pin. See
    /// `data::trains::find_or_create_train_with_schedule_match`'s own doc
    /// comment for where this ends up.
    #[serde(default)]
    pub skipped_stations: Vec<String>,
    /// Same idea as `skipped_stations` immediately above, for Darwin's
    /// platform signal instead of its skip signal: the CURRENT platform the
    /// picked departure-board row reported (`DepartureRow.platform`),
    /// carried through so the journey page can show the origin calling
    /// point's platform once a `trains` row exists. See
    /// `StationDeparture.platform`'s own doc comment for why this is only
    /// ever "current", never a distinct "planned" value from Darwin's own
    /// API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// The EARLIEST platform this poller process had observed for the
    /// picked row's service at pin time (`DepartureRow.plannedPlatform`),
    /// carried through the same way. See
    /// `StationDeparture.planned_platform`'s own doc comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_platform: Option<String>,
}

/// A reusable, named "after/before" bound pair on a `NaiveTime` --
/// closes a real, named gap
/// (docs/superpowers/specs/2026-09-22-journey-tracking-design.md §0.5,
/// §2.1): every existing before/after pair in this codebase (e.g.
/// `queries::search_schedule_calling_point_departures`'s own
/// `scheduled_from`/`to_time` and `stop_arrival_from`/`stop_arrival_to`
/// parameters, `TrainSearchParams::from`/`to`/`arrival_from`/`arrival_to`)
/// is two sibling `Option<NaiveTime>` fields, duplicated at each layer
/// rather than named once. Used by `CreateJourneyLegRequest::Window`
/// (`crates/api/src/routes/journeys.rs`) for its `departWindow`/
/// `arriveWindow` fields -- the request-body/write side only. The read
/// side (`JourneyLegDetailResponse`, same file) deliberately flattens back
/// to four individual `departAfter`/`departBefore`/`arriveAfter`/
/// `arriveBefore` fields, matching how every other optional time pair in
/// this codebase's existing wire responses is already shaped, rather than
/// introducing a new nested-object convention on the read side too.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct TimeWindow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<chrono::NaiveTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<chrono::NaiveTime>,
}

impl TimeWindow {
    /// `true` if neither bound is set -- an entirely unbounded window.
    /// `journeys::validate_window_leg` (`crates/api/src/data/journeys.rs`)
    /// rejects a leg whose `depart`/`arrive` windows are BOTH empty --
    /// see that function's own doc comment for why.
    pub fn is_empty(&self) -> bool {
        self.after.is_none() && self.before.is_none()
    }
}

/// Manual ticket-entry payload for `POST /Train/{trackingId}/tickets`
/// (`crates/api/src/routes/train.rs`) -- the durable v1 backbone every
/// ingestion tier ultimately funnels through (see
/// docs/superpowers/specs/2026-08-29-journey-ticket-tracking-design.md).
/// `source` defaults to "manual"; a `.pkpass`/PDF
/// upload preview (Tasks 6-9) is turned into a saved row by the client
/// re-submitting this same request shape with `source` set to whichever
/// tier produced the reviewed data ("pkpass-semantics" / "pkpass-heuristic"
/// / "pdf-heuristic") -- there is no separate "confirm upload" endpoint;
/// this is the only write path, deliberately.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(optional_fields = nullable))]
pub struct TicketEntryRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_crs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_crs: Option<String>,
    /// See `ticket_extraction::PartialTicket::current_departure_date`'s own
    /// doc comment -- this is that same value, carried through unedited by
    /// `TicketEntryForm.tsx`'s save step (there is no separate "confirm
    /// upload" endpoint; see this struct's own doc comment). A best-effort
    /// HINT for a later journey-leg-proposal search window
    /// (`data::journey_leg_proposal`), never a hard pin -- persisted
    /// verbatim, never validated against anything, same posture as
    /// `operator`/`ticket_type` above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_departure_date: Option<DateTime<Utc>>,
    #[serde(default = "default_ticket_source")]
    #[cfg_attr(
        feature = "ts",
        ts(optional = nullable, as = "ts_values::TicketSource")
    )]
    pub source: String,
}

fn default_ticket_source() -> String {
    "manual".to_string()
}

/// Shared bound for a tracked train's or ticket's `custom_name` (see
/// `docs/superpowers/specs/2026-09-05-custom-tracking-names-design.md`'s
/// Decision 1) -- one source of truth so `crates/api`'s validator
/// (`train_tracking::validate_custom_name`) never drifts from whatever a
/// future frontend character-counter would also need to know, the same
/// reasoning `TFL_OPERATOR`/`TFL_LINE_ID_PREFIX` above already establish
/// for a cross-cutting constant living here rather than as a private
/// literal in one crate. Counts Unicode scalar values (`str::chars().count()`),
/// not bytes -- "100 characters" is the user-facing wording
/// (`validate_custom_name`'s own error message), so the bound should match
/// what a human would count, not UTF-8 byte length. A reasonable-sounding,
/// not researched or load-tested figure, same posture
/// `crates/api/src/data/train_tracking.rs`'s own `MAX_PIN_AGE`/
/// `MINE_LIST_LIMIT` are flagged with -- revisit once real usage exists.
pub const CUSTOM_NAME_MAX_LENGTH: usize = 100;

/// One TRUST-derived event for a tracked train, as `trust-consumer` posts
/// it to `POST /private/train-events`. Carries both the raw event (for the
/// immutable log, `train_movement_events`) and trust-consumer's own
/// derived current-state fields (for `train_current_state`) in the same
/// message -- denormalize-on-write, per this plan's Global Constraints.
///
/// `resolved_train_uid`/`resolved_train_id` are only `Some` on the one
/// message that resolves a pending pin (i.e. the Activation-derived
/// event); every subsequent event for the same tracked train carries them
/// as `None`, since the binding doesn't change again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrainMovementEventMessage {
    pub tracked_train_id: i64,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_train_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_train_id: Option<String>,
    /// The resolved train's own identity date: the CIF running date its
    /// origin departure falls on, from the claimed Activation's
    /// `tp_origin_timestamp` (Repeater Signal M7 leftover, 2026-09-27).
    /// Only ever `Some` alongside `resolved_train_uid`, on the resolving
    /// message. `api`'s `flip_legacy_resolution` keys a newly created
    /// `trains` row on it instead of the subscription's own `service_date`,
    /// which for a pin at an intermediate stop after midnight on a train
    /// that left its origin before midnight is the NEXT day -- a different
    /// real train. Optional on the wire: a message from an older
    /// trust-consumer (or one with no parked Activation) omits it, and `api`
    /// then falls back to the subscription's `service_date` as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_date: Option<NaiveDate>,

    pub dedup_key: String,
    pub msg_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_stanox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_crs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_timestamp: Option<DateTime<Utc>>,
    /// TRUST's public-timetable (GBTT) time for this movement
    /// (`gbtt_timestamp`), where `planned_timestamp` is the working-timetable
    /// one. `None` for a pass or another non-public event (TRUST sends it
    /// empty), and on a message from an older consumer. Stored as
    /// `train_movement_events.gbtt_timestamp`, the baseline the public delay
    /// (`common::public_delay`, `delayBasis: "public"`) is measured against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gbtt_timestamp: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_timestamp: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation_status: Option<String>,
    /// The platform an AUTOMATIC (berth-derived) arrival or departure
    /// reports, from `trust_schema::schema::movement_reported_platform`
    /// (DS-180); `None` otherwise. Stored as
    /// `train_movement_events.platform`. Optional on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    pub raw_body: serde_json::Value,

    // Derived current-state fields, computed by trust-consumer (Tasks
    // 11-12) and written straight through to train_current_state.
    pub status: String, // "awaiting_activation" | "en_route" | "cancelled" | "completed"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reported_location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_minutes: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_calling_point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_next: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_source: Option<String>, // "trust-propagated", set by trust-consumer.
                                    // "darwin-estimated" is only ever
                                    // produced at read time (Task 6), never
                                    // written back by trust-consumer.
}

/// One row's worth of data for `trust_event_backlog`
/// (docs/superpowers/plans/2026-09-05-trust-event-backlog-plan.md) --
/// the wire shape `trust-backlog-consumer` POSTs in batches to `api`'s
/// `/private/trust-event-backlog` route. Deliberately NOT
/// `TrainMovementEventMessage`: that type carries `tracked_train_id`/
/// `resolved_train_uid`/`resolved_train_id`/derived-current-state
/// fields this table has no equivalent of (it isn't scoped to any one
/// pin), and this type carries `crs`/`service_date` fields
/// `TrainMovementEventMessage` has no use for. Sharing one struct
/// between two genuinely different wire shapes would mean every field
/// on it is `Option`-everything and meaningless for whichever message
/// kind doesn't use it -- two distinct types are clearer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustBacklogEventMessage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub train_uid: Option<String>,
    pub train_id: String,
    pub service_date: NaiveDate,
    pub msg_type: String, // "0001" | "0002" | "0003" only, see the plan's Global Constraints
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>, // "ARRIVAL" | "DEPARTURE" only, Movement rows
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_timestamp: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_timestamp: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_minutes: Option<i32>,
    pub dedup_key: String,
    /// TRUST's public-timetable time (`gbtt_timestamp`) for a Movement,
    /// under the same timestamp correction as `planned_timestamp`. `None`
    /// for a pass, an empty GBTT time, and every non-Movement row. Carried
    /// through to `train_movement_events.gbtt_timestamp`, which the public
    /// delay (`delayBasis: "public"`) is measured against. Optional on the
    /// wire both ways, so an older consumer or `api` interoperates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gbtt_timestamp: Option<DateTime<Utc>>,
    /// The platform a Movement reports, as on
    /// [`TrainMovementEventMessage::platform`] (DS-180). Stored as
    /// `trust_event_backlog.platform` and replayed onto
    /// `train_movement_events.platform` when the train is matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// The raw TRUST STANOX a Movement reports, kept whether or not
    /// `stanox_crs` maps it (DS-830). `crs` is `None` when the STANOX is
    /// unmapped or ambiguous; this carries the code itself, so the row is
    /// stored and labelled rather than dropped. Stored as
    /// `trust_event_backlog.loc_stanox` and replayed onto
    /// `train_movement_events.loc_stanox`. `None` for every non-Movement
    /// row and for a message from a consumer that predates the field.
    /// Optional on the wire both ways, so an older consumer or `api`
    /// interoperates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_stanox: Option<String>,
}

/// Response body of `POST /private/trust-event-backlog`, shared by `api`
/// (which serializes it) and `trust-backlog-consumer` (which reads it).
/// Since DB2-2 `POST /private/train-events` answers in the same shape too,
/// read by `trust-consumer` (`index` is then a position in the posted
/// `TrainMovementEventMessage` batch).
///
/// `upserted` is the field the route has always returned. `rejected` was
/// added later and lists the rows `api` refused because of a *data* error
/// (a constraint violation or invalid input: Postgres SQLSTATE classes 23
/// and 22). Those rows can never succeed on a retry, so the route still
/// answers 200 and inserts every other row in the batch. A consumer built
/// before `rejected` existed ignores the field and ACKs the batch; `api`
/// logs and counts each rejected row itself, so nothing is lost silently
/// even then. `#[serde(default)]` keeps a new consumer compatible with an
/// older `api` that sends only `upserted`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustBacklogIngestResponse {
    pub upserted: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<RejectedTrustBacklogRow>,
}

/// One row `api` refused from a `/private/trust-event-backlog` batch. See
/// [`TrustBacklogIngestResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedTrustBacklogRow {
    /// Position of the row in the posted batch.
    pub index: usize,
    pub dedup_key: String,
    /// Five-character Postgres SQLSTATE, e.g. `23514`.
    pub sqlstate: String,
    /// Condition name for `sqlstate`, e.g. `check_violation`. Drawn from
    /// a fixed set, so it is safe to use as a metric label.
    pub reason: String,
    /// The violated constraint, when Postgres reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraint: Option<String>,
    /// Postgres's own error message.
    pub message: String,
}

#[cfg(test)]
mod trust_backlog_event_message_tests {
    use super::*;

    /// `gbtt_timestamp` travels on the `/private/trust-event-backlog` wire,
    /// and a body from a consumer that predates the field still parses
    /// (as `None`), so the two services can deploy in either order.
    #[test]
    fn gbtt_timestamp_round_trips_and_is_optional_on_the_wire() {
        let body = serde_json::json!({
            "crs": "WAT",
            "train_id": "221832406",
            "service_date": "2026-08-28",
            "msg_type": "0003",
            "event_type": "DEPARTURE",
            "planned_timestamp": "2026-08-28T18:32:00Z",
            "actual_timestamp": "2026-08-28T18:33:00Z",
            "gbtt_timestamp": "2026-08-28T18:31:00Z",
            "dedup_key": "k",
        });
        let event: TrustBacklogEventMessage = serde_json::from_value(body.clone()).unwrap();
        assert_eq!(
            event.gbtt_timestamp,
            Some("2026-08-28T18:31:00Z".parse().unwrap())
        );
        assert_eq!(serde_json::to_value(&event).unwrap(), body);

        let mut older = body;
        older.as_object_mut().unwrap().remove("gbtt_timestamp");
        let event: TrustBacklogEventMessage = serde_json::from_value(older).unwrap();
        assert_eq!(event.gbtt_timestamp, None);
    }

    /// `loc_stanox` (DS-830) is optional on the wire both ways: a body from
    /// a consumer that predates it parses as `None` and a `None` is not
    /// serialized, so old and new services interoperate in either order; a
    /// body that carries it, with no `crs` (an unmapped STANOX), round-trips.
    #[test]
    fn loc_stanox_round_trips_and_is_optional_on_the_wire() {
        let old = serde_json::json!({
            "crs": "WAT",
            "train_id": "221832406",
            "service_date": "2026-08-28",
            "msg_type": "0003",
            "event_type": "DEPARTURE",
            "dedup_key": "k",
        });
        let event: TrustBacklogEventMessage = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(event.loc_stanox, None);
        assert_eq!(serde_json::to_value(&event).unwrap(), old);

        let unmapped = serde_json::json!({
            "train_id": "221832406",
            "service_date": "2026-08-28",
            "msg_type": "0003",
            "event_type": "ARRIVAL",
            "dedup_key": "k2",
            "loc_stanox": "87701",
        });
        let event: TrustBacklogEventMessage = serde_json::from_value(unmapped.clone()).unwrap();
        assert_eq!(event.crs, None);
        assert_eq!(event.loc_stanox.as_deref(), Some("87701"));
        assert_eq!(serde_json::to_value(&event).unwrap(), unmapped);
    }
}

/// One TRUST reason code, the wire shape `trust-backlog-consumer` POSTs in
/// batches to `api`'s `/private/train-reasons` route (stored in
/// `train_reasons`, see `api::data::train_reasons`). Sent for every `0002`
/// Cancellation (its `canx_reason_code`), `0005` Reinstatement and `0006`
/// Change of Origin (its `reason_code`); `reason_code` is empty when the
/// message carries none, which a `0005` never does (DS-181).
///
/// Deliberately its own type and route, not a field on
/// [`TrustBacklogEventMessage`]: `0006` has no place in the backlog table
/// or its replay, and a reason is enrichment, so it must never hold up the
/// backlog batch it arrived in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrainReasonMessage {
    /// TRUST's 10-character train id.
    pub train_id: String,
    /// Known once the consumer has seen this train's Activation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub train_uid: Option<String>,
    /// Derived exactly as the same message's backlog row's `service_date`.
    pub service_date: NaiveDate,
    /// `"0002"`, `"0005"` or `"0006"`.
    pub msg_type: String,
    /// The delay attribution code, or `""` when there is none.
    pub reason_code: String,
    /// `0002` only: `"AT ORIGIN"`, `"EN ROUTE"`, `"ON CALL"` or `"OUT OF PLAN"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canx_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loc_stanox: Option<String>,
    /// `canx_timestamp` (`0002`), `reinstatement_timestamp` (`0005`) or
    /// `dep_timestamp` (`0006`), corrected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_at: Option<DateTime<Utc>>,
}

/// What `trust-consumer` needs to know about each active tracked train:
/// pending pins to attempt resolving, and already-resolved ones to
/// recognize incoming TRUST messages against, after a restart or on its
/// periodic reload (see Task 14). "Active" excludes `completed`/`cancelled`
/// rows in `train_current_state` and `unresolved` rows in `tracked_trains`
/// -- there is nothing further for trust-consumer to do with either.
///
/// Lives here rather than in `crates/api/src/data/train_tracking.rs`
/// (where the brief's ingest-route return type is otherwise defined)
/// because `trust-consumer` (Task 14), which has no direct DB access,
/// deserializes this exact struct from the JSON `GET
/// /private/tracked-trains` returns — the same `snake_case`,
/// `Serialize + Deserialize`, no-`sqlx::FromRow` wire-type convention
/// already used by `TrainMovementEventMessage` above. `crates/api`'s
/// `list_active_tracked_trains` still queries Postgres directly; it maps
/// its result rows into this type rather than deriving `sqlx::FromRow` on
/// it, since `crates/common` has no `sqlx` dependency.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedTrainRef {
    pub id: i64,
    pub service_date: NaiveDate,
    /// `None` for an NR-primary subscription (Task 20's
    /// `POST /Train/by-uid/{uid}/{date}/track`) whose `trains` row has no
    /// schedule data yet -- the design spec's own accepted §1 gap. A
    /// legacy CRS+time pin (`POST /Train/track`) always has `Some` here;
    /// `validate_pin` still enforces that upstream, unchanged.
    pub pin_origin_crs: Option<String>,
    /// See `pin_origin_crs`'s own doc comment -- same `None`-for-NR-primary,
    /// `Some`-for-legacy contract.
    pub pin_scheduled_departure: Option<DateTime<Utc>>,
    pub resolution_status: String,
    pub train_uid: Option<String>,
    pub train_id: Option<String>,
    /// The shared `trains` row this subscription points at, if any (Task
    /// 1's `tracked_trains.trains_id`). Lets trust-consumer key its new
    /// forwarding-queue writes (Task 17) without a second round-trip.
    pub trains_id: Option<i64>,
    /// The shared `trains` row's own known final/terminus CRS
    /// (`trains.destination_crs`), if a schedule has ever matched it.
    /// `None` whenever `trains_id` is `None`, or the matched schedule's
    /// terminus TIPLOC never resolved to a CRS. Lets `trust-consumer`
    /// recognize a confirmed terminus ARRIVAL
    /// (`trust_schema::journey::apply_movement`'s `destination_crs` param)
    /// without a second round-trip, mirroring `trains_id`'s own reasoning
    /// above.
    pub destination_crs: Option<String>,
}

/// A lightweight forwarding signal from trust-consumer to notifier
/// (docs/superpowers/specs/2026-09-06-shared-train-identity-design.md §3)
/// -- deliberately minimal, a signal not a data store: notifier's own
/// unchanged cooldown/escalation logic (`train_current_state`,
/// `train_notification_state`) is still the sole gatekeeper for whether a
/// push is actually sent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrainForwardSignalMessage {
    pub trains_id: i64,
    pub event_summary: String,
    /// Makes the signal idempotent (ingest architecture plan 3b.3): a
    /// signal whose key is already queued is skipped, so a redelivered
    /// `movement-events` entry raises one signal, not two. trust-consumer
    /// sends `<trains_id>:<dedup_key of the movement that raised it>`.
    /// `None` (an older trust-consumer, which omits it) appends as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_key: Option<String>,
}

/// Reference data for a station, as published by the station-reference feed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationReference {
    pub crs: String,
    pub name: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub station_operator: Option<String>,
    /// JSONB passthrough — schema not modeled further here.
    pub accessibility: serde_json::Value,
}

/// One resolved STANOX->CRS row, as `crates/schedule-reference` derives it
/// from a CIF SCHEDULE delivery's `TI`/`A` records and POSTs it to
/// `api`'s `/private/stanox-crs`, and as `trust-consumer` GETs the full
/// current table back. See
/// docs/superpowers/specs/2026-09-01-schedule-ingest-stanox-crs-table-design.md
/// Decision 2 for the schema and the disambiguation policy that produced
/// each row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StanoxCrsRecord {
    pub stanox: String,
    pub crs: String,
    pub tiploc: String,
    pub station_name: String,
    /// Which `schedule_feed_ingests.sequence` this row was last derived
    /// from -- provenance a live source benefits from that the static CSV
    /// never needed.
    pub source_sequence: i32,
    /// Raw minimum-change-time minutes from the matching MSN `A` record,
    /// or `None` if no MSN record matched this TIPLOC at all -- see
    /// docs/superpowers/plans/2026-09-22-dynamic-trip-planning-phase1-cif-interchange-ingestion-plan.md's
    /// Judgment Call 3 for why this is never defaulted/sentinel-resolved
    /// here. `#[serde(default)]` so a `stanox_crs` publish from a
    /// not-yet-upgraded `schedule-reference` build still deserializes (as
    /// `None`, the same "assume the older, narrower shape" posture
    /// `CallingPoint::day_offset`'s own `#[serde(default)]` establishes for
    /// an analogous additive field).
    #[serde(default)]
    pub change_time_minutes: Option<i32>,
}

/// One directly-resolved TIPLOC->CRS row: the TIPLOC-primary sibling of
/// [`StanoxCrsRecord`], as `crates/schedule-reference` derives it via
/// `parser::resolve_tiploc_crs` and POSTs to `api`'s
/// `/private/tiploc-crs`. Unlike `StanoxCrsRecord`, this crosswalk keeps
/// EVERY TIPLOC with its own resolvable CRS as its own row -- no
/// STANOX-based grouping or "one row per STANOX" exclusion -- so a real
/// station whose STANOX is shared by more than one genuine calling-point
/// TIPLOC (e.g. Vauxhall's `VAUXHLM`/`VAUXHLW`, both CRS `VXH`; Clapham
/// Junction's `CLPHMJM`/`CLPHMJW`, both CRS `CLJ`) has a row for EACH of
/// them, not just whichever one `StanoxCrsRecord`'s STANOX-level
/// disambiguation happened to keep. See
/// docs/superpowers/plans/2026-09-24-tiploc-crs-crosswalk-plan.md and
/// `crates/api/src/data/journey.rs`'s `tiploc_key` doc comment ("What this
/// does NOT fix" item 1) for the gap this closes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TiplocCrsRecord {
    pub tiploc: String,
    pub crs: String,
    pub station_name: String,
    pub stanox: String,
    pub source_sequence: i32,
    #[serde(default)]
    pub change_time_minutes: Option<i32>,
}

/// How a [`TiplocLocationRecord`]'s `parent_crs` was found. See
/// docs/superpowers/specs/2026-10-06-tiploc-locations-design.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParentSource {
    /// The TIPLOC's own `TI`/MSN code is a station's CRS (an MSN
    /// subsidiary record, e.g. `BANSBUS` -> `BAD`).
    SameTiploc,
    /// The nearest station by MSN grid reference, within 400 m.
    Nearest,
    /// `crates/common/reference-data/tiploc-parent-stations.csv`.
    Curated,
}

impl ParentSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ParentSource::SameTiploc => "same_tiploc",
            ParentSource::Nearest => "nearest",
            ParentSource::Curated => "curated",
        }
    }
}

/// One TIPLOC's location identity, as `crates/schedule-reference` derives
/// it from a CIF delivery's `TI` records, its MSN `A` records and the
/// delivery's own service mix, and POSTs to `api`'s
/// `/private/tiploc-locations` (table `tiploc_locations`). Every `TI` record
/// gets one, stations included, so a TIPLOC with no CRS still has a name.
///
/// Deliberately a separate product from [`TiplocCrsRecord`]: `tiploc_crs`
/// feeds the planner's interchange data and the CRS crosswalks, and a bus
/// stop must not become a "station" there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TiplocLocationRecord {
    pub tiploc: String,
    pub location_type: location_naming::LocationType,
    /// Title-cased place name (`Heathrow Terminal 3`).
    pub name: String,
    /// Passenger-facing label (`Heathrow Terminal 3 (bus stop)`).
    pub display_name: String,
    /// The raw `TI` description (26 characters, upper case).
    pub ti_name: Option<String>,
    /// The `TI` record's own CRS field, when set.
    pub ti_crs: Option<String>,
    /// The `TI` STANOX; `None` for blank or `00000`.
    pub stanox: Option<String>,
    /// The MSN `A` record's station name, when this TIPLOC has one.
    pub msn_name: Option<String>,
    /// The MSN `A` record's 3-letter code (a CRS for a station, an
    /// MSN-only code such as `SAO` for a bus stop).
    pub msn_code: Option<String>,
    /// OSGB36 grid reference in metres, from the MSN record (which carries
    /// it to 100 m); `None` when absent or a placeholder.
    pub msn_easting: Option<i32>,
    pub msn_northing: Option<i32>,
    /// The MSN interchange status digit (0-3; 9 = a subsidiary TIPLOC).
    pub msn_interchange: Option<i32>,
    /// The station this stop belongs to or stands next to.
    pub parent_crs: Option<String>,
    pub parent_source: Option<ParentSource>,
    /// Grid distance to `parent_crs`'s MSN reference, when both are known.
    pub parent_distance_m: Option<i32>,
    /// Calls (timed stops) by rail, bus and ship services, and rail passes,
    /// over every schedule in the delivery.
    pub rail_calls: i32,
    pub rail_passes: i32,
    pub bus_calls: i32,
    pub ship_calls: i32,
    pub source_sequence: i32,
}

/// One resolved CIF `ALF` fixed-link row, as published between
/// `crates/schedule-reference` (writer, `POST /private/fixed-links`) and
/// `crates/api` (reader/storage). `from_crs`/`to_crs` are CRS codes, not
/// TIPLOCs -- ALF's own identifier space (see
/// `crates/schedule-reference/src/alf.rs`'s module doc). See
/// docs/superpowers/specs/2026-09-22-dynamic-trip-planning-design.md §0.4.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FixedLinkRecord {
    pub mode: String,
    pub from_crs: String,
    pub to_crs: String,
    pub minutes: i32,
    /// Raw "HHMM", 4 ASCII digits -- see `alf::ParsedFixedLink`'s own doc
    /// comment for why this is not a parsed time type.
    pub valid_from: String,
    pub valid_to: String,
    /// Raw 7-char '0'/'1' bitmask, Monday-first.
    pub days_mask: String,
    pub source_sequence: i32,
}

/// Reference data for a Train Operating Company, as published by the
/// TOC-reference feed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TocReference {
    pub atoc_code: String,
    pub name: String,
    pub legal_name: String,
    pub atoc_member: Option<bool>,
    pub station_operator: Option<bool>,
}

/// Sample-derived delay/cancellation/skipped-stop stats for a line, computed
/// from LDBWS `StationSample`s independently of whether the line also has an
/// incident-derived status. Informational only — never used to change a
/// `LineStatus.severity` that came from an incident. `avg_delay_minutes`
/// is averaged over non-cancelled ("running") sampled departures only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SampleStats {
    pub total: usize,
    pub delayed: usize,
    pub cancelled: usize,
    pub skipped: usize,
    pub avg_delay_minutes: f64,
}

/// Why a line's `sample_stats` is (or isn't) populated this cycle -- see
/// docs/superpowers/specs/2026-09-01-line-status-sample-coverage-design.md
/// Decision 2. Answers only the single-cycle "did any configured sample
/// station have live departure data to look at at all" question --
/// deliberately does NOT distinguish "genuinely quiet" from "structurally
/// under-sampled" (both collapse into `BelowThreshold`; that distinction
/// needs a pattern over many cycles, which is `line_status_daily_stats`'s
/// `sample_cycles`'s job, not a single cycle's -- see this plan's Not in
/// this plan section), and does NOT distinguish "no row" from "row present
/// but stale" (that is 2026-08-31-sample-data-availability-design.md's
/// still-open, separate `stationSamples`-on-`/public/freshness` proposal).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum SampleAvailability {
    /// None of this line's `sample_stations` had a `StationSample` row in
    /// this cycle's load at all (`samples.get(crs).is_none()` for every
    /// configured station). A real, currently-invisible signal -- a
    /// polling gap, a brand-new custom line never yet polled, or a
    /// widespread LDBWS outage.
    NoCoverage,
    /// At least one configured station had a row, but the operator-filtered
    /// relevant-departure count fell below `min_sample_size`.
    BelowThreshold { observed: usize, required: i64 },
    /// At or above threshold; the real `SampleStats` this cycle produced is
    /// also carried, unchanged, on `LineStatus.sample_stats` -- not
    /// duplicated a second time on the wire (see `crates/api/src/render.rs`,
    /// Task 4).
    Available(SampleStats),
}

impl SampleAvailability {
    /// `#[serde(default = ...)]` shim for deserializing `line_status_history`
    /// rows written before this field existed. `write_line_status` itself
    /// always writes a freshly computed value -- this default is a
    /// read-compat fallback, not a real "unknown" state.
    pub fn no_coverage_default() -> Self {
        SampleAvailability::NoCoverage
    }

    /// Extracts the `Available` payload, if any -- kept for the two call
    /// sites below that still want the old `Option<SampleStats>` shape
    /// internally, so `relevant_departures`/`stats_from_departures` don't
    /// need a second return channel added just for this.
    pub fn sample_stats(&self) -> Option<SampleStats> {
        match self {
            SampleAvailability::Available(stats) => Some(stats.clone()),
            _ => None,
        }
    }
}

/// Why `full_coverage_stats` is (or isn't) populated -- the full-coverage
/// analog of `SampleAvailability`, deliberately a SIBLING type, not a
/// reuse of it. `SampleAvailability::BelowThreshold` encodes an
/// LDBWS-specific station-count threshold with no honest full-coverage
/// analog: a dedicated TRUST/schedule consumer either has resolved this
/// line's service population for the current window, or it hasn't --
/// there is no "too few observed, raise the threshold" state once every
/// scheduled service is structurally in view. See
/// docs/superpowers/specs/2026-09-03-full-coverage-metrics-transition-design.md
/// Decision 1 for the full reasoning (a since-deleted producer, the DLR
/// pilot's per-trip resolution warm-up, was once forced into
/// `SampleAvailability::BelowThreshold`; this type exists so a
/// wider-blast-radius producer doesn't repeat that compromise).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum FullCoverageAvailability {
    /// No full-coverage producer exists for this line at all -- either
    /// Option B has never shipped, or it has shipped but this specific
    /// line has not been enabled for it yet (see `LineDefinition::full_coverage_enabled`).
    /// The default, and the ONLY value this type can take until both are
    /// true.
    NotEnabled,
    /// Enabled for this line, but the consumer has not yet resolved a
    /// population for the current window this cycle -- a fresh
    /// deployment, a consumer outage, or (structurally different from
    /// LDBWS's per-cycle immediacy) TRUST resolution lag: a scheduled
    /// service with no Activation/Movement event seen yet, which this
    /// cycle cannot distinguish from "hasn't run yet."
    Pending,
    /// Resolved: every scheduled service on this line for the current
    /// window has been matched against real TRUST movement data. The
    /// payload is NOT duplicated a second time on the wire -- see
    /// `crates/api/src/render.rs`, mirroring `SampleAvailability::Available`'s
    /// own established precedent.
    Available(SampleStats),
}

impl FullCoverageAvailability {
    /// `#[serde(default = ...)]` shim for deserializing `LineStatus` rows
    /// written before this field existed -- the exact same read-compat
    /// role `SampleAvailability::no_coverage_default` plays for its
    /// sibling field. Every real writer computes a fresh value; this
    /// default is a read-compat fallback, not a real "unknown" state.
    pub fn not_enabled_default() -> Self {
        FullCoverageAvailability::NotEnabled
    }

    /// Extracts the `Available` payload, if any -- mirrors
    /// `SampleAvailability::sample_stats`'s own accessor shape.
    pub fn full_coverage_stats(&self) -> Option<SampleStats> {
        match self {
            FullCoverageAvailability::Available(stats) => Some(stats.clone()),
            _ => None,
        }
    }
}

/// One `full_coverage_line_stats` row -- the per-line counterpart of
/// `common::StationFullCoverageSample` (owned by a different plan). Posted
/// by `full-coverage-consumer` to `POST /private/full-coverage-stats`;
/// read by `aggregator` via a direct SQL query
/// (`crates/aggregator/src/queries.rs::load_full_coverage_line_stats`,
/// NOT over HTTP -- see
/// docs/superpowers/plans/2026-09-04-option-b-live-consumer-plan.md's
/// Correction 1). `snake_case` field names -- a private producer payload
/// between this app's own crates, not a public wire type (see that plan's
/// Global Constraints).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullCoverageLineStatsRow {
    pub line_id: String,
    pub service_date: NaiveDate,
    pub availability: String, // "pending" | "available"
    pub stats: SampleStats,
    /// The producer does not hold every event of `service_date` for this
    /// line (it started mid-day and could not replay the day's start), so
    /// unseen services are left out rather than counted as cancelled and the
    /// row never reads "available". `#[serde(default)]` for version skew in
    /// both directions: an older `full-coverage-consumer` omits it (read as
    /// `false`, its historical meaning), and an older `api` ignores it.
    #[serde(default)]
    pub partial: bool,
    /// The windowed-stats breakdown (`stats_version` 2): explicit vs
    /// presumed cancellations, pending and unobserved trains. `None` from a
    /// consumer with `FULL_COVERAGE_WINDOWED_STATS` off (and never
    /// serialized then, so that body is exactly what it always was); an
    /// older `api` ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakdown: Option<FullCoverageWindowCounts>,
    /// `None` (read as 1, the whole-population method) or
    /// `full_coverage_window::FULL_COVERAGE_STATS_VERSION`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats_version: Option<u16>,
}

#[cfg(test)]
mod full_coverage_availability_tests {
    use super::*;

    #[test]
    fn wire_tags_match_the_design_spec() {
        assert_eq!(
            serde_json::to_value(FullCoverageAvailability::NotEnabled).unwrap(),
            serde_json::json!({"state": "not-enabled"})
        );
        assert_eq!(
            serde_json::to_value(FullCoverageAvailability::Pending).unwrap(),
            serde_json::json!({"state": "pending"})
        );
    }

    #[test]
    fn available_case_tags_as_available() {
        // Unlike render.rs's hand-built wire JSON (which deliberately omits
        // the SampleStats payload -- see full_coverage_availability_json's
        // own test), this crate's raw internally-tagged serde
        // representation DOES flatten SampleStats's fields into the same
        // object alongside "state": "available" -- that's how serde's
        // `#[serde(tag = ...)]` works for a newtype variant, and matches
        // `SampleAvailability::Available`'s identical raw shape. The
        // no-duplication guarantee is a render.rs wire-shape property, not
        // a raw-serialization one -- asserted there instead.
        let stats = SampleStats {
            total: 5,
            delayed: 1,
            cancelled: 0,
            skipped: 0,
            avg_delay_minutes: 2.0,
        };
        let value = serde_json::to_value(FullCoverageAvailability::Available(stats)).unwrap();
        assert_eq!(value["state"], "available");
        assert_eq!(value["total"], 5);
    }

    #[test]
    fn not_enabled_default_returns_not_enabled() {
        assert_eq!(
            FullCoverageAvailability::not_enabled_default(),
            FullCoverageAvailability::NotEnabled
        );
    }

    #[test]
    fn full_coverage_stats_accessor_extracts_only_the_available_variant() {
        assert_eq!(
            FullCoverageAvailability::NotEnabled.full_coverage_stats(),
            None
        );
        assert_eq!(
            FullCoverageAvailability::Pending.full_coverage_stats(),
            None
        );
        let stats = SampleStats {
            total: 5,
            delayed: 1,
            cancelled: 0,
            skipped: 0,
            avg_delay_minutes: 2.0,
        };
        assert_eq!(
            FullCoverageAvailability::Available(stats.clone()).full_coverage_stats(),
            Some(stats)
        );
    }

    #[test]
    fn a_pre_change_line_status_json_with_no_full_coverage_keys_deserializes_with_defaults() {
        // Read-compat: a LineStatus JSON blob recorded before these two
        // fields existed (line_status_history rows, most concretely) must
        // still deserialize, with full_coverage_availability defaulting to
        // NotEnabled and full_coverage_stats to None -- the same
        // read-compat contract SampleAvailability::no_coverage_default
        // documents for its sibling field, exercised here for real against
        // the whole LineStatus struct.
        let json = serde_json::json!({
            "severity": 10,
            "reason": "Good Service",
            "validity": {"from_date": "2026-09-03T00:00:00Z", "to_date": null, "is_now": true},
            "data_quality": "knowledgebase",
            "sample_availability": {"state": "no-coverage"}
        });
        let status: LineStatus =
            serde_json::from_value(json).expect("pre-change LineStatus row must still parse");
        assert_eq!(status.full_coverage_stats, None);
        assert_eq!(
            status.full_coverage_availability,
            FullCoverageAvailability::NotEnabled
        );
    }
}

#[cfg(test)]
mod sample_availability_tests {
    use super::*;

    #[test]
    fn wire_tags_match_the_design_spec() {
        assert_eq!(
            serde_json::to_value(SampleAvailability::NoCoverage).unwrap(),
            serde_json::json!({"state": "no-coverage"})
        );
        assert_eq!(
            serde_json::to_value(SampleAvailability::BelowThreshold {
                observed: 2,
                required: 3
            })
            .unwrap(),
            serde_json::json!({"state": "below-threshold", "observed": 2, "required": 3})
        );
    }

    #[test]
    fn sample_stats_accessor_extracts_only_the_available_variant() {
        assert_eq!(SampleAvailability::NoCoverage.sample_stats(), None);
        assert_eq!(
            SampleAvailability::BelowThreshold {
                observed: 0,
                required: 3
            }
            .sample_stats(),
            None
        );
        let stats = SampleStats {
            total: 5,
            delayed: 1,
            cancelled: 0,
            skipped: 0,
            avg_delay_minutes: 2.0,
        };
        assert_eq!(
            SampleAvailability::Available(stats.clone()).sample_stats(),
            Some(stats)
        );
    }
}

/// A user-defined line (see the `custom_lines` table in the `api` crate).
/// Deliberately a much smaller shape than `LineDefinition` — no segments,
/// match keywords, or severity overrides; those encode official-line route
/// topology and threshold tuning that doesn't apply to an arbitrary
/// user-picked station set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomLine {
    pub id: String,
    pub name: String,
    pub operators: Vec<String>,
    /// Ordered CRS codes. Every station here is also used as an LDBWS
    /// sample station — a custom line has no separate concept of "route
    /// station" vs "station to poll for delay data."
    pub stations: Vec<String>,
    #[serde(default)]
    pub headcode_prefixes: Vec<String>,
    #[serde(default)]
    pub destination_crs_filter: Vec<String>,
}

impl From<CustomLine> for LineDefinition {
    /// The operators become the codes the catalogue and the live boards use
    /// ([`station_resolver::effective_operator`]), each once. The form offers
    /// `LN` (London Northwestern Railway) and `WM` (West Midlands Railway),
    /// but both brands' trains and catalogue lines are `LM`: a line saved
    /// with either got no operator-wide notice and no delay figures.
    fn from(c: CustomLine) -> Self {
        let mut operators: Vec<String> = Vec::with_capacity(c.operators.len());
        for code in &c.operators {
            let code = station_resolver::effective_operator(code).to_ascii_uppercase();
            if !operators.contains(&code) {
                operators.push(code);
            }
        }
        LineDefinition {
            id: c.id,
            name: c.name,
            mode: "national-rail".to_string(),
            category: "custom".to_string(),
            operators,
            stations: c
                .stations
                .iter()
                .map(|crs| Station {
                    crs: crs.clone(),
                    tiploc: None,
                    role: Station::default_role(),
                    segment: None,
                })
                .collect(),
            sample_stations: c.stations,
            match_keywords: vec![],
            excluded_keywords: vec![],
            severity_overrides: HashMap::new(),
            destination_crs_filter: c.destination_crs_filter,
            headcode_prefixes: c.headcode_prefixes,
            // A user-defined line is never a full-coverage rollout
            // candidate -- that catalogue is curated by this repo, not by
            // an end user picking arbitrary stations.
            full_coverage_enabled: false,
            pass_through: Vec::new(),
            crs_aliases: BTreeMap::new(),
            trunk_for: Vec::new(),
            // A user's own line is theirs from the moment they make it.
            opens: None,
        }
    }
}

// --- Aggregator thresholds (ported from Python config.py DEFAULTS) ---

/// Default thresholds for status derivation. Lines override any subset via
/// `LineDefinition.severity_overrides`. Field names match the keys used in
/// `severity_overrides` TOML tables (e.g. `minor_delays_pct = 0.20`).
#[serde_inline_default]
#[derive(Clone, Deserialize, Debug, PartialEq)]
pub struct Defaults {
    /// A service is "delayed" once its delay exceeds this many minutes.
    #[serde_inline_default(5)]
    pub delay_threshold_minutes: i64,
    /// >25% of sampled services delayed -> Minor Delays.
    #[serde_inline_default(0.25)]
    pub minor_delays_pct: f64,
    /// >50% of sampled services delayed -> Severe Delays.
    #[serde_inline_default(0.50)]
    pub severe_delays_pct: f64,
    /// >25% of sampled services cancelled -> Reduced Service.
    #[serde_inline_default(0.25)]
    pub reduced_service_pct: f64,
    /// >60% of sampled services cancelled -> Part Suspended.
    #[serde_inline_default(0.60)]
    pub part_suspended_pct: f64,
    /// >25% of sampled services skipping a scheduled stop -> Minor Delays.
    /// Independent of `minor_delays_pct` (which only looks at lateness).
    #[serde_inline_default(0.25)]
    pub minor_delays_skip_pct: f64,
    /// >50% of sampled services skipping a scheduled stop -> Severe Delays.
    /// Independent of `severe_delays_pct` (which only looks at lateness).
    #[serde_inline_default(0.50)]
    pub severe_delays_skip_pct: f64,
    /// Unused by the current keyword-only severity classifier; kept for
    /// parity with the Python prototype's `DEFAULTS` dict and any future
    /// use once `IncidentMessage.priority`'s meaning is confirmed.
    #[serde_inline_default(0)]
    pub knowledgebase_severity_floor: i8,
    /// Below this many sampled services, don't infer a status from LDBWS
    /// samples alone.
    #[serde_inline_default(3)]
    pub min_sample_size: i64,
    /// Full coverage's own "delayed" threshold: minutes late at the train's
    /// first calling point on the line (see
    /// `full_coverage_window::FULL_COVERAGE_DELAY_THRESHOLD_MINUTES`).
    #[serde_inline_default(full_coverage_window::FULL_COVERAGE_DELAY_THRESHOLD_MINUTES)]
    pub full_coverage_delay_threshold_minutes: i64,
    /// Below this many evaluable trains in a full-coverage window, the
    /// window never influences severity (LDBWS's `min_sample_size` is a
    /// different knob).
    #[serde_inline_default(6)]
    pub full_coverage_min_sample_size: i64,
    /// A full-coverage tier also needs at least this many affected trains
    /// (so "2 of 6 late" never reads Minor Delays).
    #[serde_inline_default(3)]
    pub full_coverage_min_affected: i64,
    /// The Severe tiers (Part Suspended, Severe Delays) of a full-coverage
    /// window also need at least this many affected trains (user decision,
    /// 2026-10-02): with the 3-minute "late" threshold, "3 of 6 trains 3+
    /// minutes late" fired Severe on 3.5% of judgeable windows in shadow.
    /// The lower tiers keep `full_coverage_min_affected`.
    #[serde_inline_default(full_coverage_window::FULL_COVERAGE_SEVERE_MIN_AFFECTED)]
    pub full_coverage_severe_min_affected: i64,
    /// Rule A (user decision, 2026-10-02): a full-coverage window below
    /// `full_coverage_min_sample_size` reads Part Suspended when every
    /// evaluable train, and at least this many, was explicitly cancelled
    /// (`full_coverage_window::sparse_all_cancelled`). 0 turns it off.
    #[serde_inline_default(full_coverage_window::FULL_COVERAGE_SPARSE_MIN_CANCELLED)]
    pub full_coverage_sparse_min_cancelled: i64,
}

impl Default for Defaults {
    #[expect(
        clippy::expect_used,
        reason = "every Defaults field has a serde default, so an empty table parses"
    )]
    fn default() -> Self {
        toml::from_str("")
            .expect("Defaults must deserialize from an empty TOML table via serde_inline_default")
    }
}

/// Merges a line's `severity_overrides` on top of shared `Defaults`,
/// returning a new `Defaults` with any recognized keys overridden. Unknown
/// keys are ignored (there's no field for them to override). Ported from
/// Python's `config.thresholds_for`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::implicit_hasher,
    reason = "thresholds are small whole numbers from the checked-in defaults; callers always use the default hasher"
)]
pub fn thresholds_for(defaults: &Defaults, overrides: &HashMap<String, f64>) -> Defaults {
    let mut merged = defaults.clone();
    for (key, value) in overrides {
        match key.as_str() {
            "delay_threshold_minutes" => merged.delay_threshold_minutes = *value as i64,
            "minor_delays_pct" => merged.minor_delays_pct = *value,
            "severe_delays_pct" => merged.severe_delays_pct = *value,
            "minor_delays_skip_pct" => merged.minor_delays_skip_pct = *value,
            "severe_delays_skip_pct" => merged.severe_delays_skip_pct = *value,
            "reduced_service_pct" => merged.reduced_service_pct = *value,
            "part_suspended_pct" => merged.part_suspended_pct = *value,
            "knowledgebase_severity_floor" => merged.knowledgebase_severity_floor = *value as i8,
            "min_sample_size" => merged.min_sample_size = *value as i64,
            "full_coverage_delay_threshold_minutes" => {
                merged.full_coverage_delay_threshold_minutes = *value as i64;
            }
            "full_coverage_min_sample_size" => merged.full_coverage_min_sample_size = *value as i64,
            "full_coverage_min_affected" => merged.full_coverage_min_affected = *value as i64,
            "full_coverage_severe_min_affected" => {
                merged.full_coverage_severe_min_affected = *value as i64;
            }
            "full_coverage_sparse_min_cancelled" => {
                merged.full_coverage_sparse_min_cancelled = *value as i64;
            }
            _ => {}
        }
    }
    merged
}

/// Shared delayed/cancelled/skipped/avg-delay arithmetic underlying every
/// `SampleStats` computation in this app. `is_skip` is a caller-supplied
/// predicate rather than a fixed membership check, because "skip" means
/// two different, both legitimate things depending on the caller: the
/// line-level caller means "skips a stop somewhere on the line's route"
/// (`line.stations`); the per-(station, operator) caller
/// (docs/superpowers/specs/2026-09-03-per-station-stats-design.md
/// Decision 4) means "skips calling at this specific station"
/// (`skipped_stations.contains(this_crs)`). Only ever evaluated for a
/// non-cancelled departure, matching every existing caller.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts stay far below 2^52, so the f64 ratio is exact"
)]
pub fn compute_sample_stats(
    departures: &[&StationDeparture],
    delay_threshold_minutes: i64,
    is_skip: impl Fn(&StationDeparture) -> bool,
) -> SampleStats {
    let total = departures.len();
    let cancelled = departures.iter().filter(|d| d.is_cancelled).count();
    let delayed = departures
        .iter()
        .filter(|d| !d.is_cancelled && i64::from(d.delay_minutes) >= delay_threshold_minutes)
        .count();
    let skipped = departures
        .iter()
        .filter(|d| !d.is_cancelled && is_skip(d))
        .count();
    let running: Vec<&&StationDeparture> = departures.iter().filter(|d| !d.is_cancelled).collect();
    let avg_delay_minutes = if running.is_empty() {
        0.0
    } else {
        running
            .iter()
            .map(|d| f64::from(d.delay_minutes))
            .sum::<f64>()
            / running.len() as f64
    };

    SampleStats {
        total,
        delayed,
        cancelled,
        skipped,
        avg_delay_minutes,
    }
}

#[cfg(test)]
mod defaults_tests {
    use super::*;

    #[test]
    fn no_overrides_returns_defaults_unchanged() {
        let defaults = Defaults::default();
        let merged = thresholds_for(&defaults, &HashMap::new());
        assert_eq!(merged, defaults);
    }

    #[test]
    // `allow`, not `expect`: clippy 1.99's `float_cmp` no longer fires
    // here, but older toolchains' does (workspace Cargo.toml).
    #[allow(clippy::float_cmp, reason = "the override copies the exact value")]
    fn partial_override_changes_only_named_fields() {
        let defaults = Defaults::default();
        let mut overrides = HashMap::new();
        overrides.insert("minor_delays_pct".to_string(), 0.20);
        overrides.insert("delay_threshold_minutes".to_string(), 4.0);
        let merged = thresholds_for(&defaults, &overrides);
        assert_eq!(merged.minor_delays_pct, 0.20);
        assert_eq!(merged.delay_threshold_minutes, 4);
        assert_eq!(merged.severe_delays_pct, defaults.severe_delays_pct);
        assert_eq!(merged.min_sample_size, defaults.min_sample_size);
    }

    #[test]
    // `allow`, not `expect`: clippy 1.99's `float_cmp` no longer fires
    // here, but older toolchains' does (workspace Cargo.toml).
    #[allow(clippy::float_cmp, reason = "the override copies the exact value")]
    fn every_field_can_be_overridden() {
        let defaults = Defaults::default();
        let mut overrides = HashMap::new();
        overrides.insert("delay_threshold_minutes".to_string(), 10.0);
        overrides.insert("minor_delays_pct".to_string(), 0.30);
        overrides.insert("severe_delays_pct".to_string(), 0.60);
        overrides.insert("minor_delays_skip_pct".to_string(), 0.35);
        overrides.insert("severe_delays_skip_pct".to_string(), 0.65);
        overrides.insert("reduced_service_pct".to_string(), 0.40);
        overrides.insert("part_suspended_pct".to_string(), 0.70);
        overrides.insert("knowledgebase_severity_floor".to_string(), 1.0);
        overrides.insert("min_sample_size".to_string(), 5.0);
        let merged = thresholds_for(&defaults, &overrides);
        assert_eq!(merged.delay_threshold_minutes, 10);
        assert_eq!(merged.minor_delays_pct, 0.30);
        assert_eq!(merged.severe_delays_pct, 0.60);
        assert_eq!(merged.minor_delays_skip_pct, 0.35);
        assert_eq!(merged.severe_delays_skip_pct, 0.65);
        assert_eq!(merged.reduced_service_pct, 0.40);
        assert_eq!(merged.part_suspended_pct, 0.70);
        assert_eq!(merged.knowledgebase_severity_floor, 1);
        assert_eq!(merged.min_sample_size, 5);
    }

    #[test]
    fn unknown_key_is_ignored() {
        let defaults = Defaults::default();
        let mut overrides = HashMap::new();
        overrides.insert("not_a_real_field".to_string(), 42.0);
        let merged = thresholds_for(&defaults, &overrides);
        assert_eq!(merged, defaults);
    }
}

/// Combines several already-computed [`SampleStats`] (one per line) into a
/// single rolled-up `SampleStats` -- the aggregation
/// `api::data::operators::build_rollup` needs to turn "N lines' own
/// representative stats" into "one operator's rollup stats." Weights
/// `avg_delay_minutes` by each input's own running (non-cancelled) count,
/// the same denominator [`compute_sample_stats`] itself averages over, so a
/// multi-line rollup's average agrees with what re-running
/// `compute_sample_stats` over the union of every line's raw departures
/// would have produced -- not a naive unweighted per-line average, which
/// would let a low-volume line's number count as much as a high-volume
/// one's.
///
/// Returns `None` for an empty slice: "no lines had stats to combine" is a
/// real, distinct outcome from "the combined total was zero," and a caller
/// should render the former as "no data" rather than a claimed 0-delay,
/// 0%-cancelled figure.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts stay far below 2^52, so the f64 ratio is exact"
)]
pub fn merge_sample_stats(all: &[SampleStats]) -> Option<SampleStats> {
    if all.is_empty() {
        return None;
    }
    let total: usize = all.iter().map(|s| s.total).sum();
    let delayed: usize = all.iter().map(|s| s.delayed).sum();
    let cancelled: usize = all.iter().map(|s| s.cancelled).sum();
    let skipped: usize = all.iter().map(|s| s.skipped).sum();
    let running = total.saturating_sub(cancelled);
    let avg_delay_minutes = if running == 0 {
        0.0
    } else {
        all.iter()
            .map(|s| s.avg_delay_minutes * s.total.saturating_sub(s.cancelled) as f64)
            .sum::<f64>()
            / running as f64
    };

    Some(SampleStats {
        total,
        delayed,
        cancelled,
        skipped,
        avg_delay_minutes,
    })
}

#[cfg(test)]
// `allow`, not `expect`: clippy 1.99's `float_cmp` no longer fires
// here, but older toolchains' does (workspace Cargo.toml).
#[allow(
    clippy::float_cmp,
    reason = "test code: exact expected values are the point"
)]
mod merge_sample_stats_tests {
    use super::*;

    fn stats(
        total: usize,
        delayed: usize,
        cancelled: usize,
        skipped: usize,
        avg: f64,
    ) -> SampleStats {
        SampleStats {
            total,
            delayed,
            cancelled,
            skipped,
            avg_delay_minutes: avg,
        }
    }

    #[test]
    fn an_empty_slice_is_none() {
        assert_eq!(merge_sample_stats(&[]), None);
    }

    #[test]
    fn a_single_input_is_returned_unchanged() {
        let s = stats(10, 2, 1, 0, 4.5);
        assert_eq!(merge_sample_stats(std::slice::from_ref(&s)), Some(s));
    }

    #[test]
    // `allow`, not `expect`: clippy 1.99's `float_cmp` no longer fires
    // here, but older toolchains' does (workspace Cargo.toml).
    #[allow(
        clippy::float_cmp,
        reason = "the weighted mean of these inputs is exactly 8.0"
    )]
    fn counts_sum_and_avg_delay_is_weighted_by_running_count() {
        // Line A: 8 running (10 total, 2 cancelled), avg delay 10.0.
        // Line B: 2 running (2 total, 0 cancelled), avg delay 0.0.
        // Weighted avg = (8*10.0 + 2*0.0) / 10 = 8.0, NOT the naive
        // unweighted (10.0 + 0.0) / 2 = 5.0 a per-line average would give.
        let a = stats(10, 5, 2, 1, 10.0);
        let b = stats(2, 0, 0, 0, 0.0);
        let merged = merge_sample_stats(&[a, b]).unwrap();
        assert_eq!(merged.total, 12);
        assert_eq!(merged.delayed, 5);
        assert_eq!(merged.cancelled, 2);
        assert_eq!(merged.skipped, 1);
        assert_eq!(merged.avg_delay_minutes, 8.0);
    }

    #[test]
    fn every_input_fully_cancelled_gives_zero_avg_delay_not_a_division_by_zero() {
        let a = stats(3, 0, 3, 0, 0.0);
        let merged = merge_sample_stats(&[a]).unwrap();
        assert_eq!(merged.avg_delay_minutes, 0.0);
    }
}

#[cfg(test)]
// `allow`, not `expect`: clippy 1.99's `float_cmp` no longer fires
// here, but older toolchains' does (workspace Cargo.toml).
#[allow(
    clippy::float_cmp,
    reason = "test code: exact expected values are the point"
)]
mod compute_sample_stats_tests {
    use super::*;

    fn departure(
        delay_minutes: i32,
        is_cancelled: bool,
        skipped_stations: Vec<&str>,
    ) -> StationDeparture {
        StationDeparture {
            service_id: "svc".to_string(),
            operator: "SW".to_string(),
            destination_crs: "WAT".to_string(),
            scheduled: "10:00".to_string(),
            estimated: "10:00".to_string(),
            is_cancelled,
            delay_minutes,
            cancel_reason: if is_cancelled {
                Some("fault".to_string())
            } else {
                None
            },
            delay_reason: None,
            headcode: None,
            skipped_stations: skipped_stations.into_iter().map(str::to_string).collect(),
            platform: None,
            planned_platform: None,
            rsid: None,
            calling_points: Vec::new(),
            mode: None,
        }
    }

    #[test]
    fn empty_input_gives_zeroed_stats_not_nan() {
        let departures: Vec<&StationDeparture> = vec![];
        let stats = compute_sample_stats(&departures, 5, |_| false);
        assert_eq!(stats.total, 0);
        assert_eq!(stats.delayed, 0);
        assert_eq!(stats.cancelled, 0);
        assert_eq!(stats.skipped, 0);
        assert_eq!(stats.avg_delay_minutes, 0.0);
    }

    #[test]
    fn average_delay_excludes_cancelled_departures() {
        // A cancelled departure with a huge delay_minutes value; if it were
        // included in the average, the result would be much higher than 5.0.
        let on_time = departure(0, false, vec![]);
        let ten_late = departure(10, false, vec![]);
        let cancelled_with_huge_delay = departure(500, true, vec![]);
        let departures = vec![&on_time, &ten_late, &cancelled_with_huge_delay];
        let stats = compute_sample_stats(&departures, 5, |_| false);

        assert_eq!(stats.total, 3);
        assert_eq!(stats.cancelled, 1);
        assert_eq!(stats.delayed, 1); // only ten_late clears the threshold
        // average over the two running (non-cancelled) departures: (0 + 10) / 2
        assert_eq!(stats.avg_delay_minutes, 5.0);
    }

    #[test]
    fn cancelled_departure_matching_is_skip_does_not_count_as_skipped() {
        let cancelled_and_skipping = departure(0, true, vec!["EDB"]);
        let departures = vec![&cancelled_and_skipping];
        let stats = compute_sample_stats(&departures, 5, |d| {
            d.skipped_stations.iter().any(|c| c == "EDB")
        });

        assert_eq!(stats.cancelled, 1);
        assert_eq!(stats.skipped, 0);
    }

    #[test]
    fn non_cancelled_departure_matching_is_skip_counts_as_skipped() {
        let skipping = departure(0, false, vec!["EDB"]);
        let departures = vec![&skipping];
        let stats = compute_sample_stats(&departures, 5, |d| {
            d.skipped_stations.iter().any(|c| c == "EDB")
        });

        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn delay_exactly_at_threshold_counts_as_delayed() {
        let exactly_at_threshold = departure(5, false, vec![]);
        let departures = vec![&exactly_at_threshold];
        let stats = compute_sample_stats(&departures, 5, |_| false);

        assert_eq!(stats.delayed, 1);
    }

    #[test]
    fn delay_below_threshold_does_not_count_as_delayed() {
        let below_threshold = departure(4, false, vec![]);
        let departures = vec![&below_threshold];
        let stats = compute_sample_stats(&departures, 5, |_| false);

        assert_eq!(stats.delayed, 0);
    }
}

#[cfg(test)]
mod disruption_impact_type_tests {
    use super::*;

    #[test]
    fn a_pre_change_disruption_json_with_no_impact_type_key_deserializes_to_none() {
        let json = serde_json::json!({
            "category": "RealTime",
            "description": "Signal failure",
            "affected_stops": [],
            "affected_routes": [],
            "source": null
        });
        let disruption: Disruption =
            serde_json::from_value(json).expect("pre-change row must still parse");
        assert_eq!(disruption.impact_type, None);
    }

    #[test]
    fn a_pre_change_disruption_json_with_no_category_key_deserializes_to_unknown() {
        let json = serde_json::json!({
            "description": "Signal failure",
            "affected_stops": [],
            "affected_routes": [],
            "source": null
        });
        let disruption: Disruption =
            serde_json::from_value(json).expect("pre-category-field row must still parse");
        assert_eq!(disruption.category, "Unknown");
    }

    #[test]
    fn impact_type_is_omitted_from_serialized_json_when_none() {
        let disruption = Disruption {
            category: "RealTime".to_string(),
            description: "Signal failure".to_string(),
            affected_stops: vec![],
            affected_routes: vec![],
            source: None,
            impact_type: None,
        };
        let value = serde_json::to_value(&disruption).unwrap();
        assert!(value.get("impact_type").is_none());
    }
}

#[cfg(test)]
mod custom_line_tests {
    use super::*;

    #[test]
    fn a_custom_line_has_the_operator_codes_the_boards_and_the_catalogue_use() {
        let operators = |codes: &[&str]| {
            LineDefinition::from(CustomLine {
                id: "custom-own".to_string(),
                name: "Own".to_string(),
                operators: codes.iter().map(ToString::to_string).collect(),
                stations: vec!["EUS".to_string(), "MKC".to_string()],
                headcode_prefixes: vec![],
                destination_crs_filter: vec![],
            })
            .operators
        };
        assert_eq!(operators(&["LN"]), ["LM"]);
        assert_eq!(operators(&["WM", "VT", "LN", "LM"]), ["LM", "VT"]);
        assert_eq!(operators(&[" sw ", "SW", "wm"]), ["SW", "LM"]);
        assert_eq!(operators(&[]), [] as [String; 0]);
    }

    #[test]
    fn custom_line_converts_to_line_definition_with_no_segments_or_keywords() {
        let custom = CustomLine {
            id: "custom-my-commute".to_string(),
            name: "My Commute".to_string(),
            operators: vec!["SW".to_string()],
            stations: vec!["WOK".to_string(), "AON".to_string()],
            headcode_prefixes: vec!["1P".to_string()],
            destination_crs_filter: vec!["AON".to_string()],
        };
        let line: LineDefinition = custom.into();
        assert_eq!(line.id, "custom-my-commute");
        assert_eq!(line.name, "My Commute");
        assert_eq!(line.mode, "national-rail");
        assert_eq!(line.category, "custom");
        assert_eq!(line.operators, vec!["SW".to_string()]);
        assert_eq!(line.stations.len(), 2);
        assert_eq!(line.stations[0].crs, "WOK");
        assert!(line.stations[0].segment.is_none());
        assert_eq!(
            line.sample_stations,
            vec!["WOK".to_string(), "AON".to_string()]
        );
        assert_eq!(line.match_keywords, [] as [String; 0]);
        assert!(line.severity_overrides.is_empty());
        assert_eq!(line.headcode_prefixes, vec!["1P".to_string()]);
        assert_eq!(line.destination_crs_filter, vec!["AON".to_string()]);
        assert!(!line.full_coverage_enabled);
    }
}

#[cfg(test)]
mod line_definition_loading_tests {
    use super::*;

    fn write_fixture(name: &str, toml: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "line-definition-loading-tests-{}-{}",
            std::process::id(),
            name
        ));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        let file = dir.join("line.toml");
        std::fs::write(&file, toml).expect("write fixture line file");
        file
    }

    /// Finding #6 regression: a stray empty string in `match_keywords` (or
    /// `excluded_keywords`) is a substring of every haystack -- `from_file`
    /// must filter it out rather than loading a keyword that matches (or
    /// excludes) every incident unconditionally.
    #[test]
    fn from_file_drops_empty_match_and_excluded_keywords() {
        let file = write_fixture(
            "empty-keywords",
            "id = \"test-line\"\nname = \"Test Line\"\nmode = \"national-rail\"\n\
             category = \"main-line\"\noperators = [\"SW\"]\n\
             match_keywords = [\"Reading\", \"\", \"Slough\"]\n\
             excluded_keywords = [\"\"]\n\n\
             [[stations]]\ncrs = \"WOK\"\nrole = \"principal\"\n",
        );

        let line = LineDefinition::from_file(&file).expect("fixture should parse");

        std::fs::remove_file(&file).ok();
        std::fs::remove_dir(file.parent().unwrap()).ok();

        assert_eq!(
            line.match_keywords,
            vec!["Reading".to_string(), "Slough".to_string()],
            "the empty string must be dropped, not just the two real keywords kept"
        );
        assert!(
            line.excluded_keywords.is_empty(),
            "the lone empty excluded_keywords entry must be dropped entirely"
        );
    }

    /// A catalogue file with no empty keywords must be loaded completely
    /// unchanged -- this filtering must not silently drop or reorder real
    /// keywords.
    #[test]
    fn from_file_keeps_non_empty_keywords_untouched() {
        let file = write_fixture(
            "non-empty-keywords",
            "id = \"test-line-2\"\nname = \"Test Line 2\"\nmode = \"national-rail\"\n\
             category = \"main-line\"\noperators = [\"SW\"]\n\
             match_keywords = [\"Reading\", \"Slough\"]\n\
             excluded_keywords = [\"Basingstoke\"]\n\n\
             [[stations]]\ncrs = \"WOK\"\nrole = \"principal\"\n",
        );

        let line = LineDefinition::from_file(&file).expect("fixture should parse");

        std::fs::remove_file(&file).ok();
        std::fs::remove_dir(file.parent().unwrap()).ok();

        assert_eq!(
            line.match_keywords,
            vec!["Reading".to_string(), "Slough".to_string()]
        );
        assert_eq!(line.excluded_keywords, vec!["Basingstoke".to_string()]);
    }
}

#[cfg(test)]
mod tfl_severity_tests {
    use super::*;

    /// `TfL`'s own `GET /Line/Meta/Severity` table, transcribed verbatim from
    /// a live fetch on 2026-08-22. The descriptions were identical for
    /// every mode this app ingests (tube, dlr, overground, elizabeth-line,
    /// tram) — checked all five, zero differences — which is why the
    /// mapping is a compile-time table here instead of a per-cycle request
    /// to that endpoint. If `TfL` extends or renumbers the scale, this test
    /// is what fails.
    const TFL_SEVERITY_TABLE: [(u8, &str); 21] = [
        (0, "Special Service"),
        (1, "Closed"),
        (2, "Suspended"),
        (3, "Part Suspended"),
        (4, "Planned Closure"),
        (5, "Part Closure"),
        (6, "Severe Delays"),
        (7, "Reduced Service"),
        (8, "Bus Service"),
        (9, "Minor Delays"),
        (10, "Good Service"),
        (11, "Part Closed"),
        (12, "Exit Only"),
        (13, "No Step Free Access"),
        (14, "Change of frequency"),
        (15, "Diverted"),
        (16, "Not Running"),
        (17, "Issues Reported"),
        (18, "No Issues"),
        (19, "Information"),
        (20, "Service Closed"),
    ];

    #[test]
    fn every_published_tfl_code_maps_to_a_severity() {
        for (code, description) in TFL_SEVERITY_TABLE {
            assert!(
                severity_from_tfl_code(code).is_some(),
                "TfL code {code} ({description}) has no mapping"
            );
        }
    }

    #[test]
    fn our_wording_matches_tfls_except_two_deliberate_rewordings() {
        for (code, tfl_description) in TFL_SEVERITY_TABLE {
            let ours = severity_from_tfl_code(code).unwrap().description();
            match code {
                // Pre-existing NR wording, unchanged by this feature: the
                // NR feed's equivalent is a rail replacement bus.
                8 => assert_eq!(ours, "Rail Replacement"),
                // Same words, our capitalisation.
                14 => assert_eq!(ours, "Change of Frequency"),
                _ => assert_eq!(ours, tfl_description, "code {code}"),
            }
        }
    }

    #[test]
    fn tfl_codes_above_14_do_not_collide_with_the_nr_extensions() {
        // The whole reason the new variants exist. Our 20 is the NR
        // extension `Recovering` and our 21 is `Diverted`; TfL's 20 is
        // "Service Closed" (which 13 of 20 lines were reporting at the time
        // of capture) and TfL's 15 is its Diverted. Mapping by raw number
        // would have shown "Recovering" all night, every night.
        assert_eq!(severity_from_tfl_code(20), Some(Severity::ServiceClosed));
        assert_ne!(severity_from_tfl_code(20), Some(Severity::Recovering));
        assert_eq!(severity_from_tfl_code(15), Some(Severity::Diverted));
        assert_eq!(Severity::Recovering as u8, 20);
        assert_eq!(Severity::Diverted as u8, 21);
    }

    #[test]
    fn an_unpublished_code_has_no_mapping() {
        // 21 is deliberately included: it is a valid discriminant on OUR
        // scale but not on TfL's, so a naive round-trip would "succeed".
        assert_eq!(severity_from_tfl_code(21), None);
        assert_eq!(severity_from_tfl_code(99), None);
    }

    #[test]
    fn service_closed_is_informational_and_not_running_is_severe() {
        // An overnight closure is the normal state of the Underground and
        // must not paint the network red; a service that is unexpectedly
        // absent must.
        assert_eq!(severity_rank(Severity::ServiceClosed), 1);
        assert_eq!(severity_rank(Severity::NotRunning), 4);
        assert_eq!(severity_rank(Severity::NoIssues), 0);
    }
}

#[cfg(test)]
mod tfl_nr_merge_tests {
    use super::*;

    #[test]
    fn elizabeth_line_tfl_id_maps_to_its_nr_counterpart() {
        assert_eq!(nr_line_id_for_tfl("tfl-elizabeth"), Some("elizabeth-line"));
    }

    #[test]
    fn elizabeth_line_nr_id_maps_back_to_its_tfl_counterpart() {
        assert_eq!(tfl_line_id_for_nr("elizabeth-line"), Some("tfl-elizabeth"));
    }

    #[test]
    fn overground_mildmay_tfl_id_maps_to_its_nr_counterpart() {
        assert_eq!(
            nr_line_id_for_tfl("tfl-mildmay"),
            Some("overground-mildmay")
        );
    }

    #[test]
    fn overground_mildmay_nr_id_maps_back_to_its_tfl_counterpart() {
        assert_eq!(
            tfl_line_id_for_nr("overground-mildmay"),
            Some("tfl-mildmay")
        );
    }

    #[test]
    fn every_overground_line_has_a_two_way_mapping() {
        // One assertion per line rather than per-line dedicated tests like
        // Elizabeth/Mildmay above -- this loop is what actually proves the
        // table is complete and the lookup functions are generic over all
        // six rows, matching this repo's existing test-coverage density for
        // table-driven mappings (see `defaults_tests`/`custom_line_tests`
        // above).
        for (tfl_id, nr_id) in [
            ("tfl-liberty", "overground-liberty"),
            ("tfl-lioness", "overground-lioness"),
            ("tfl-mildmay", "overground-mildmay"),
            ("tfl-suffragette", "overground-suffragette"),
            ("tfl-weaver", "overground-weaver"),
            ("tfl-windrush", "overground-windrush"),
        ] {
            assert_eq!(nr_line_id_for_tfl(tfl_id), Some(nr_id), "{tfl_id}");
            assert_eq!(tfl_line_id_for_nr(nr_id), Some(tfl_id), "{nr_id}");
        }
    }

    #[test]
    fn a_tfl_line_with_no_nr_counterpart_has_no_mapping() {
        // The overwhelming majority of TfL lines -- e.g. the Northern line,
        // which collides in *name* with an NR catalogue line but has no
        // shared-infrastructure NR counterpart the way Elizabeth line does.
        assert_eq!(nr_line_id_for_tfl("tfl-northern"), None);
    }

    #[test]
    fn an_nr_line_with_no_tfl_counterpart_has_no_mapping() {
        assert_eq!(tfl_line_id_for_nr("waterloo-main-line"), None);
    }
}

#[cfg(test)]
mod pass_through_attach_tests {
    use super::*;

    fn catalogue_dir(pass_through: Option<&str>) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pass-through-attach-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("generated")).expect("temp dir");
        std::fs::write(
            dir.join("bml.toml"),
            "id = \"bml\"\nname = \"B\"\nmode = \"national-rail\"\ncategory = \"main-line\"\n\
             operators = [\"SN\"]\n[[stations]]\ncrs = \"LBG\"\n[[stations]]\ncrs = \"ECR\"\n\
             [[stations]]\ncrs = \"GTW\"\n",
        )
        .expect("line file");
        if let Some(body) = pass_through {
            std::fs::write(dir.join(pass_through::PASS_THROUGH_FILE), body).expect("file");
        }
        dir
    }

    #[test]
    fn from_dir_attaches_pass_through_stations_for_matching_only() {
        let dir = catalogue_dir(Some(
            "source_dates = [\"2026-10-07\"]\n[lines.bml]\nLBG-ECR = [\"NXG\", \"NWD\"]\n\
             LBG-GTW = [\"ZZZ\"]\nECR-GTW = [\"ECR\"]\n[lines.gone]\nAAA-BBB = [\"CCC\"]\n",
        ));
        let lines = LineDefinition::from_dir(&dir).expect("loads");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(lines.len(), 1, "the generated file is not a line");
        let line = &lines[0];
        // LBG-GTW is dropped: both ends are stations, but not consecutive
        // ones (ECR sits between them), so it is stale. ECR-GTW's only
        // station is a stop, so that leg is dropped too.
        assert_eq!(line.pass_through.len(), 1);
        assert_eq!(line.route_runs(), [["LBG", "NXG", "NWD", "ECR", "GTW"]]);
        assert!(
            !line.holds_place("ZZZ"),
            "a stale leg's via is not on the line"
        );
        assert!(line.holds_place("NWD"));
        assert!(line.holds_place("ECR"));
        // A stop, never: not a station, and the evidence is the line's own
        // stations either side.
        assert!(!line.has_station("NWD"));
        assert_eq!(line.stations_for_place("NWD"), ["LBG", "ECR"]);
        assert_eq!(line.stations_for_place("ECR"), ["ECR"]);
        assert_eq!(line.stations_for_place("BTN"), [] as [String; 0]);
        // Never serialised: no API response carries it.
        let json = serde_json::to_value(line).expect("serialises");
        assert!(json.get("pass_through").is_none(), "{json}");
        assert_eq!(json["stations"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn breaks_split_the_route() {
        let dir = catalogue_dir(Some(
            "source_dates = [\"2026-10-07\"]\n[lines.bml]\nECR-GTW = [\"PUR\"]\n\
             [breaks]\nbml = [\"LBG-ECR\"]\n",
        ));
        let lines = LineDefinition::from_dir(&dir).expect("loads");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(
            lines[0].route_runs(),
            [vec!["LBG"], vec!["ECR", "PUR", "GTW"]]
        );
        assert!(!lines[0].holds_place("LBG-ECR"));
    }

    #[test]
    fn from_dir_drops_legs_whose_ends_left_the_line() {
        let dir = catalogue_dir(Some(
            "source_dates = [\"2026-10-07\"]\n[lines.bml]\nLBG-BTN = [\"NXG\"]\n",
        ));
        let lines = LineDefinition::from_dir(&dir).expect("loads");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(lines[0].pass_through, []);
    }

    #[test]
    fn from_dir_drops_legs_left_non_consecutive_by_an_inserted_station() {
        // Generated when the line ran LBG-GTW; ECR was inserted since. The
        // stale leg's via stations must not count as on the line, which
        // route_runs already ignores.
        let dir = catalogue_dir(Some(
            "source_dates = [\"2026-10-07\"]\n[lines.bml]\nLBG-GTW = [\"NXG\", \"PUR\"]\n",
        ));
        let lines = LineDefinition::from_dir(&dir).expect("loads");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(lines[0].pass_through, []);
        assert!(!lines[0].holds_place("PUR"));
        assert_eq!(lines[0].stations_for_place("PUR"), [] as [String; 0]);
    }

    #[test]
    fn from_dir_without_the_generated_file_has_no_pass_through() {
        let dir = catalogue_dir(None);
        let lines = LineDefinition::from_dir(&dir).expect("loads");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(lines[0].pass_through, []);
    }

    #[test]
    fn from_dir_rejects_a_malformed_generated_file() {
        let dir = catalogue_dir(Some("[lines.bml]\nLBG-ECR = \"NXG\"\n"));
        let result = LineDefinition::from_dir(&dir);
        std::fs::remove_dir_all(&dir).ok();
        assert!(result.is_err());
    }

    #[test]
    fn the_real_catalogue_gets_the_brighton_main_lines_pass_through_stations() {
        let dir = crate::manifest_dir!().join("../../lines");
        let lines = LineDefinition::from_dir(&dir).expect("lines/ parses");
        let bml = lines
            .iter()
            .find(|l| l.id == "southern-brighton-main-line")
            .expect("exists");
        for crs in ["NXG", "SYD", "NWD"] {
            assert!(bml.holds_place(crs), "{crs}");
            assert!(!bml.has_station(crs), "{crs} must not become a stop");
        }
    }
}
