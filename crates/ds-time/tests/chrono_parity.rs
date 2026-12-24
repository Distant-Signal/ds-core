//! Every type against the chrono type it replaces.

#![expect(
    clippy::unwrap_used,
    reason = "test code: a panic is the right failure in a test"
)]

use std::fmt::{Debug, Display};
use std::str::FromStr;

use chrono::{
    DateTime, Datelike, FixedOffset, Months, NaiveDate, NaiveDateTime, NaiveTime, SubsecRound,
    TimeDelta, Timelike, Utc,
};
use ds_time::{
    Clamped, ClockTime, Day, DayTime, Instant, OffsetInstant, SecondsFormat, SignedDuration,
    compat, duration, weekday,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Before and after 1970, whole and part seconds, and awkward years.
const INSTANTS: &[&str] = &[
    "2026-12-24T10:00:00Z",
    "2026-12-24T10:00:00.1Z",
    "2026-12-24T10:00:00.120Z",
    "2026-12-24T10:00:00.000001Z",
    "2026-12-24T10:00:00.123456789Z",
    "2026-12-24T23:59:59.999999999Z",
    "2024-02-29T00:00:00Z",
    "2000-01-01T00:00:00Z",
    "1999-12-31T23:59:59.999999999Z",
    "1970-01-01T00:00:00Z",
    "1969-12-31T23:59:59.999999999Z",
    "1969-12-31T23:59:59.5Z",
    "1900-01-01T00:00:00.000000001Z",
    "0999-06-01T01:02:03Z",
    "0000-01-01T00:00:00Z",
    "-0001-12-31T00:00:00Z",
    "9999-12-30T00:00:00Z",
];

const OFFSETS: &[i32] = &[
    0,
    3600,
    -5 * 3600,
    5 * 3600 + 1800,
    -75,
    45,
    -86_399,
    86_399,
];

fn instants() -> impl Iterator<Item = DateTime<Utc>> {
    INSTANTS.iter().map(|text| text.parse().unwrap())
}

fn offset_instants() -> impl Iterator<Item = DateTime<FixedOffset>> {
    instants().flat_map(|at| {
        OFFSETS
            .iter()
            .map(move |&offset| at.with_timezone(&FixedOffset::east_opt(offset).unwrap()))
    })
}

fn same_text<Old, New>(old: Old)
where
    Old: Display + Debug + Serialize + Copy,
    New: Display + Debug + Serialize + DeserializeOwned + From<Old> + PartialEq,
{
    let new = New::from(old);
    assert_eq!(format!("{new}"), format!("{old}"), "Display");
    assert_eq!(format!("{new:?}"), format!("{old:?}"), "Debug");
    let json = serde_json::to_string(&old).unwrap();
    assert_eq!(serde_json::to_string(&new).unwrap(), json, "serde");
    assert!(serde_json::from_str::<New>(&json).unwrap() == new, "{json}");
}

#[test]
fn text_is_the_same() {
    for at in instants() {
        same_text::<_, Instant>(at);
        same_text::<_, DayTime>(at.naive_utc());
        same_text::<_, Day>(at.date_naive());
        same_text::<_, ClockTime>(at.time());
    }
    for at in offset_instants() {
        let new = OffsetInstant::from(at);
        assert_eq!(new.to_string(), at.to_string());
        assert_eq!(format!("{new:?}"), format!("{at:?}"));
        assert_eq!(
            serde_json::to_string(&new).unwrap(),
            serde_json::to_string(&at).unwrap()
        );
    }
}

#[test]
fn rfc3339_is_the_same() {
    let formats = [
        (SecondsFormat::Secs, chrono::SecondsFormat::Secs),
        (SecondsFormat::Millis, chrono::SecondsFormat::Millis),
        (SecondsFormat::Micros, chrono::SecondsFormat::Micros),
        (SecondsFormat::Nanos, chrono::SecondsFormat::Nanos),
        (SecondsFormat::AutoSi, chrono::SecondsFormat::AutoSi),
    ];
    for at in instants() {
        assert_eq!(Instant::from(at).to_rfc3339(), at.to_rfc3339());
        for (new, old) in formats {
            for use_z in [false, true] {
                assert_eq!(
                    Instant::from(at).to_rfc3339_opts(new, use_z),
                    at.to_rfc3339_opts(old, use_z)
                );
            }
        }
    }
    for at in offset_instants() {
        assert_eq!(OffsetInstant::from(at).to_rfc3339(), at.to_rfc3339());
        for (new, old) in formats {
            for use_z in [false, true] {
                assert_eq!(
                    OffsetInstant::from(at).to_rfc3339_opts(new, use_z),
                    at.to_rfc3339_opts(old, use_z)
                );
            }
        }
    }
}

#[test]
fn formatting_by_pattern_is_the_same() {
    // Ordinary years: `%Y` of year 999 or -1 is padded differently.
    for at in offset_instants().filter(|at| (1000..=9999).contains(&at.year())) {
        let new = OffsetInstant::from(at);
        for pattern in [
            "%Y-%m-%d",
            "%H:%M",
            "%H:%M:%S",
            "%a %-d %b",
            "%A %d %B %Y",
            "%H%M",
        ] {
            assert_eq!(
                new.format(pattern).to_string(),
                at.format(pattern).to_string()
            );
        }
        let (local, old) = (new.naive_local(), at.naive_local());
        assert_eq!(
            local.format("%Y%m%dT%H%M%S").to_string(),
            old.format("%Y%m%dT%H%M%S").to_string()
        );
        assert_eq!(
            local.date().format("%y%m%d").to_string(),
            old.date().format("%y%m%d").to_string()
        );
        assert_eq!(
            local.time().format("%H:%M:%S%.3f").to_string(),
            old.time().format("%H:%M:%S%.3f").to_string()
        );
        assert_eq!(
            new.to_utc().format("%Y%m%dT%H%M%SZ").to_string(),
            at.to_utc().format("%Y%m%dT%H%M%SZ").to_string()
        );
    }
}

/// `str::parse` and serde take the text if chrono's do, and read the same.
/// Returns whether they took it.
fn same_parse<Old, New>(text: &str) -> bool
where
    Old: FromStr + DeserializeOwned + Into<New>,
    New: FromStr + DeserializeOwned + PartialEq + Debug,
{
    let json = serde_json::to_string(text).unwrap();
    let old: Option<New> = text.parse::<Old>().ok().map(Into::into);
    let name = std::any::type_name::<New>();
    assert_eq!(text.parse::<New>().ok(), old, "{name} from {text:?}");
    assert_eq!(
        serde_json::from_str::<New>(&json).ok(),
        serde_json::from_str::<Old>(&json).ok().map(Into::into),
        "{name} from JSON {json}"
    );
    old.is_some()
}

const DATE_TEXTS: &[&str] = &[
    "2026-12-24",
    "2026-1-2",
    " 2026-12-24",
    "2026 - 12 - 24",
    "2026- 1- 2",
    "26-12-24",
    "+2026-12-24",
    "-2026-12-24",
    "+02026-12-24",
    "02026-12-24",
    "2026-02-29",
    "2024-02-29",
    "2026-13-01",
    "2026-00-10",
    "2026-01-00",
    "2026-12-032",
    "20261224",
    "2026/12/24",
    "2026-12",
    "2026-12-",
    "",
    " ",
    "x",
    "2026-W52-4",
    "２026-12-24",
];

const TIME_TEXTS: &[&str] = &[
    "10:00:15",
    "8:30:05",
    "8:3:5",
    "10 : 00 : 15",
    " 10:00:15",
    "10:00:15.5",
    "10:00:15.",
    "10:00:15.123456789",
    "10:00:15.1234567899",
    "10:00:15,5",
    "10:00",
    "8:30",
    "10:00:",
    "10",
    "100015",
    "1000",
    "24:00:00",
    "23:59:60",
    "23:59:60.5",
    "10:60:00",
    "10:00:61",
    "10:00:015",
    "",
    "10:00:15 am",
];

const ZONE_TEXTS: &[&str] = &[
    "Z",
    "z",
    "UTC",
    "utc",
    "Utc",
    "+00:00",
    "+01:00",
    "-05:30",
    "\u{2212}05:30",
    "+0100",
    "+01 00",
    "+01 : 00",
    "+01::00",
    "+01",
    "+1:00",
    "+01:0",
    "+01:60",
    "+24:00",
    "+23:59",
    "+01:00:00",
    "",
    "GMT",
    "BST",
    "UT",
    "UTC+1",
    " Z",
    " +01:00",
    "é",
    "01:00",
];

#[test]
fn dates_and_times_parse_as_chrono_parses_them() {
    let mut taken = [0; 2];
    for end in ["", " ", "x", "\n"] {
        for text in DATE_TEXTS {
            taken[0] += usize::from(same_parse::<NaiveDate, Day>(&format!("{text}{end}")));
        }
        for text in TIME_TEXTS {
            taken[1] += usize::from(same_parse::<NaiveTime, ClockTime>(&format!("{text}{end}")));
        }
    }
    assert!(taken[0] > 10 && taken[1] > 10, "{taken:?}");
}

#[test]
fn date_times_and_instants_parse_as_chrono_parses_them() {
    let mut taken = [0; 3];
    for date in DATE_TEXTS {
        for separator in ["T", "t", " ", " T", "T ", "  ", "", "_"] {
            for time in TIME_TEXTS {
                let local = format!("{date}{separator}{time}");
                taken[0] += usize::from(same_parse::<NaiveDateTime, DayTime>(&local));
                for zone in ZONE_TEXTS {
                    let text = format!("{local}{zone}");
                    taken[1] += usize::from(same_parse::<DateTime<Utc>, Instant>(&text));
                    // Equality ignores the offset, so compare the text too.
                    assert_eq!(
                        text.parse::<OffsetInstant>()
                            .ok()
                            .map(OffsetInstant::to_rfc3339),
                        text.parse::<DateTime<FixedOffset>>()
                            .ok()
                            .map(|at| OffsetInstant::from(at).to_rfc3339()),
                        "{text:?}"
                    );
                    let strict = DateTime::parse_from_rfc3339(&text).ok();
                    taken[2] += usize::from(strict.is_some());
                    assert_eq!(
                        OffsetInstant::parse_from_rfc3339(&text)
                            .ok()
                            .map(OffsetInstant::to_rfc3339),
                        strict.map(|at| OffsetInstant::from(at).to_rfc3339()),
                        "strict {text:?}"
                    );
                }
            }
        }
    }
    assert!(taken.iter().all(|&taken| taken > 20), "{taken:?}");
}

#[test]
fn the_loose_forms_requests_may_use_still_parse() {
    for text in [
        "2026-1-2T8:30:00Z",
        "2026-12-24 10:00:00 UTC",
        "2026-12-24T10:00:00\u{2212}05:00",
        "2026-12-24T10:00:00+0100",
    ] {
        assert!(text.parse::<Instant>().is_ok(), "{text}");
    }
    assert!("2026-1-2".parse::<Day>().is_ok());
    assert!("8:30".parse::<ClockTime>().is_ok());
}

#[test]
fn a_leap_second_reads_as_the_second_before() {
    let at: Instant = "2016-12-31T23:59:60Z".parse().unwrap();
    assert_eq!(at.to_rfc3339(), "2016-12-31T23:59:59+00:00");
}

#[test]
fn years_past_9999_are_refused() {
    assert!("+10000-01-01".parse::<Day>().is_err());
    assert!("+10000-01-01T00:00:00Z".parse::<Instant>().is_err());
}

/// `Clamped` takes what chrono takes, gives the nearest value, and orders as
/// chrono does.
#[test]
fn clamped_values_read_as_chrono_reads_them() {
    let years = [
        "2026",
        "-0001",
        "-9999",
        "-10000",
        "9999",
        "+9999",
        "+10000",
        "+12000",
        "-12001",
        "+262142",
        "+262143",
        "-262143",
        "-262144",
        "+999999",
        "+9999999999",
        "10000",
        "26",
    ];
    let days = ["01-01", "02-29", "12-30", "12-31", "13-01", "2-3"];
    let times = [
        "T00:00:00Z",
        "T21:59:59+00:00",
        "T23:59:59Z",
        "T00:00:00+01:00",
        "T23:59:59-23:59",
        "T23:59:59.999999999Z",
        "T24:00:00Z",
        " 10:00:00 UTC",
        "T10:00:00",
        "",
    ];
    let mut dates: Vec<(NaiveDate, Clamped<Day>)> = Vec::new();
    let mut instants: Vec<(DateTime<Utc>, Clamped<Instant>)> = Vec::new();
    for year in years {
        for day in days {
            let text = format!("{year}-{day}");
            let old = text.parse::<NaiveDate>().ok();
            let new = text.parse::<Clamped<Day>>().ok();
            assert_eq!(new.map(Clamped::value), old.map(Day::from), "{text}");
            let json = serde_json::to_string(&text).unwrap();
            assert_eq!(serde_json::from_str::<Clamped<Day>>(&json).ok(), new);
            assert_eq!(serde_json::from_str::<NaiveDate>(&json).ok(), old);
            dates.extend(old.zip(new));
            for time in times {
                let text = format!("{text}{time}");
                let old = text.parse::<DateTime<Utc>>().ok();
                let new = text.parse::<Clamped<Instant>>().ok();
                assert_eq!(new.map(Clamped::value), old.map(Instant::from), "{text}");
                let json = serde_json::to_string(&text).unwrap();
                assert_eq!(serde_json::from_str::<Clamped<Instant>>(&json).ok(), new);
                instants.extend(old.zip(new));
            }
        }
    }
    assert!(dates.len() > 40 && instants.len() > 200);
    for (old, new) in &dates {
        for (other_old, other_new) in &dates {
            assert_eq!(new.cmp(other_new), old.cmp(other_old));
        }
    }
    for (old, new) in &instants {
        for (other_old, other_new) in &instants {
            assert_eq!(new.cmp(other_new), old.cmp(other_old), "{old} {other_old}");
        }
    }
    // Both ends of a backwards range are moved to the same place, and it is
    // still backwards.
    let from: Clamped<Instant> = "+10001-01-01T00:00:00Z".parse().unwrap();
    let to: Clamped<Instant> = "9999-12-31T23:59:59Z".parse().unwrap();
    assert_eq!((from.value(), to.value()), (Instant::MAX, Instant::MAX));
    assert!(from > to);
    // A leap second is read as the second before it.
    let leap: Clamped<Instant> = "2016-12-31T23:59:60Z".parse().unwrap();
    let before: Clamped<Instant> = "2016-12-31T23:59:59.5Z".parse().unwrap();
    assert!(leap < before);
}

/// The last day of year 9999 is a `Day`, but not an `Instant`.
#[test]
fn the_ends_of_the_instant_range_are_exact() {
    assert_eq!(format!("{:?}", Instant::MIN), "-9999-01-02T01:59:59Z");
    assert_eq!(
        format!("{:?}", Instant::MAX),
        "9999-12-30T22:00:00.999999999Z"
    );
    assert_eq!(
        "9999-12-30T22:00:00.999999999Z".parse::<Instant>(),
        Ok(Instant::MAX)
    );
    for text in [
        "9999-12-30T22:00:01Z",
        "9999-12-31T23:59:59Z",
        "-9999-01-01T00:00:00Z",
    ] {
        assert!(text.parse::<Instant>().is_err(), "{text}");
        assert!(text.parse::<OffsetInstant>().is_err(), "{text}");
        assert!(OffsetInstant::parse_from_rfc3339(text).is_err(), "{text}");
        let json = format!("\"{text}\"");
        assert!(serde_json::from_str::<Instant>(&json).is_err(), "{text}");
        assert!(
            serde_json::from_str::<OffsetInstant>(&json).is_err(),
            "{text}"
        );

        let old: DateTime<Utc> = text.parse().unwrap();
        assert_eq!(compat::try_instant(old), None, "{text}");
        assert_eq!(compat::try_offset_instant(old.fixed_offset()), None);
        let end = if text.starts_with('-') {
            Instant::MIN
        } else {
            Instant::MAX
        };
        assert_eq!(Instant::from(old), end, "{text}");

        // The same wall-clock time is a `DayTime`, and its date a `Day`.
        let local = compat::try_day_time(old.naive_utc()).unwrap();
        assert_eq!(local.checked_and_utc(), None, "{text}");
        assert_eq!(local.and_utc(), end, "{text}");
        assert_eq!(compat::try_day(old.date_naive()), Some(local.date()));
    }
    assert_eq!("9999-12-31".parse::<Day>(), Ok(Day::MAX));
    assert_eq!("-9999-01-01".parse::<Day>(), Ok(Day::MIN));
}

#[test]
fn checked_conversions_agree_with_from_inside_the_range() {
    for at in offset_instants() {
        assert_eq!(compat::try_instant(at.to_utc()), Some(at.to_utc().into()));
        assert_eq!(
            compat::try_offset_instant(at).map(OffsetInstant::to_rfc3339),
            Some(at.to_rfc3339())
        );
        let local = at.naive_local();
        assert_eq!(compat::try_day_time(local), Some(local.into()));
        assert_eq!(compat::try_day(local.date()), Some(local.date().into()));
        assert_eq!(
            DayTime::from(at.naive_utc()).checked_and_utc(),
            Some(at.to_utc().into())
        );
    }
    assert_eq!(compat::try_day(NaiveDate::MAX), None);
    assert_eq!(compat::try_day_time(NaiveDateTime::MIN), None);
}

#[test]
fn collections_convert_both_ways() {
    use std::collections::{BTreeMap, HashMap};

    let old: Vec<DateTime<Utc>> = instants().collect();
    let new: Vec<Instant> = compat::slice(&old);
    assert_eq!(new.len(), old.len());
    assert!(new.iter().zip(&old).all(|(new, old)| *new == (*old).into()));
    assert_eq!(compat::vec::<_, Instant>(old.clone()), new);
    assert_eq!(compat::vec::<_, DateTime<Utc>>(new.clone()), old);

    assert_eq!(compat::option(Some(old[0])), Some(new[0]));
    assert_eq!(compat::option::<DateTime<Utc>, Instant>(None), None);

    let names: BTreeMap<NaiveDate, String> = [(old[0].date_naive(), "a".to_owned())].into();
    let moved: BTreeMap<Day, String> = compat::map(names.clone());
    assert_eq!(moved, [(new[0].date_naive(), "a".to_owned())].into());
    assert_eq!(compat::map::<_, _, _, _, BTreeMap<_, _>>(moved), names);
    let times: HashMap<u8, NaiveTime> = [(1, old[0].time())].into();
    let moved: HashMap<u8, ClockTime> = compat::map(times);
    assert_eq!(moved, [(1, new[0].time())].into());
}

#[test]
fn system_times_convert_both_ways() {
    use std::time::SystemTime;

    for at in instants() {
        let system = SystemTime::from(at);
        assert_eq!(Instant::try_from(system).unwrap(), at.into());
        assert_eq!(SystemTime::try_from(Instant::from(at)).unwrap(), system);
    }
    let late: DateTime<Utc> = "9999-12-31T23:59:59Z".parse().unwrap();
    assert!(Instant::try_from(SystemTime::from(late)).is_err());
}

#[test]
fn patterns_parse_as_chrono_parses_them() {
    let date_patterns = ["%Y-%m-%d", "%Y%m%d", "%y%m%d", "%d/%m/%Y", "%d %b %Y"];
    let dates = [
        "2026-12-24",
        "2026-1-2",
        " 2026-12-24",
        "2026-12-24 ",
        "20261224",
        "2026124",
        "261224",
        "690101",
        "700101",
        "000229",
        "26122",
        "2612245",
        "24/12/2026",
        "4/1/2026",
        "31/02/2026",
        "24 Dec 2026",
        "24  dec 2026",
        "24DEC2026",
        "24 December 2026",
        "24 xyz 2026",
        "",
    ];
    let time_patterns = ["%H:%M", "%H:%M:%S"];
    let times = [
        "10:00", "8:30", " 8: 30", "10:00:15", "10:00:60", "24:00", "10:60", "10", "10:00 ", "",
    ];
    let date_time_patterns = [
        "%Y-%m-%d %H:%M",
        "%Y%m%d%H%M%S",
        "%Y%m%dT%H%M%SZ",
        "%Y-%m-%dT%H:%M:%S%.f",
    ];
    let date_times = [
        "2026-12-24 10:00",
        "2026-12-24  8:30",
        "2026-12-2410:00",
        "20261224100015",
        "20261224T100015Z",
        "20261224T100015",
        "2026-12-24T10:00:15",
        "2026-12-24T10:00:15.25",
        "2026-12-24T10:00:15.",
        "2026-12-24T10:00:15.25Z",
        "",
    ];
    let mut taken = 0;
    for pattern in date_patterns {
        for text in dates {
            let old = NaiveDate::parse_from_str(text, pattern).ok().map(Day::from);
            assert_eq!(
                Day::parse_from_str(text, pattern).ok(),
                old,
                "{text:?} {pattern}"
            );
            taken += usize::from(old.is_some());
        }
    }
    for pattern in time_patterns {
        for text in times {
            let old = NaiveTime::parse_from_str(text, pattern).ok();
            assert_eq!(
                ClockTime::parse_from_str(text, pattern).ok(),
                old.map(Into::into),
                "{text:?} {pattern}"
            );
            taken += usize::from(old.is_some());
        }
    }
    for pattern in date_time_patterns {
        for text in date_times {
            let old = NaiveDateTime::parse_from_str(text, pattern).ok();
            assert_eq!(
                DayTime::parse_from_str(text, pattern).ok(),
                old.map(Into::into),
                "{text:?} {pattern}"
            );
            taken += usize::from(old.is_some());
        }
    }
    assert!(taken > 20, "{taken}");
    // A pattern this crate does not read says so, whatever the text.
    for pattern in ["%Y-%j", "%F", "%.3f", "%", "%-d"] {
        for text in ["2026-358", ""] {
            let error = Day::parse_from_str(text, pattern).unwrap_err();
            assert!(error.is_unsupported_pattern(), "{pattern}: {error}");
        }
    }
    let error = Day::parse_from_str("x", "%Y-%m-%d").unwrap_err();
    assert!(!error.is_unsupported_pattern(), "{error}");
}

#[test]
fn defaults_are_the_same() {
    assert_eq!(Instant::default(), DateTime::<Utc>::default().into());
    assert_eq!(DayTime::default(), NaiveDateTime::default().into());
    assert_eq!(Day::default(), NaiveDate::default().into());
    assert_eq!(ClockTime::default(), NaiveTime::default().into());
}

#[test]
fn parts_of_dates_and_instants_are_the_same() {
    for at in instants() {
        let new = Instant::from(at);
        assert_eq!(new.timestamp(), at.timestamp());
        assert_eq!(new.timestamp_millis(), at.timestamp_millis());
        assert_eq!(new.timestamp_micros(), at.timestamp_micros());
        assert_eq!(new.timestamp_nanos_opt(), at.timestamp_nanos_opt());
        for digits in 0..=10 {
            assert_eq!(
                new.trunc_subsecs(digits),
                at.trunc_subsecs(u16::try_from(digits).unwrap()).into()
            );
        }
        let (day, date) = (new.date_naive(), at.date_naive());
        assert_eq!(day.year(), date.year());
        assert_eq!(day.month(), date.month());
        assert_eq!(day.day(), date.day());
        assert_eq!(day.ordinal(), date.ordinal());
        assert_eq!(day.num_days_from_ce(), date.num_days_from_ce());
        assert_eq!(day.succ_opt(), date.succ_opt().map(Into::into));
        assert_eq!(day.pred_opt(), date.pred_opt().map(Into::into));
        assert_eq!(
            weekday::short_name(day.weekday()),
            date.weekday().to_string()
        );
        assert_eq!(
            weekday::long_name(day.weekday()),
            date.format("%A").to_string()
        );
        assert_eq!(
            weekday::num_days_from_monday(day.weekday()),
            date.weekday().num_days_from_monday()
        );
        assert_eq!(
            weekday::number_from_monday(day.weekday()),
            date.weekday().number_from_monday()
        );
        let (clock, time) = (new.time(), at.time());
        assert_eq!(clock.hour(), time.hour());
        assert_eq!(clock.minute(), time.minute());
        assert_eq!(clock.second(), time.second());
        assert_eq!(clock.nanosecond(), time.nanosecond());
        assert_eq!(
            clock.num_seconds_from_midnight(),
            time.num_seconds_from_midnight()
        );
        for part in [0, 30, 59, 60, 1_000_000_000] {
            assert_eq!(
                clock.with_second(part),
                time.with_second(part).map(Into::into)
            );
        }
        assert_eq!(
            clock.with_nanosecond(5),
            time.with_nanosecond(5).map(Into::into)
        );
    }
}

#[test]
fn weekday_names_parse_in_any_case() {
    for name in ["Mon", "monday", "WED", "Thursday", "Thurs", "", "M"] {
        assert_eq!(
            weekday::parse(name).map(|day| weekday::short_name(day).to_owned()),
            name.parse::<chrono::Weekday>()
                .ok()
                .map(|day| day.to_string()),
            "{name:?}"
        );
    }
}

const DELTAS: &[(i64, i64)] = &[
    (0, 0),
    (60, 0),
    (-60, 0),
    (90, 500_000_000),
    (-1, -500_000_000),
    (0, 1),
    (0, -1),
    (86_399, 999_999_999),
    (86_400, 0),
    (-86_400, 0),
    (90_000, 0),
    (-90_000, 0),
    (172_799, 0),
    (31 * 86_400, 0),
    (-400 * 86_400, -7),
];

fn deltas() -> impl Iterator<Item = (SignedDuration, TimeDelta)> {
    DELTAS.iter().map(|&(seconds, nanos)| {
        let delta = TimeDelta::seconds(seconds) + TimeDelta::nanoseconds(nanos);
        (compat::from_chrono_duration(delta), delta)
    })
}

#[test]
fn durations_are_the_same() {
    for (new, old) in deltas() {
        assert_eq!(compat::to_chrono_duration(new), Some(old));
        assert_eq!(duration::text(new), old.to_string());
        assert_eq!(duration::whole_days(new), old.num_days());
        assert_eq!(new.as_hours(), old.num_hours());
        assert_eq!(new.as_mins(), old.num_minutes());
        assert_eq!(new.as_secs(), old.num_seconds());
        assert_eq!(new.as_millis(), i128::from(old.num_milliseconds()));
    }
    assert_eq!(
        compat::from_chrono_duration(TimeDelta::days(3)),
        duration::days(3)
    );
}

#[test]
#[should_panic(expected = "more seconds than an i64 holds")]
fn too_many_days_panic() {
    let _ = duration::days(i64::MAX / 1000);
}

#[test]
fn arithmetic_is_the_same() {
    // Away from the ends of this crate's range, which chrono's goes past.
    for at in instants().filter(|at| (0..9990).contains(&at.year())) {
        let new = Instant::from(at);
        let naive = at.naive_utc();
        for (duration, delta) in deltas() {
            assert_eq!(new + duration, (at + delta).into());
            assert_eq!(new - duration, (at - delta).into());
            assert_eq!(DayTime::from(naive) + duration, (naive + delta).into());
            assert_eq!(DayTime::from(naive) - duration, (naive - delta).into());
            assert_eq!(
                Day::from(naive.date()) + duration,
                (naive.date() + delta).into()
            );
            assert_eq!(
                Day::from(naive.date()) - duration,
                (naive.date() - delta).into()
            );

            let clock = ClockTime::from(naive.time());
            let (time, wrapped) = naive.time().overflowing_add_signed(delta);
            assert_eq!(
                clock.overflowing_add_signed(duration),
                (time.into(), wrapped)
            );
            assert_eq!(clock + duration, (naive.time() + delta).into());
            let (time, wrapped) = naive.time().overflowing_sub_signed(delta);
            assert_eq!(
                clock.overflowing_sub_signed(duration),
                (time.into(), wrapped)
            );
            assert_eq!(clock - duration, (naive.time() - delta).into());
        }
        for other in instants() {
            let since = compat::to_chrono_duration;
            let (other_naive, other_new) = (other.naive_utc(), Instant::from(other));
            assert_eq!(since(new - other_new), Some(at - other));
            assert_eq!(
                since(new.naive_utc() - other_new.naive_utc()),
                Some(naive - other_naive)
            );
            assert_eq!(
                since(new.date_naive() - other_new.date_naive()),
                Some(naive.date() - other_naive.date())
            );
            assert_eq!(
                since(new.time() - other_new.time()),
                Some(naive.time() - other_naive.time())
            );
            assert_eq!(new.cmp(&other_new), at.cmp(&other));
        }
    }
}

#[test]
fn months_and_days_move_the_same() {
    for date in ["2024-01-31", "2024-02-29", "2025-12-15", "2026-03-31"] {
        let date: NaiveDate = date.parse().unwrap();
        for months in [0_u32, 1, 2, 11, 12, 13, 48] {
            assert_eq!(
                Day::from(date).checked_add_months(months.into()),
                date.checked_add_months(Months::new(months)).map(Into::into)
            );
            assert_eq!(
                Day::from(date).checked_sub_months(months.into()),
                date.checked_sub_months(Months::new(months)).map(Into::into)
            );
        }
        for days in [0_u32, 1, 31, 366] {
            let old = chrono::Days::new(days.into());
            assert_eq!(
                Day::from(date).checked_add_days(days.into()),
                date.checked_add_days(old).map(Into::into)
            );
            assert_eq!(
                Day::from(date).checked_sub_days(days.into()),
                date.checked_sub_days(old).map(Into::into)
            );
        }
        let old: Vec<Day> = date.iter_days().take(40).map(Into::into).collect();
        assert_eq!(
            Day::from(date).iter_days().take(40).collect::<Vec<_>>(),
            old
        );
    }
}

#[test]
fn instants_cut_to_a_unit_the_same() {
    use chrono::DurationRound;

    for at in instants().filter(|at| at.timestamp_nanos_opt().is_some()) {
        for seconds in [1, 60, 300, 3600, 86_400] {
            assert_eq!(
                Instant::from(at).duration_trunc(SignedDuration::from_secs(seconds)),
                at.duration_trunc(TimeDelta::seconds(seconds))
                    .ok()
                    .map(Into::into)
            );
        }
        for unit in [SignedDuration::ZERO, SignedDuration::from_secs(-1)] {
            assert_eq!(Instant::from(at).duration_trunc(unit), None);
        }
    }
}

#[test]
fn instants_from_numbers_are_the_same() {
    for number in [0, 1, -1, 1_798_106_400, -62_135_596_801, 1_798_106_400_123] {
        assert_eq!(
            Instant::from_timestamp_millis(number),
            DateTime::from_timestamp_millis(number).map(Into::into)
        );
        assert_eq!(
            Instant::from_timestamp_micros(number),
            DateTime::from_timestamp_micros(number).map(Into::into)
        );
    }
    for (seconds, nanos) in [
        (0, 0),
        (-1, 999_999_999),
        (1_798_106_400, 5),
        (0, 1_000_000_000),
    ] {
        assert_eq!(
            Instant::from_timestamp(seconds, nanos),
            DateTime::from_timestamp(seconds, nanos).map(Into::into)
        );
    }
    assert_eq!(Instant::from_timestamp(i64::MAX, 0), None);
    assert_eq!(Instant::from_timestamp_millis(i64::MIN), None);
}

#[test]
fn offset_instants_compare_by_the_moment() {
    let utc: OffsetInstant = "2026-07-01T10:00:00Z".parse().unwrap();
    let london: OffsetInstant = "2026-07-01T11:00:00+01:00".parse().unwrap();
    assert_eq!(utc, london);
    assert_eq!(utc.cmp(&london), std::cmp::Ordering::Equal);
    assert_eq!(
        std::collections::HashSet::from([utc, london]).len(),
        1,
        "the hash agrees"
    );
    let later = london + SignedDuration::from_hours(1);
    assert_eq!(later.to_rfc3339(), "2026-07-01T12:00:00+01:00");
}

#[test]
fn chrono_values_outside_the_range_become_its_ends() {
    assert_eq!(Instant::from(DateTime::<Utc>::MIN_UTC), Instant::MIN);
    assert_eq!(Instant::from(DateTime::<Utc>::MAX_UTC), Instant::MAX);
    assert_eq!(Day::from(NaiveDate::MIN), Day::MIN);
    assert_eq!(Day::from(NaiveDate::MAX), Day::MAX);
    assert_eq!(DayTime::from(NaiveDateTime::MIN), DayTime::MIN);
    assert_eq!(DayTime::from(NaiveDateTime::MAX), DayTime::MAX);
    assert_eq!(DayTime::MIN.and_utc(), Instant::MIN);
    assert_eq!(DayTime::MAX.and_utc(), Instant::MAX);
    // A leap second.
    let leap = NaiveTime::from_hms_milli_opt(23, 59, 59, 1_500).unwrap();
    assert_eq!(ClockTime::from(leap).to_string(), "23:59:59.500");
    // And back.
    for at in instants() {
        assert_eq!(DateTime::<Utc>::from(Instant::from(at)), at);
    }
    for at in offset_instants() {
        let back = DateTime::<FixedOffset>::from(OffsetInstant::from(at));
        assert_eq!((back, back.offset()), (at, at.offset()));
    }
}

#[test]
fn generated_types_are_the_same() {
    fn check<Old: ts_rs::TS + schemars::JsonSchema, New: ts_rs::TS + schemars::JsonSchema>() {
        let config = ts_rs::Config::default();
        assert_eq!(New::name(&config), Old::name(&config));
        assert_eq!(New::inline(&config), Old::inline(&config));
        assert_eq!(New::schema_name(), Old::schema_name());
        assert_eq!(New::inline_schema(), Old::inline_schema());
        assert_eq!(schemars::schema_for!(New), schemars::schema_for!(Old));
        assert_eq!(
            schemars::schema_for!(Vec<Option<New>>),
            schemars::schema_for!(Vec<Option<Old>>)
        );
    }
    check::<DateTime<Utc>, Instant>();
    check::<DateTime<FixedOffset>, OffsetInstant>();
    check::<NaiveDateTime, DayTime>();
    check::<NaiveDate, Day>();
    check::<NaiveTime, ClockTime>();
}

#[test]
fn postgres_gets_the_same_bytes_and_types() {
    use sqlx::postgres::{PgArgumentBuffer, PgHasArrayType, Postgres};
    use sqlx::{Encode, Type};

    fn check<Old, New>(old: Old)
    where
        Old: for<'q> Encode<'q, Postgres> + Type<Postgres> + PgHasArrayType + Copy,
        New: for<'q> Encode<'q, Postgres> + Type<Postgres> + PgHasArrayType + From<Old>,
    {
        let bytes = |value: &dyn Fn(&mut PgArgumentBuffer)| {
            let mut buffer = PgArgumentBuffer::default();
            value(&mut buffer);
            buffer.to_vec()
        };
        let new = New::from(old);
        assert_eq!(
            bytes(&|buffer| {
                let _ = new.encode_by_ref(buffer).unwrap();
            }),
            bytes(&|buffer| {
                let _ = old.encode_by_ref(buffer).unwrap();
            })
        );
        assert_eq!(new.size_hint(), old.size_hint());
        assert_eq!(New::type_info(), Old::type_info());
        assert_eq!(New::array_type_info(), Old::array_type_info());
        assert_eq!(New::type_info().oid(), Old::type_info().oid());
        assert_eq!(New::array_type_info().oid(), Old::array_type_info().oid());
    }
    for at in offset_instants() {
        check::<_, OffsetInstant>(at);
        check::<_, Instant>(at.to_utc());
        check::<_, DayTime>(at.naive_local());
        check::<_, Day>(at.date_naive());
        check::<_, ClockTime>(at.time());
    }
}
