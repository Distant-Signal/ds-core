//! What the crate makes of one small timetable, date by date: the days the
//! clocks change, the ends of months and years, and trains that run past
//! midnight. `fixtures/golden-times.txt` is the output from when the crate
//! was on chrono, and a change of date and time types must not change it.

#![expect(clippy::unwrap_used, reason = "a failed unwrap fails the test")]

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use chrono::{DateTime, Duration, NaiveDate as Day, NaiveTime as ClockTime, Utc};
use schedule_query::{
    AssociationIndex, AssociationIndexBuilder, CallingPoint, CallingPointForConnections, FixedLink,
    InterchangeData, LinePopulationEntry, OperatorId, ResolvedSchedule, ScheduleIndex,
    build_connections, departures_by_crs, departures_by_destination_crs, fixed_links_from,
    match_pin_with_delta, parse_schedule_records, schedules_touching,
};

type Instant = DateTime<Utc>;

fn tolerance() -> Duration {
    Duration::minutes(20)
}

fn seconds(delta: Duration) -> i64 {
    delta.num_seconds()
}

/// The dates looked at: ordinary ones, the clock changes of 2026 and
/// 2027 with days either side, a leap day, and the ends of the timetable.
const DATES: [&str; 20] = [
    "2026-01-04",
    "2026-01-05",
    "2026-03-28",
    "2026-03-29",
    "2026-03-30",
    "2026-07-15",
    "2026-10-23",
    "2026-10-24",
    "2026-10-25",
    "2026-10-26",
    "2026-12-31",
    "2027-01-01",
    "2027-03-27",
    "2027-03-28",
    "2027-10-31",
    "2028-02-29",
    "2028-03-01",
    "2028-12-10",
    "2028-12-11",
    "2069-12-31",
];

const EVERY_DAY: &str = "1111111";

fn origin(tiploc: &str, departure: &str, public: &str) -> String {
    format!(
        "{:<29}TB",
        format!("LO{tiploc:<7} {departure:<5}{public:<4}")
    )
}

fn stop(tiploc: &str, arrival: &str, departure: &str, public: (&str, &str)) -> String {
    let times = format!(
        "{arrival:<5}{departure:<5}     {:<4}{:<4}",
        public.0, public.1
    );
    format!("{:<42}T", format!("LI{tiploc:<7} {times}"))
}

fn pass(tiploc: &str, at: &str) -> String {
    format!("LI{tiploc:<7}           {at:<5}00000000")
}

fn end(tiploc: &str, arrival: &str, public: &str) -> String {
    format!("{:<25}TF", format!("LT{tiploc:<7} {arrival:<5}{public:<4}"))
}

/// A schedule's records. `running` is Monday first.
fn schedule(uid: &str, dates: (&str, &str), running: &str, stp: char, calls: &[String]) -> String {
    let header = format!("BSN{uid}{}{}{running} PXX1S00310112", dates.0, dates.1);
    format!("{header:<79}{stp}\n{}\n", calls.join("\n"))
}

