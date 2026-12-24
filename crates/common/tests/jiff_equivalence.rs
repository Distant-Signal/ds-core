//! chrono against jiff, over the date and time work this repository does.
//!
//! chrono is unmaintained and the workspace is moving to jiff. While both are
//! dependencies, these tests compare them directly: where they agree, the
//! move is mechanical; where they do not, the difference is written down here
//! (`DIFFERENT_*` and the `*_differ_*` tests), and the code that replaces
//! chrono has to keep chrono's answer.
//!
//! The London changes, the dates and the minutes of a day are few enough to
//! try them all, so nothing here is random. `zone_python_zoneinfo.rs` checks
//! the zone data itself against an unrelated implementation.

#![expect(
    clippy::unwrap_used,
    reason = "test helpers: a failed conversion is a failed test"
)]

use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, Utc,
};
use common::rail_day::{current_rail_day, london_to_utc};
use common::{transit, zone};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Span, Timestamp, civil};

const NANOS_PER_SECOND: i128 = 1_000_000_000;

fn london() -> TimeZone {
    TimeZone::get("Europe/London").unwrap()
}

fn utc_instant(at: Timestamp) -> DateTime<Utc> {
    let nanos = at.as_nanosecond();
    DateTime::from_timestamp(
        i64::try_from(nanos.div_euclid(NANOS_PER_SECOND)).unwrap(),
        u32::try_from(nanos.rem_euclid(NANOS_PER_SECOND)).unwrap(),
    )
    .unwrap()
}

fn naive_date(date: civil::Date) -> NaiveDate {
    NaiveDate::from_ymd_opt(
        i32::from(date.year()),
        u32::try_from(date.month()).unwrap(),
        u32::try_from(date.day()).unwrap(),
    )
    .unwrap()
}

fn naive_time(time: civil::Time) -> NaiveTime {
    NaiveTime::from_hms_nano_opt(
        u32::try_from(time.hour()).unwrap(),
        u32::try_from(time.minute()).unwrap(),
        u32::try_from(time.second()).unwrap(),
        u32::try_from(time.subsec_nanosecond()).unwrap(),
    )
    .unwrap()
}

fn naive(local: civil::DateTime) -> NaiveDateTime {
    naive_date(local.date()).and_time(naive_time(local.time()))
}

/// The fractional digits chrono writes: none, 3, 6 or 9, the fewest that
/// lose nothing.
fn chrono_digits(nanos: i128) -> usize {
    match nanos {
        0 => 0,
        n if n % 1_000_000 == 0 => 3,
        n if n % 1_000 == 0 => 6,
        _ => 9,
    }
}

/// `at` as chrono writes it in JSON.
fn chrono_text(at: Timestamp) -> String {
    let digits = chrono_digits(at.as_nanosecond().rem_euclid(NANOS_PER_SECOND));
    format!("{at:.digits$}")
}

/// Every date from 1970 to 2100.
fn every_date() -> impl Iterator<Item = civil::Date> {
    let last = civil::date(2100, 12, 31);
    std::iter::successors(Some(civil::date(1970, 1, 1)), move |date| {
        (*date < last).then(|| date.tomorrow().unwrap())
    })
}

