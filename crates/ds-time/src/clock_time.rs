use std::fmt;
use std::str::FromStr;

use jiff::{SignedDuration, civil};

use crate::{ParseError, SecondsFormat, parse, text};

const NANOS_PER_SECOND: i128 = 1_000_000_000;
const NANOS_PER_DAY: i128 = 86_400 * NANOS_PER_SECOND;

/// A time of day with no date or zone: chrono's `NaiveTime`.
#[must_use]
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClockTime(civil::Time);

impl ClockTime {
    /// Midnight at the start of the day.
    pub const MIN: Self = Self(civil::Time::MIN);
    /// 23:59:59.999999999.
    pub const MAX: Self = Self(civil::Time::MAX);

    /// `None` if there is no such time.
    pub fn from_hms_opt(hour: u32, minute: u32, second: u32) -> Option<Self> {
        Self::from_hms_nano_opt(hour, minute, second, 0)
    }

    /// `None` if there is no such time.
    pub fn from_hms_milli_opt(hour: u32, minute: u32, second: u32, millis: u32) -> Option<Self> {
        Self::from_hms_nano_opt(hour, minute, second, millis.checked_mul(1_000_000)?)
    }

    /// `None` if there is no such time, a leap second included.
    pub fn from_hms_nano_opt(hour: u32, minute: u32, second: u32, nanos: u32) -> Option<Self> {
        civil::Time::new(
            i8::try_from(hour).ok()?,
            i8::try_from(minute).ok()?,
            i8::try_from(second).ok()?,
            i32::try_from(nanos).ok()?,
        )
        .ok()
        .map(Self)
    }

    /// `None` for 86,400 seconds or more, or a whole second of `nanos`.
    pub fn from_num_seconds_from_midnight_opt(seconds: u32, nanos: u32) -> Option<Self> {
        Self::from_hms_nano_opt(seconds / 3600, seconds / 60 % 60, seconds % 60, nanos)
    }

    /// The jiff value.
    pub const fn jiff(self) -> civil::Time {
        self.0
    }

    pub fn hour(self) -> u32 {
        u32::from(self.0.hour().unsigned_abs())
    }

    pub fn minute(self) -> u32 {
        u32::from(self.0.minute().unsigned_abs())
    }

    pub fn second(self) -> u32 {
        u32::from(self.0.second().unsigned_abs())
    }

    /// The part of the second, 0 to 999,999,999.
    pub fn nanosecond(self) -> u32 {
        self.0.subsec_nanosecond().unsigned_abs()
    }

    /// The part of the second left out.
    pub fn num_seconds_from_midnight(self) -> u32 {
        self.hour() * 3600 + self.minute() * 60 + self.second()
    }

    /// `None` for 60 or more.
    pub fn with_second(self, second: u32) -> Option<Self> {
        Self::from_hms_nano_opt(self.hour(), self.minute(), second, self.nanosecond())
    }

    /// `None` for a whole second or more.
    pub fn with_nanosecond(self, nanos: u32) -> Option<Self> {
        Self::from_hms_nano_opt(self.hour(), self.minute(), self.second(), nanos)
    }

    fn nanos_from_midnight(self) -> i128 {
        i128::from(self.num_seconds_from_midnight()) * NANOS_PER_SECOND
            + i128::from(self.nanosecond())
    }

    /// The time this many nanoseconds after midnight, wrapped at midnight.
    fn wrapped(nanos: i128) -> Self {
        let nanos = nanos.rem_euclid(NANOS_PER_DAY);
        let seconds = u32::try_from(nanos / NANOS_PER_SECOND).ok();
        let subsec = u32::try_from(nanos % NANOS_PER_SECOND).ok();
        seconds
            .zip(subsec)
            .and_then(|(seconds, subsec)| Self::from_num_seconds_from_midnight_opt(seconds, subsec))
            .unwrap_or_default()
    }

    /// The time `duration` later, and the seconds of the days gone past: a
    /// multiple of 86,400, below zero if it went back past midnight.
    pub fn overflowing_add_signed(self, duration: SignedDuration) -> (Self, i64) {
        let nanos = self.nanos_from_midnight() + duration.as_nanos();
        let days = nanos.div_euclid(NANOS_PER_DAY);
        // The days of an i64 of seconds, so their seconds nearly always fit.
        let seconds =
            i64::try_from(days * 86_400).unwrap_or(if days < 0 { i64::MIN } else { i64::MAX });
        (Self::wrapped(nanos), seconds)
    }

    /// The time `duration` earlier, and the seconds of the days gone past: a
    /// multiple of 86,400, above zero if it went back past midnight.
    pub fn overflowing_sub_signed(self, duration: SignedDuration) -> (Self, i64) {
        let nanos = self.nanos_from_midnight() - duration.as_nanos();
        let days = -nanos.div_euclid(NANOS_PER_DAY);
        let seconds =
            i64::try_from(days * 86_400).unwrap_or(if days < 0 { i64::MIN } else { i64::MAX });
        (Self::wrapped(nanos), seconds)
    }

    /// Below zero if `earlier` is the later one.
    pub fn signed_duration_since(self, earlier: Self) -> SignedDuration {
        self.0.duration_since(earlier.0)
    }

    /// The time in the text by a `strftime` pattern.
    pub fn format(self, pattern: &str) -> impl fmt::Display {
        self.0.strftime(pattern)
    }

    /// Reads by a pattern: see [`crate::Day::parse_from_str`].
    pub fn parse_from_str(text: &str, pattern: &str) -> Result<Self, ParseError> {
        parse::by_pattern(text, pattern, "a time in the given format", |fields| {
            fields.time().map(Self)
        })
    }
}

/// Wraps at midnight, as in chrono.
impl std::ops::Add<SignedDuration> for ClockTime {
    type Output = Self;

    fn add(self, duration: SignedDuration) -> Self {
        self.overflowing_add_signed(duration).0
    }
}

/// Wraps at midnight, as in chrono.
impl std::ops::Sub<SignedDuration> for ClockTime {
    type Output = Self;

    fn sub(self, duration: SignedDuration) -> Self {
        self.overflowing_sub_signed(duration).0
    }
}

impl std::ops::AddAssign<SignedDuration> for ClockTime {
    fn add_assign(&mut self, duration: SignedDuration) {
        *self = *self + duration;
    }
}

impl std::ops::SubAssign<SignedDuration> for ClockTime {
    fn sub_assign(&mut self, duration: SignedDuration) {
        *self = *self - duration;
    }
}

impl std::ops::Sub for ClockTime {
    type Output = SignedDuration;

    fn sub(self, earlier: Self) -> SignedDuration {
        self.signed_duration_since(earlier)
    }
}

impl From<civil::Time> for ClockTime {
    fn from(time: civil::Time) -> Self {
        Self(time)
    }
}

impl fmt::Display for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        text::write_time(f, self.0, SecondsFormat::AutoSi)
    }
}

impl fmt::Debug for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The seconds may be left out.
impl FromStr for ClockTime {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        parse::time(text)
            .map(Self)
            .ok_or(ParseError::new("a time such as 10:00:00"))
    }
}

crate::serde_as_text!(ClockTime, "a formatted time string", |time| *time);