fn timetable() -> String {
    let all = ("260105", "281210");
    [
        schedule(
            "A10001",
            all,
            EVERY_DAY,
            'P',
            &[
                origin("DEPA", "0822", "0822"),
                stop("CHGB", "1202", "1213H", ("1202", "1213")),
                end("ENDC", "1324H", "1325"),
            ],
        ),
        // Calls after midnight.
        schedule(
            "A10002",
            all,
            EVERY_DAY,
            'P',
            &[
                origin("DEPA", "2348", "2348"),
                stop("CHGB", "2354", "2355", ("2354", "2355")),
                stop("NITE", "0006", "0007", ("0006", "0007")),
                end("ENDC", "0101", "0101"),
            ],
        ),
        // Stands at a station over midnight.
        schedule(
            "A10003",
            all,
            EVERY_DAY,
            'P',
            &[
                origin("DEPA", "2330", "2330"),
                stop("CHGB", "2358", "0002H", ("2358", "0003")),
                end("ENDC", "0110", "0110"),
            ],
        ),
        // Calls in the hour the clocks change.
        schedule(
            "A10004",
            all,
            EVERY_DAY,
            'P',
            &[
                origin("DEPA", "0030", "0030"),
                stop("CHGB", "0059", "0100", ("0059", "0100")),
                stop("NITE", "0130H", "0131", ("0131", "0131")),
                end("ENDC", "0215", "0215"),
            ],
        ),
        // Friday and Saturday nights, the last on the night the clocks go
        // back. Passes at midnight and in the hour that comes twice.
        schedule(
            "A10005",
            ("260105", "261024"),
            "0000110",
            'P',
            &[
                origin("DEPA", "2350", "2350"),
                pass("CHGB", "0000H"),
                pass("NITE", "0105"),
                stop("SLEP", "0159", "0201H", ("0159", "0202")),
                end("ENDC", "0725", "0725"),
            ],
        ),
        // Sundays, from the one the clocks go forward.
        schedule(
            "A10006",
            ("260329", "281210"),
            "0000001",
            'P',
            &[origin("DEPA", "0105", "0105"), end("ENDC", "0255", "0255")],
        ),
        // Retimed on one clock-change day and cancelled on another.
        schedule(
            "A10007",
            all,
            EVERY_DAY,
            'P',
            &[origin("DEPA", "2300", "2300"), end("ENDC", "0001", "0001")],
        ),
        schedule(
            "A10007",
            ("261025", "261025"),
            EVERY_DAY,
            'O',
            &[origin("DEPA", "0150", "0150"), end("ENDC", "0300", "0300")],
        ),
        schedule("A10007", ("270328", "270328"), EVERY_DAY, 'C', &[]),
        // The first and last years that two digits can say.
        schedule(
            "A10008",
            ("700101", "691231"),
            "0111000",
            'P',
            &[origin("DEPA", "0000", "0000"), end("ENDC", "2359H", "0000")],
        ),
        // There is no 30 February.
        schedule(
            "A10009",
            ("260230", "281210"),
            EVERY_DAY,
            'P',
            &[origin("DEPA", "1000", "1000"), end("ENDC", "1100", "1100")],
        ),
    ]
    .concat()
}

/// A next-working `AA` record: `day` is `S` for the same day, `N` for the
/// one after and `P` for the one before.
fn association(uids: &str, dates: &str, day: char, stp: char) -> String {
    let header = format!("AAN{uids}{dates}{EVERY_DAY}NP{day}ENDC");
    format!("{header:<79}{stp}")
}

fn links() -> InterchangeData {
    let link = |to: &str, from: &str, until: &str, days: &str| FixedLink {
        mode: "TUBE".to_owned(),
        to_crs: to.to_owned(),
        minutes: 20,
        valid_from: from.to_owned(),
        valid_to: until.to_owned(),
        days_mask: days.to_owned(),
        operator: OperatorId::UNKNOWN,
        only_without: OperatorId::UNKNOWN,
    };
    let links = vec![
        link("SAT", "0001", "2359", "0000010"),
        link("SUN", "0001", "2359", "0000001"),
        link("WKD", "0700", "1900", "1111100"),
    ];
    InterchangeData {
        fixed_links_from_crs: HashMap::from([("AAA".to_owned(), links)]),
        ..InterchangeData::default()
    }
}

/// `day` at `clock`, as if it were UTC, in seconds since 1970.
fn as_utc(day: &str, clock: &str) -> i64 {
    let day: Day = day.parse().unwrap();
    let clock: ClockTime = clock.parse().unwrap();
    day.and_time(clock).and_utc().timestamp()
}

/// Whether London is an hour ahead of UTC, in the years of the timetable.
fn is_summer(utc: i64) -> bool {
    [
        ("2026-03-29", "2026-10-25"),
        ("2027-03-28", "2027-10-31"),
        ("2028-03-26", "2028-10-29"),
    ]
    .iter()
    .any(|(from, to)| (as_utc(from, "01:00:00")..as_utc(to, "01:00:00")).contains(&utc))
}