/// Every minute from three hours before to three hours after each London
/// clock change from 1970 to 2100, both ways.
///
/// The expected offsets come from the same jiff database `common::zone`
/// reads, so this checks the arithmetic done with an offset, not the zone
/// rules. `zone_python_zoneinfo.rs` checks those.
#[test]
fn every_london_clock_change_agrees() {
    let tz = london();
    let end = Timestamp::from_second(4_133_980_800).unwrap(); // 2101-01-01
    let mut changes = 0_usize;
    let mut skipped = 0_usize;
    let mut repeated = 0_usize;
    for change in tz
        .following(Timestamp::UNIX_EPOCH)
        .take_while(|change| change.timestamp() < end)
    {
        changes += 1;
        let wall = tz.to_datetime(change.timestamp());
        for minute in -180_i64..=180 {
            let shift = SignedDuration::from_mins(minute);

            let at = change.timestamp() + shift;
            assert_eq!(
                zone::london_naive(utc_instant(at)),
                naive(tz.to_datetime(at)),
                "{at}"
            );

            let local = wall.checked_add(shift).unwrap();
            let reading = tz.to_ambiguous_timestamp(local);
            let earliest = match reading.offset() {
                AmbiguousOffset::Gap { .. } => {
                    skipped += 1;
                    None
                }
                AmbiguousOffset::Fold { .. } => {
                    repeated += 1;
                    Some(reading.earlier().unwrap())
                }
                AmbiguousOffset::Unambiguous { .. } => Some(reading.compatible().unwrap()),
            };
            assert_eq!(
                zone::london_to_utc_earliest(naive(local)),
                earliest.map(utc_instant),
                "{local}"
            );
            assert_eq!(
                zone::london_to_utc_gap_shifted(naive(local)),
                Some(utc_instant(reading.compatible().unwrap())),
                "{local}"
            );
        }
    }
    // Two a year from 1972, and the end of all-year summer time in 1971.
    assert!(changes > 250, "{changes} clock changes");
    assert!(skipped > 7_000, "{skipped} skipped minutes");
    assert!(repeated > 7_000, "{repeated} repeated minutes");
}

/// The rail day changes at 02:00 London and the service date at midnight, on
/// every date, clock changes included.
#[test]
fn every_service_date_agrees() {
    let tz = london();
    for date in every_date() {
        for (hour, minute) in [(0, 0), (1, 59), (2, 0), (23, 59)] {
            let local = date.at(hour, minute, 0, 0);
            let at = tz.to_ambiguous_timestamp(local).compatible().unwrap();
            assert_eq!(
                london_to_utc(naive_date(date), naive_time(local.time())),
                utc_instant(at),
                "{local}"
            );

            // Read back: a skipped 01:59 is 02:59 by now.
            let local = tz.to_datetime(at);
            assert_eq!(
                transit::service_date(utc_instant(at)),
                naive_date(local.date()),
                "{at}"
            );
            let rail_day = if local.hour() < 2 {
                local.date().yesterday().unwrap()
            } else {
                local.date()
            };
            assert_eq!(
                current_rail_day(utc_instant(at)),
                naive_date(rail_day),
                "{at}"
            );
        }
    }
}

#[test]
fn every_date_has_the_same_calendar_facts_and_neighbours() {
    for date in every_date() {
        let old = naive_date(date);
        assert_eq!(
            old.weekday().num_days_from_monday(),
            u32::try_from(date.weekday().to_monday_zero_offset()).unwrap(),
            "{date}"
        );
        assert_eq!(
            old.ordinal(),
            u32::try_from(date.day_of_year()).unwrap(),
            "{date}"
        );
        assert_eq!(old.to_string(), date.to_string());
        for days in -8_i64..=8 {
            assert_eq!(
                old + Duration::days(days),
                naive_date(date.checked_add(Span::new().days(days)).unwrap()),
                "{date} and {days} days"
            );
        }
    }
}

/// A service date and a time of day, plus up to 48 hours: trains that run
/// past midnight. Also the time of day alone, which wraps.
#[test]
fn times_past_midnight_agree() {
    for date in [
        civil::date(2026, 3, 29),
        civil::date(2026, 10, 25),
        civil::date(2026, 12, 31),
        civil::date(2028, 2, 28),
        civil::date(2028, 2, 29),
    ] {
        let midnight = date.at(0, 0, 0, 0);
        for start in 0_i64..1_440 {
            let local = midnight
                .checked_add(SignedDuration::from_mins(start))
                .unwrap();
            for later in (0_i64..=2_880).step_by(15) {
                let old = Duration::minutes(later);
                let new = SignedDuration::from_mins(later);
                assert_eq!(
                    naive(local) + old,
                    naive(local.checked_add(new).unwrap()),
                    "{local} and {later} minutes"
                );
                assert_eq!(
                    naive_time(local.time()) + old,
                    naive_time(local.time().wrapping_add(new)),
                    "{local} and {later} minutes"
                );
            }
        }
    }
}

