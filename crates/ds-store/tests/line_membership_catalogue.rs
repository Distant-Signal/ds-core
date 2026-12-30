//! Train membership with the real catalogue: through trains that fit a
//! newer line best must stay the older line's own (`trunk_for`).
//!
//! Each train calls as in Network Rail's December 2026 timetable, with every
//! station's CRS standing in for its TIPLOC.

#![expect(
    clippy::unwrap_used,
    reason = "test code: a panic is the right failure in a test"
)]

use std::collections::HashMap;

use schedule_query::{
    CallingPoint, DayTrains, LineScope, MembershipLine, ResolvedSchedule, StpIndicator, classify,
};

fn calling_point(crs: &str, index: usize, last: usize) -> CallingPoint {
    let kind = match index {
        0 => "Origin",
        i if i == last => "Terminate",
        _ => "Intermediate",
    };
    serde_json::from_value(serde_json::json!({
        "tiploc": crs,
        "kind": kind,
        "booked_arrival": (index > 0).then_some("12:00:00"),
        "booked_departure": (index < last).then_some("12:00:00"),
        "is_half_minute_arrival": false,
        "is_half_minute_departure": false,
    }))
    .unwrap()
}

/// The lines one train is an own train of, by the committed catalogue.
fn own_lines(operator: &str, calls: &str) -> Vec<String> {
    let catalogue = common::config::parse_lines_unfiltered("../../lines").unwrap();
    let lines: Vec<MembershipLine> = catalogue
        .iter()
        .map(|line| MembershipLine {
            id: line.id.clone(),
            operators: line.operators.clone(),
            stations: line.stations.iter().map(|s| s.crs.clone()).collect(),
            crs_aliases: HashMap::new(),
            trunk_for: line.trunk_for.clone(),
        })
        .collect();
    let calls: Vec<&str> = calls.split(' ').collect();
    let mut day = DayTrains::new();
    day.push(&ResolvedSchedule {
        uid: "T00001".to_string(),
        stp_indicator: StpIndicator::Permanent,
        cancelled: false,
        calling_points: calls
            .iter()
            .enumerate()
            .map(|(i, crs)| calling_point(crs, i, calls.len() - 1))
            .collect(),
        operator_atoc: Some(operator.to_string()),
        headcode: None,
        rsid: None,
        train_status: None,
        train_category: None,
    });
    let crs = calls
        .iter()
        .map(|c| ((*c).to_string(), (*c).to_string()))
        .collect::<HashMap<_, _>>();
    lines
        .iter()
        .zip(classify(&day, &lines, &crs))
        .filter(|(_, m)| m.members.iter().any(|(_, m)| m.scope == LineScope::Line))
        .map(|(line, _)| line.id.clone())
        .collect()
}

#[track_caller]
fn assert_own(calls: &str, lines: &[&str]) {
    let own = own_lines("NT", calls);
    for line in lines {
        assert!(own.iter().any(|l| l == line), "{line} not in {own:?}");
    }
}

#[test]
fn a_crewe_train_through_the_airport_is_on_the_crewe_and_styal_lines() {
    assert_own(
        "MAN MAU BNA EDY GTY HDG MIA SYA WML ALD HCH SDB CRE",
        &["northern-crewe-manchester", "northern-styal-line"],
    );
}

#[test]
fn a_southport_train_by_way_of_bolton_is_on_the_southport_line() {
    assert_own(
        "SOP MEC BES NLN BCB HSC PBL APB GST WGW INC HIN WHG BON MSS FNW KSL SLD SFD MCV AHN SYB",
        &[
            "northern-manchester-southport",
            "northern-stalybridge-bolton-wigan",
        ],
    );
}

#[test]
fn a_bridlington_to_york_train_is_on_the_scarborough_line() {
    assert_own(
        "BDT NFN DRF HUT BEV CGM HUL SBY YRK",
        &["northern-hull-scarborough", "northern-hull-york"],
    );
}

#[test]
fn the_stockport_to_stalybridge_train_is_on_its_own_line() {
    assert_own("SPT RDS DTN GUI SYB", &["northern-stockport-stalybridge"]);
}