/// A London time as an instant, as the callers of `match_pin` read one: the
/// first of a repeated time, none for a skipped one.
fn london(day: Day, clock: ClockTime, day_offset: u8) -> Option<Instant> {
    let local = day.and_time(clock).and_utc().timestamp() + i64::from(day_offset) * 86_400;
    [(3600, true), (0, false)]
        .into_iter()
        .map(|(ahead, summer)| (local - ahead, summer))
        .find(|&(utc, summer)| is_summer(utc) == summer)
        .and_then(|(utc, _)| Instant::from_timestamp(utc, 0))
}

fn text(clock: Option<ClockTime>) -> String {
    clock.map_or_else(|| "-".to_owned(), |clock| clock.to_string())
}

/// A call's working arrival, departure and pass, and the days its arrival
/// and departure are after the train's own.
fn call(cp: &CallingPoint) -> String {
    format!(
        "{} {}/{}/{} +{}+{}",
        cp.tiploc.trim(),
        text(cp.working_arrival()),
        text(cp.working_departure()),
        text(cp.working_pass()),
        cp.day_offset,
        cp.departure_day_offset(),
    )
}

/// One line a station, its rows in order.
fn board<T>(by_crs: HashMap<String, Vec<T>>, row: impl Fn(&T) -> String) -> String {
    let by_crs: BTreeMap<String, Vec<T>> = by_crs.into_iter().collect();
    by_crs.iter().fold(String::new(), |mut out, (crs, rows)| {
        let mut rows: Vec<String> = rows.iter().map(&row).collect();
        rows.sort();
        let _ = writeln!(out, "    {crs}: {}", rows.join(", "));
        out
    })
}

/// What a pin at every half hour of real time matches, on `date` and the
/// night after it, at two stations: the pin's minute after `date`'s UTC
/// midnight, the train and how many seconds away it is.
fn pins(population: &[LinePopulationEntry], date: Day) -> String {
    let mut out = String::new();
    let midnight = date.and_time(ClockTime::MIN).and_utc().timestamp();
    for tiploc in ["DEPA", "NITE"] {
        let matches: Vec<String> = (-2..54)
            .filter_map(|half_hour: i64| {
                let pin = Instant::from_timestamp(midnight + half_hour * 1800, 0)?;
                let (entry, delta) = match_pin_with_delta(
                    population,
                    &[tiploc],
                    pin,
                    tolerance(),
                    |clock, days| london(date, clock, days),
                )?;
                Some(format!(
                    "{}={}+{}",
                    half_hour * 30,
                    entry.uid,
                    seconds(delta)
                ))
            })
            .collect();
        let _ = writeln!(out, "  pins at {tiploc}: {}", matches.join(", "));
    }
    out
}

fn crosswalk() -> HashMap<String, String> {
    [
        ("DEPA", "AAA"),
        ("CHGB", "BBB"),
        ("NITE", "NNN"),
        ("ENDC", "CCC"),
    ]
    .map(|(tiploc, crs)| (tiploc.to_owned(), crs.to_owned()))
    .into()
}

fn associations() -> AssociationIndex {
    let mut associations = AssociationIndexBuilder::default();
    for line in [
        association("A10002A10004", "260105281210", 'N', 'P'),
        association("A10004A10003", "260105281210", 'P', 'P'),
        association("A10004A10003", "261025261025", 'P', 'C'),
        association("A10006A10001", "260105999999", 'S', 'P'),
        association("A10007A10001", "991231591231", 'S', 'P'),
        association("A10008A10001", "600101991231", 'S', 'P'),
    ] {
        associations.push_line(&line);
    }
    associations.finish()
}