/// Fractions of a second with every number of digits, trailing zeros too.
const NANOS: [i32; 13] = [
    0,
    1,
    10,
    1_000,
    10_000,
    1_000_000,
    10_000_000,
    100_000_000,
    120_000_000,
    123_000_000,
    123_450_000,
    123_456_000,
    999_999_999,
];

fn instants_with_fractions() -> impl Iterator<Item = Timestamp> {
    [
        civil::date(1969, 12, 31).at(23, 59, 59, 0),
        civil::date(1999, 12, 31).at(23, 59, 59, 0),
        civil::date(2026, 12, 24).at(10, 0, 0, 0),
    ]
    .into_iter()
    .flat_map(|local| {
        NANOS.map(|nanos| {
            let local = local.with().subsec_nanosecond(nanos).build().unwrap();
            TimeZone::UTC.to_timestamp(local).unwrap()
        })
    })
}

/// JSON and RFC 3339 text: the same bytes, once the number of fractional
/// digits is chosen as chrono chooses it.
#[test]
fn json_and_rfc_3339_text_agree_when_the_precision_is_set() {
    for at in instants_with_fractions() {
        let old = utc_instant(at);
        let text = chrono_text(at);
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            format!("\"{text}\""),
            "{at}"
        );
        assert_eq!(
            old.to_rfc3339(),
            format!("{}+00:00", text.trim_end_matches('Z')),
            "{at}"
        );
        assert_eq!(
            old.to_rfc3339_opts(SecondsFormat::Millis, true),
            format!("{at:.3}")
        );
        assert_eq!(
            old.to_rfc3339_opts(SecondsFormat::Micros, true),
            format!("{at:.6}")
        );
        assert_eq!(
            old.to_rfc3339_opts(SecondsFormat::Secs, true),
            format!("{at:.0}")
        );

        let local = TimeZone::UTC.to_datetime(at);
        let digits = chrono_digits(i128::from(local.subsec_nanosecond()));
        assert_eq!(
            serde_json::to_string(&naive(local)).unwrap(),
            format!("\"{local:.digits$}\"")
        );
        assert_eq!(
            serde_json::to_string(&naive_time(local.time())).unwrap(),
            format!("\"{:.digits$}\"", local.time())
        );
    }
}

/// Every `SecondsFormat`, as `Z` and as an offset, in UTC and in London in
/// winter and summer. `Nanos` text is signed (the api's ticket tokens), and
/// boards send London times with their offset.
#[test]
fn every_seconds_format_agrees_with_and_without_an_offset() {
    let tz = london();
    let summer = civil::date(2026, 7, 1).at(9, 0, 0, 0);
    let summer = NANOS.map(|nanos| {
        let local = summer.with().subsec_nanosecond(nanos).build().unwrap();
        TimeZone::UTC.to_timestamp(local).unwrap()
    });
    for at in instants_with_fractions().chain(summer) {
        let fraction = chrono_digits(at.as_nanosecond().rem_euclid(NANOS_PER_SECOND));
        for (format, digits) in [
            (SecondsFormat::Secs, 0),
            (SecondsFormat::Millis, 3),
            (SecondsFormat::Micros, 6),
            (SecondsFormat::Nanos, 9),
            (SecondsFormat::AutoSi, fraction),
        ] {
            let utc = utc_instant(at);
            let zulu = format!("{at:.digits$}");
            assert_eq!(utc.to_rfc3339_opts(format, true), zulu);
            assert_eq!(
                utc.to_rfc3339_opts(format, false),
                format!("{}+00:00", zulu.trim_end_matches('Z'))
            );

            let old = zone::london_local(utc);
            let new = format!("{:.digits$}", at.display_with_offset(tz.to_offset(at)));
            assert_eq!(old.to_rfc3339_opts(format, false), new);
            if matches!(format, SecondsFormat::AutoSi) {
                assert_eq!(old.to_rfc3339(), new);
                assert_eq!(
                    serde_json::to_string(&old).unwrap(),
                    format!("\"{}\"", new.replace("+00:00", "Z"))
                );
            }
        }
    }
    let ten = "2026-07-01T09:00:00Z".parse::<Timestamp>().unwrap();
    assert_eq!(
        zone::london_local(utc_instant(ten)).to_rfc3339(),
        "2026-07-01T10:00:00+01:00"
    );
}

