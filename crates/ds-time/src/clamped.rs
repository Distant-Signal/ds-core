use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use crate::{Day, Instant, ParseError, duration, parse};

/// The years chrono reads, which are more than [`Day`] and [`Instant`] hold.
const CHRONO_FIRST: &str = "-262143-01-01";
const CHRONO_LAST: &str = "+262142-12-31";

/// A [`Day`] or [`Instant`] read from text, moved to the nearest end of its
/// type's range if it is outside it.
///
/// It takes all the text chrono does, years past 9999 included, and refuses
/// the rest. It is for a parameter that is cut to a shorter range straight
/// after, such as the end of a history range, where `9999-12-31T23:59:59Z`
/// means "until now". Anything that stores or shows the value should refuse
/// it instead, by reading a [`Day`] or [`Instant`].
///
/// Equality and order are of the values as sent, so a range that is
/// backwards can still be told, even with both ends moved to the same place.
/// One exception: a leap second is read as the second before it, so a range
/// from `:59.5Z` to `:60Z` reads as backwards.
#[must_use]
#[derive(Clone, Copy)]
pub struct Clamped<T> {
    value: T,
    /// Days (for a [`Day`]) or nanoseconds (for an [`Instant`]) since 1970,
    /// as sent.
    sent: i128,
}

impl<T: Copy> Clamped<T> {
    /// The value, inside the range of `T`.
    pub const fn value(self) -> T {
        self.value
    }
}

impl<T> PartialEq for Clamped<T> {
    fn eq(&self, other: &Self) -> bool {
        self.sent == other.sent
    }
}

impl<T> Eq for Clamped<T> {}

impl<T> PartialOrd for Clamped<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for Clamped<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sent.cmp(&other.sent)
    }
}

/// The value it was moved to, as `T` writes it.
impl<T: fmt::Debug> fmt::Debug for Clamped<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}

/// Whether chrono reads a day so many days from 1970.
fn is_read_by_chrono(days: i128) -> Option<bool> {
    let limit = |text| Some(i128::from(parse::sent_date(text)?.days()?));
    Some((limit(CHRONO_FIRST)?..=limit(CHRONO_LAST)?).contains(&days))
}

fn day(text: &str) -> Option<Clamped<Day>> {
    let date = parse::sent_date(text)?;
    let sent = i128::from(date.days()?);
    if !is_read_by_chrono(sent)? {
        return None;
    }
    let end = if sent < 0 { Day::MIN } else { Day::MAX };
    let value = date.civil().map_or(end, Day::from);
    Some(Clamped { value, sent })
}

fn instant(text: &str) -> Option<Clamped<Instant>> {
    let read = parse::sent_instant(text)?;
    let sent = read.nanos()?;
    // The day as written, and the day in UTC.
    let utc_day = sent.div_euclid(duration::days(1).as_nanos());
    if !is_read_by_chrono(read.date().days()?.into())? || !is_read_by_chrono(utc_day)? {
        return None;
    }
    let end = if sent < 0 { Instant::MIN } else { Instant::MAX };
    let value = Instant::from_nanos(sent).unwrap_or(end);
    Some(Clamped { value, sent })
}

impl FromStr for Clamped<Day> {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        day(text).ok_or(ParseError::new("a date such as 2026-12-24"))
    }
}

impl FromStr for Clamped<Instant> {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        instant(text).ok_or(ParseError::new(
            "a date and time with an offset, such as 2026-12-24T10:00:00Z",
        ))
    }
}

crate::deserialize_text!(Clamped<Day>, "a formatted date string");
crate::deserialize_text!(
    Clamped<Instant>,
    "an RFC 3339 formatted date and time string"
);