/// What is left of a day's departures from each station, and to each.
fn boards(index: &ScheduleIndex, date: Day, crs: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for now in ["00:00:00", "00:30:00", "01:30:00", "23:35:00"] {
        let now: ClockTime = now.parse().unwrap();
        let _ = writeln!(out, "  from {now}");
        out += &board(departures_by_crs(index, date, now, crs), |row| {
            format!("{}+{} {}", row.scheduled, row.day_offset, row.uid)
        });
        let _ = writeln!(out, "  from {now}, by destination");
        out += &board(
            departures_by_destination_crs(index, date, now, crs),
            |row| {
                format!(
                    "{}+{} {} {}+{}",
                    row.scheduled,
                    row.day_offset,
                    row.uid,
                    text(row.destination_arrival),
                    row.destination_arrival_day_offset
                )
            },
        );
    }
    out
}

/// Each connection's public minutes, and its working ones.
fn connections(schedules: &[ResolvedSchedule]) -> String {
    let calls: Vec<(&str, Vec<CallingPointForConnections>)> = schedules
        .iter()
        .map(|s| {
            let calls = s
                .calling_points
                .iter()
                .map(CallingPointForConnections::from);
            (s.uid.as_str(), calls.collect())
        })
        .collect();
    let rows: Vec<String> =
        build_connections(calls.iter().map(|(uid, calls)| (*uid, calls.as_slice())))
            .iter()
            .map(|c| {
                format!(
                    "{} {}-{} ({}-{})",
                    &*c.uid,
                    c.departure_min,
                    c.arrival_min,
                    c.working_departure_min,
                    c.working_arrival_min
                )
            })
            .collect();
    rows.join(", ")
}

fn report() -> String {
    let mut out = String::new();
    let timetable = timetable();
    for raw in parse_schedule_records(&timetable) {
        let _ = writeln!(
            out,
            "{} {:?} {} to {:?}",
            raw.basic.uid, raw.basic.stp_indicator, raw.basic.date_from, raw.basic.date_to,
        );
    }
    let index = ScheduleIndex::from_text(&timetable);
    let crs = crosswalk();
    let associations = associations();
    let links = links();

    for day in DATES {
        let date: Day = day.parse().unwrap();
        let mut schedules = schedules_touching(&index, &["DEPA"], date);
        schedules.sort_by(|a, b| a.uid.cmp(&b.uid));
        let _ = writeln!(out, "\n{date}");
        for schedule in &schedules {
            let calls: Vec<String> = schedule.calling_points.iter().map(call).collect();
            let _ = writeln!(
                out,
                "  {} {:?}: {}",
                schedule.uid,
                schedule.stp_indicator,
                calls.join(", ")
            );
        }
        out += &boards(&index, date, &crs);
        let _ = writeln!(out, "  connections: {}", connections(&schedules));
        for active in associations.on_date(date) {
            let _ = writeln!(
                out,
                "  {} forms {} of {}",
                active.main_uid, active.assoc_uid, active.assoc_service_date
            );
        }
        for minute in [30, 1439, 1470, 2880] {
            let to: Vec<&str> = fixed_links_from(&links, "AAA", date, minute)
                .iter()
                .map(|link| link.to_crs.as_str())
                .collect();
            let _ = writeln!(out, "  links at minute {minute}: {}", to.join(" "));
        }
        let population: Vec<LinePopulationEntry> = schedules
            .iter()
            .map(|s| LinePopulationEntry {
                uid: s.uid.clone(),
                calling_points: s.calling_points.clone(),
                ..LinePopulationEntry::default()
            })
            .collect();
        let json = serde_json::to_string(&population).unwrap();
        let read: Vec<LinePopulationEntry> = serde_json::from_str(&json).unwrap();
        assert_eq!(read, population, "{date} reads back");
        if day == "2026-10-24" {
            let _ = writeln!(out, "  as stored: {json}");
        }
        out += &pins(&population, date);
    }
    out
}

#[test]
fn every_date_gives_what_it_did() {
    let actual = report();
    let expected = include_str!("fixtures/golden-times.txt");
    for (number, (actual, expected)) in actual.lines().zip(expected.lines()).enumerate() {
        assert_eq!(actual, expected, "line {}", number + 1);
    }
    assert_eq!(actual.lines().count(), expected.lines().count());
}