/// jiff's own text drops trailing zeros and chrono's does not, so a type
/// that goes on the wire cannot use jiff's `Display` or serde as they are.
#[test]
fn default_text_differs_on_trailing_zeros() {
    let at: Timestamp = "2026-12-24T10:00:00.120Z".parse().unwrap();
    assert_eq!(at.to_string(), "2026-12-24T10:00:00.12Z");
    assert_eq!(
        serde_json::to_string(&utc_instant(at)).unwrap(),
        "\"2026-12-24T10:00:00.120Z\""
    );
}

/// Every `.format(...)` pattern the services use.
#[test]
fn format_patterns_agree() {
    let mut at = civil::date(1970, 1, 1).at(0, 0, 0, 0);
    // Not a whole number of days, so the time of day moves too.
    let step = SignedDuration::from_secs(97 * 3_600 + 61);
    while at.year() <= 2100 {
        // Digits that rounding would carry: `%.3f` must cut them.
        let at_fraction = at.with().subsec_nanosecond(123_999_999).build().unwrap();
        let old = naive(at_fraction).and_utc();
        for pattern in [
            "%H:%M",
            "%H:%M:%S",
            "%H:%MZ",
            "%Y-%m-%d",
            "%Y%m%d",
            "%y%m%d",
            "%d/%m/%Y",
            "%Y/%m/%d",
            "%Y/%m/%d/",
            "%Y-%m-%d %H:%MZ",
            "%Y-%m-%dT%H:%M:%SZ",
            "%Y%m%dT%H%M%SZ",
            "%Y%m%dT%H%M%S%.3fZ",
            "%-d %b %Y",
            "%-d %B %Y",
            "%-d %b %Y %H:%M",
            "%A %-d %B %Y",
            "%a, %d %b %Y %H:%M:%S GMT",
        ] {
            assert_eq!(
                old.format(pattern).to_string(),
                at_fraction.strftime(pattern).to_string(),
                "{pattern} of {at_fraction}"
            );
        }
        at = at.checked_add(step).unwrap();
    }
}

