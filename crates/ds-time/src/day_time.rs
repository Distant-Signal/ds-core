use std::fmt;
use std::str::FromStr;

use jiff::{SignedDuration, civil, tz::Offset};

use crate::{ClockTime, Day, Instant, ParseError, SecondsFormat, ops, parse, text};

/// A date and time of day with no zone: chrono's `NaiveDateTime`.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DayTime(civil::DateTime);

impl DayTime {
    /// -9999-01-01 00:00:00.
    pub const MIN: Self = Self(civil::DateTime::MIN);
    /// 9999-12-31 23:59:59.999999999.
    pub const MAX: Self = Self(civil::DateTime::MAX);

    pub const fn new(day: Day, time: ClockTime) -> Self {
        Self(civil::DateTime::from_parts(day.jiff(), time.jiff()))
    }

    /// The jiff value.
    pub const fn jiff(self) -> civil::DateTime {
        self.0
    }

    pub fn date(self) -> Day {
        self.0.date().into()
    }

    pub fn time(self) -> ClockTime {
        self.0.time().into()
    }

    /// Read as UTC. An [`Instant`] ends about a day inside this type's range
    /// at each end; past that this is [`Instant::MIN`] or [`Instant::MAX`].
    ///
    /// For sentinels and comparisons. A value from a feed, a request or the
    /// database goes through [`Self::checked_and_utc`].
    pub fn and_utc(self) -> Instant {
        self.checked_and_utc().unwrap_or(if self.0.year() < 0 {
            Instant::MIN
        } else {
            Instant::MAX
        })
    }

    /// Read as UTC, `None` outside the range of [`Instant`].
    pub fn checked_and_utc(self) -> Option<Instant> {
        Offset::UTC.to_timestamp(self.0).ok().map(Into::into)
    }

    pub fn checked_add_signed(self, duration: SignedDuration) -> Option<Self> {
        self.0.checked_add(duration).ok().map(Self)
    }

    pub fn checked_sub_signed(self, duration: SignedDuration) -> Option<Self> {
        self.0.checked_sub(duration).ok().map(Self)
    }

    /// Below zero if `earlier` is the later one.
    pub fn signed_duration_since(self, earlier: Self) -> SignedDuration {
        self.0.duration_since(earlier.0)
    }

    /// The date and time in the text by a `strftime` pattern.
    pub fn format(self, pattern: &str) -> impl fmt::Display {
        self.0.strftime(pattern)
    }

    /// Reads by a pattern: see [`Day::parse_from_str`].
    pub fn parse_from_str(text: &str, pattern: &str) -> Result<Self, ParseError> {
        parse::by_pattern(
            text,
            pattern,
            "a date and time in the given format",
            |fields| Some(Self(fields.date()?.to_datetime(fields.time()?))),
        )
    }

    fn write(self, f: &mut fmt::Formatter<'_>, separator: char) -> fmt::Result {
        text::write_date(f, self.0.date())?;
        write!(f, "{separator}")?;
        text::write_time(f, self.0.time(), SecondsFormat::AutoSi)
    }
}

/// 1970-01-01 00:00:00, as in chrono (jiff's is in the year 0).
impl Default for DayTime {
    fn default() -> Self {
        Self::new(Day::default(), ClockTime::default())
    }
}

impl From<civil::DateTime> for DayTime {
    fn from(date_time: civil::DateTime) -> Self {
        Self(date_time)
    }
}

/// With a space: `2026-12-24 10:00:00`.
impl fmt::Display for DayTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, ' ')
    }
}

/// With a `T`, as serde writes it: `2026-12-24T10:00:00`.
impl fmt::Debug for DayTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, 'T')
    }
}

impl FromStr for DayTime {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        parse::date_time(text).map(Self).ok_or(ParseError::new(
            "a date and time such as 2026-12-24T10:00:00",
        ))
    }
}

ops::duration_ops!(DayTime);
crate::serde_as_text!(DayTime, "a formatted date and time string", |at| {
    format!("{at:?}")
});
