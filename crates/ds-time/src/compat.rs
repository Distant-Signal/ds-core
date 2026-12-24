//! Conversions to and from chrono, while some crates still use it.
//!
//! chrono's range is wider: see the crate's documentation for the exact ends
//! of these types'. A leap second becomes the second before it. Coming back
//! to chrono always works.
//!
//! - **A value from a feed, a request or the database** goes through a
//!   checked function: [`try_instant`], [`try_offset_instant`], [`try_day`] or
//!   [`try_day_time`]. Outside the range they give `None`.
//! - **`From` clamps** to the nearest end of the range, so chrono's `MIN` and
//!   `MAX` stay the earliest and latest. It is for sentinels, comparisons and
//!   values already known to be in range. Two values past the same end become
//!   equal.
//!
//! [`vec`], [`slice`], [`option`] and [`map`] convert collections at a seam,
//! by `From`, in either direction. For a checked `Vec`, collect the `try_`
//! results into an `Option<Vec<_>>`.

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use jiff::{SignedDuration, tz::Offset};

use crate::{ClockTime, Day, DayTime, Instant, OffsetInstant};

const NANOS_PER_SECOND: u32 = 1_000_000_000;

/// `None` outside the range of [`Instant`], such as 9999-12-31T23:59:59Z.
pub fn try_instant(at: DateTime<Utc>) -> Option<Instant> {
    let nanos = at.timestamp_subsec_nanos() % NANOS_PER_SECOND;
    Instant::from_timestamp(at.timestamp(), nanos)
}

/// `None` outside the range of [`Instant`], whatever the offset.
pub fn try_offset_instant(at: DateTime<FixedOffset>) -> Option<OffsetInstant> {
    let offset = Offset::from_seconds(at.offset().local_minus_utc()).ok()?;
    Some(OffsetInstant::new(try_instant(at.to_utc())?, offset))
}

/// `None` outside the years -9999 to 9999.
pub fn try_day(date: NaiveDate) -> Option<Day> {
    Day::from_ymd_opt(date.year(), date.month(), date.day())
}

/// `None` outside the years -9999 to 9999.
pub fn try_day_time(at: NaiveDateTime) -> Option<DayTime> {
    Some(DayTime::new(try_day(at.date())?, at.time().into()))
}

/// Each item by `From`.
pub fn vec<T, U: From<T>>(items: Vec<T>) -> Vec<U> {
    items.into_iter().map(U::from).collect()
}

/// Each item by `From`, copied.
pub fn slice<T: Copy, U: From<T>>(items: &[T]) -> Vec<U> {
    items.iter().copied().map(U::from).collect()
}

/// The value, if there is one, by `From`.
pub fn option<T, U: From<T>>(item: Option<T>) -> Option<U> {
    item.map(U::from)
}

/// Each key and value of a `HashMap` or `BTreeMap` by `From`, which leaves
/// what is not a time as it is. Keys that clamp to the same end of the range
/// become one.
pub fn map<K, V, K2: From<K>, V2: From<V>, Out: FromIterator<(K2, V2)>>(
    items: impl IntoIterator<Item = (K, V)>,
) -> Out {
    items
        .into_iter()
        .map(|(key, value)| (K2::from(key), V2::from(value)))
        .collect()
}

impl From<NaiveDate> for Day {
    fn from(date: NaiveDate) -> Self {
        try_day(date).unwrap_or(if date.year() < 0 {
            Self::MIN
        } else {
            Self::MAX
        })
    }
}

impl From<Day> for NaiveDate {
    fn from(day: Day) -> Self {
        Self::from_ymd_opt(day.year(), day.month(), day.day()).unwrap_or_default()
    }
}

impl From<NaiveTime> for ClockTime {
    fn from(time: NaiveTime) -> Self {
        Self::from_num_seconds_from_midnight_opt(
            time.num_seconds_from_midnight(),
            // Past a whole second in a leap second.
            time.nanosecond() % NANOS_PER_SECOND,
        )
        .unwrap_or_default()
    }
}

impl From<ClockTime> for NaiveTime {
    fn from(time: ClockTime) -> Self {
        Self::from_num_seconds_from_midnight_opt(
            time.num_seconds_from_midnight(),
            time.nanosecond(),
        )
        .unwrap_or_default()
    }
}

impl From<NaiveDateTime> for DayTime {
    fn from(at: NaiveDateTime) -> Self {
        try_day_time(at).unwrap_or(if at.year() < 0 { Self::MIN } else { Self::MAX })
    }
}

impl From<DayTime> for NaiveDateTime {
    fn from(at: DayTime) -> Self {
        Self::new(at.date().into(), at.time().into())
    }
}

impl From<DateTime<Utc>> for Instant {
    fn from(at: DateTime<Utc>) -> Self {
        try_instant(at).unwrap_or(if at.timestamp() < 0 {
            Self::MIN
        } else {
            Self::MAX
        })
    }
}

impl From<Instant> for DateTime<Utc> {
    fn from(at: Instant) -> Self {
        NaiveDateTime::from(at.naive_utc()).and_utc()
    }
}

impl From<DateTime<FixedOffset>> for OffsetInstant {
    fn from(at: DateTime<FixedOffset>) -> Self {
        // chrono's offsets are under a day, inside jiff's.
        let offset = Offset::from_seconds(at.offset().local_minus_utc()).unwrap_or(Offset::UTC);
        Self::new(at.to_utc().into(), offset)
    }
}

/// An offset of a day or more, which chrono cannot hold, becomes UTC.
impl From<OffsetInstant> for DateTime<FixedOffset> {
    fn from(at: OffsetInstant) -> Self {
        let utc = DateTime::<Utc>::from(at.to_utc());
        match FixedOffset::east_opt(at.local_minus_utc()) {
            Some(offset) => utc.with_timezone(&offset),
            None => utc.fixed_offset(),
        }
    }
}

/// `TimeDelta` as jiff has it.
pub fn from_chrono_duration(delta: chrono::TimeDelta) -> SignedDuration {
    SignedDuration::new(delta.num_seconds(), delta.subsec_nanos())
}

/// `None` past chrono's range, about 292 million years.
pub fn to_chrono_duration(duration: SignedDuration) -> Option<chrono::TimeDelta> {
    chrono::TimeDelta::try_seconds(duration.as_secs())?.checked_add(
        &chrono::TimeDelta::nanoseconds(duration.subsec_nanos().into()),
    )
}