/// An input the two libraries read differently: chrono's reading, then
/// jiff's (`None` where it is refused).
type Difference = (&'static str, Option<&'static str>, Option<&'static str>);

/// Reads each input both ways, and checks that the ones that come out
/// differently are exactly `expected`, in order.
fn check_readings(
    what: &str,
    inputs: &[&'static str],
    old: impl Fn(&str) -> Option<String>,
    new: impl Fn(&str) -> Option<String>,
    expected: &[Difference],
) {
    let found: Vec<(&str, Option<String>, Option<String>)> = inputs
        .iter()
        .map(|input| (*input, old(input), new(input)))
        .filter(|(_, old, new)| old != new)
        .collect();
    let found: Vec<(&str, Option<&str>, Option<&str>)> = found
        .iter()
        .map(|(input, old, new)| (*input, old.as_deref(), new.as_deref()))
        .collect();
    assert_eq!(found, expected, "{what}");
}

const TIMES: [&str; 18] = [
    "08:30",
    "00:00",
    "23:59",
    "24:00",
    "23:60",
    "8:30",
    "08:5",
    " 08:30",
    "08:30 ",
    "08:30:15",
    "08:30:60",
    "08:30:61",
    "08:30:15.250",
    "0830",
    "08.30",
    "-08:30",
    "",
    "Delayed",
];

#[test]
fn time_patterns_read_the_same_input() {
    check_readings(
        "%H:%M",
        &TIMES,
        |s| {
            NaiveTime::parse_from_str(s, "%H:%M")
                .ok()
                .map(|t| t.to_string())
        },
        |s| {
            civil::Time::strptime("%H:%M", s)
                .ok()
                .map(|t| t.to_string())
        },
        &[],
    );
    check_readings(
        "%H:%M:%S",
        &TIMES,
        |s| {
            NaiveTime::parse_from_str(s, "%H:%M:%S")
                .ok()
                .map(|t| t.to_string())
        },
        |s| {
            civil::Time::strptime("%H:%M:%S", s)
                .ok()
                .map(|t| t.to_string())
        },
        // jiff has no leap seconds.
        &[("08:30:60", Some("08:30:60"), Some("08:30:59"))],
    );
}

const DATES: [&str; 14] = [
    "2026-12-24",
    "2028-02-29",
    "2026-02-29",
    "2026-13-01",
    "2026-1-2",
    " 2026-12-24",
    "2026-12-24 ",
    "20261224",
    "261224",
    "691231",
    "700101",
    "2026-12-24T10:00:00",
    "",
    "today",
];

#[test]
fn date_patterns_read_the_same_input() {
    for pattern in ["%Y-%m-%d", "%Y%m%d"] {
        check_readings(
            pattern,
            &DATES,
            |s| {
                NaiveDate::parse_from_str(s, pattern)
                    .ok()
                    .map(|d| d.to_string())
            },
            |s| {
                civil::Date::strptime(pattern, s)
                    .ok()
                    .map(|d| d.to_string())
            },
            &[],
        );
    }
    check_readings(
        "%y%m%d",
        &DATES,
        |s| {
            NaiveDate::parse_from_str(s, "%y%m%d")
                .ok()
                .map(|d| d.to_string())
        },
        |s| {
            civil::Date::strptime("%y%m%d", s)
                .ok()
                .map(|d| d.to_string())
        },
        // The two-digit year that starts the 1900s: 70 in chrono, 69 in jiff.
        &[("691231", Some("2069-12-31"), Some("1969-12-31"))],
    );
}

/// Every two-digit year (the timetable feed's dates): only 69 moves.
#[test]
fn two_digit_years_differ_only_at_69() {
    for year in 0..=99 {
        let text = format!("{year:02}0615");
        let old = NaiveDate::parse_from_str(&text, "%y%m%d").unwrap();
        let new = naive_date(civil::Date::strptime("%y%m%d", &text).unwrap());
        if year == 69 {
            assert_eq!((old.year(), new.year()), (2069, 1969));
        } else {
            assert_eq!(old, new, "{text}");
        }
    }
}

/// The defaults: chrono's date is 1970-01-01, jiff's is in the year 0.
#[test]
fn only_the_default_date_differs() {
    assert_eq!(NaiveDate::default().to_string(), "1970-01-01");
    assert_eq!(civil::Date::default().to_string(), "0000-01-01");
    assert_eq!(NaiveTime::default(), naive_time(civil::Time::default()));
    assert_eq!(
        DateTime::<Utc>::default(),
        utc_instant(Timestamp::default())
    );
}

/// `str::parse`, which serde uses too. jiff reads more forms of a
/// date and an instant, a date out of a full date and time among them;
/// chrono allows spaces and missing leading zeros.
const DIFFERENT_TIMES: &[Difference] = &[
    ("8:30", Some("08:30:00"), None),
    ("08:5", Some("08:05:00"), None),
    (" 08:30", Some("08:30:00"), None),
    ("08:30 ", Some("08:30:00"), None),
    ("08:30:60", Some("08:30:60"), Some("08:30:59")),
];
const DIFFERENT_DATES: &[Difference] = &[
    ("2026-1-2", Some("2026-01-02"), None),
    (" 2026-12-24", Some("2026-12-24"), None),
    ("2026-12-24 ", Some("2026-12-24"), None),
    ("20261224", None, Some("2026-12-24")),
    ("2026-12-24T10:00:00", None, Some("2026-12-24")),
];
const DIFFERENT_INSTANTS: &[Difference] = &[
    (
        "2026-12-24T10:00:60Z",
        Some("2026-12-24T10:00:60Z"),
        Some("2026-12-24T10:00:59Z"),
    ),
    ("2026-12-24T10:00Z", None, Some("2026-12-24T10:00:00Z")),
    ("20261224T100000Z", None, Some("2026-12-24T10:00:00Z")),
    (
        "2026-12-24T10:00:00Z[Europe/London]",
        None,
        Some("2026-12-24T10:00:00Z"),
    ),
];

#[test]
fn time_from_str_differs_only_where_listed() {
    check_readings(
        "time",
        &TIMES,
        |s| s.parse::<NaiveTime>().ok().map(|t| t.to_string()),
        |s| {
            s.parse::<civil::Time>().ok().map(|t| {
                let digits = chrono_digits(i128::from(t.subsec_nanosecond()));
                format!("{t:.digits$}")
            })
        },
        DIFFERENT_TIMES,
    );
}

#[test]
fn date_from_str_differs_only_where_listed() {
    check_readings(
        "date",
        &DATES,
        |s| s.parse::<NaiveDate>().ok().map(|d| d.to_string()),
        |s| s.parse::<civil::Date>().ok().map(|d| d.to_string()),
        DIFFERENT_DATES,
    );
}

#[test]
fn instant_from_str_differs_only_where_listed() {
    check_readings(
        "instant",
        &[
            "2026-12-24T10:00:00Z",
            "2026-12-24T10:00:00.120Z",
            "2026-12-24T10:00:00.123456Z",
            "2026-12-24T10:00:00+01:00",
            "2026-12-24T10:00:00-05:30",
            "2026-12-24 10:00:00Z",
            "2026-12-24t10:00:00z",
            "2026-12-24T10:00:60Z",
            "2026-12-24T10:00Z",
            "2026-12-24T10:00:00",
            "2026-12-24T24:00:00Z",
            "20261224T100000Z",
            "2026-12-24T10:00:00Z[Europe/London]",
            "2026-12-24",
            "",
        ],
        |s| {
            s.parse::<DateTime<Utc>>()
                .ok()
                .map(|at| at.to_rfc3339_opts(SecondsFormat::AutoSi, true))
        },
        |s| s.parse::<Timestamp>().ok().map(chrono_text),
        DIFFERENT_INSTANTS,
    );
}

/// The numbers sqlx puts on the wire for `TIMESTAMPTZ`, `TIME` and `DATE`:
/// microseconds from 2000-01-01, cut towards it, microseconds from midnight,
/// and days from 2000-01-01.
#[test]
fn postgres_binary_values_agree() {
    let epoch = civil::date(2000, 1, 1);
    let midnight = civil::Time::midnight();
    for at in instants_with_fractions() {
        let local = TimeZone::UTC.to_datetime(at);
        assert_eq!(
            (naive(local) - naive(epoch.at(0, 0, 0, 0)))
                .num_microseconds()
                .map(i128::from),
            Some(local.duration_since(epoch.at(0, 0, 0, 0)).as_micros()),
            "{at}"
        );
        assert_eq!(
            (naive_time(local.time()) - naive_time(midnight))
                .num_microseconds()
                .map(i128::from),
            Some(local.time().duration_since(midnight).as_micros()),
            "{at}"
        );
    }
    for date in every_date() {
        assert_eq!(
            (naive_date(date) - naive_date(epoch)).num_days(),
            i64::from((date - epoch).get_days()),
            "{date}"
        );
    }
}

/// Feeds send milliseconds since 1970 as bare numbers. Both libraries refuse
/// a wild one, but jiff stops at the year 9999, so a value past that is a
/// date to chrono and a refusal to jiff. Neither panics.
#[test]
fn out_of_range_milliseconds_are_refused_and_the_limits_differ() {
    for millis in [i64::MIN, i64::MAX] {
        assert!(DateTime::<Utc>::from_timestamp_millis(millis).is_none());
        assert!(Timestamp::from_millisecond(millis).is_err());
    }
    let year_10_000 = 253_402_300_800_000;
    assert!(DateTime::<Utc>::from_timestamp_millis(year_10_000).is_some());
    assert!(Timestamp::from_millisecond(year_10_000).is_err());

    for millis in [-1, 0, 1, 1_787_945_520_000, 1_787_945_520_999] {
        assert_eq!(
            DateTime::<Utc>::from_timestamp_millis(millis),
            Some(utc_instant(Timestamp::from_millisecond(millis).unwrap()))
        );
    }
}
