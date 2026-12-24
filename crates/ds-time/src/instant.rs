use std::fmt;
use std::str::FromStr;
use std::time::SystemTime;

use jiff::{SignedDuration, Timestamp, tz::Offset};

use crate::{
    ClockTime, Day, DayTime, OffsetInstant, ParseError, SecondsFormat, ops, text::Rfc3339,
};

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// A moment in time, shown in UTC: chrono's `DateTime<Utc>`.
#[must_use]
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(Timestamp);

impl Instant {
    /// -9999-01-02T01:59:59Z.
    pub const MIN: Self = Self(Timestamp::MIN);
    /// 9999-12-30T22:00:00.999999999Z.
    pub const MAX: Self = Self(Timestamp::MAX);
    /// 1970-01-01T00:00:00Z, also the default.
    pub const UNIX_EPOCH: Self = Self(Timestamp::UNIX_EPOCH);

    pub fn now() -> Self {
        Self(Timestamp::now())
    }

    /// `nanos` counts forward, before 1970 too. `None` for a whole second of
    /// them or more, or outside the range.
    pub fn from_timestamp(seconds: i64, nanos: u32) -> Option<Self> {
        let nanos = i128::from(nanos);
        if nanos >= NANOS_PER_SECOND {
            return None;
        }
        Self::from_nanos(i128::from(seconds) * NANOS_PER_SECOND + nanos)
    }

    pub fn from_timestamp_millis(millis: i64) -> Option<Self> {
        Timestamp::from_millisecond(millis).ok().map(Self)
    }

    pub fn from_timestamp_micros(micros: i64) -> Option<Self> {
        Timestamp::from_microsecond(micros).ok().map(Self)
    }

    pub(crate) fn from_nanos(nanos: i128) -> Option<Self> {
        Timestamp::from_nanosecond(nanos).ok().map(Self)
    }

    /// The jiff value.
    pub const fn jiff(self) -> Timestamp {
        self.0
    }

    /// Units of `nanos` since 1970, rounded down: a moment before 1970 with
    /// part of a unit counts as the unit before, as in chrono.
    fn floor(self, nanos: i128) -> i64 {
        // The range is under 2^58 microseconds, so every use fits.
        i64::try_from(self.0.as_nanosecond().div_euclid(nanos)).unwrap_or_default()
    }

    /// Whole seconds since 1970, rounded down.
    pub fn timestamp(self) -> i64 {
        self.floor(NANOS_PER_SECOND)
    }

    /// Whole milliseconds since 1970, rounded down.
    pub fn timestamp_millis(self) -> i64 {
        self.floor(1_000_000)
    }

    /// Whole microseconds since 1970, rounded down.
    pub fn timestamp_micros(self) -> i64 {
        self.floor(1_000)
    }

    /// `None` before 1677 and after 2262.
    pub fn timestamp_nanos_opt(self) -> Option<i64> {
        i64::try_from(self.0.as_nanosecond()).ok()
    }

    /// The date and time in UTC.
    pub fn naive_utc(self) -> DayTime {
        Offset::UTC.to_datetime(self.0).into()
    }

    /// The date in UTC. For London's, see `common::local_time`.
    pub fn date_naive(self) -> Day {
        self.naive_utc().date()
    }

    /// The time of day in UTC.
    pub fn time(self) -> ClockTime {
        self.naive_utc().time()
    }

    /// Cuts the part of the second to `digits` digits, back in time.
    pub fn trunc_subsecs(self, digits: u32) -> Self {
        let unit = 10_i128.pow(9_u32.saturating_sub(digits));
        self.floored_to(unit).unwrap_or(self)
    }

    /// Back in time to a whole number of `unit`s since 1970. `None` if `unit`
    /// is not above zero.
    pub fn duration_trunc(self, unit: SignedDuration) -> Option<Self> {
        if !unit.is_positive() {
            return None;
        }
        self.floored_to(unit.as_nanos())
    }

    fn floored_to(self, nanos: i128) -> Option<Self> {
        let at = self.0.as_nanosecond();
        Self::from_nanos(at - at.rem_euclid(nanos))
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

    /// The date and time in UTC in the text by a `strftime` pattern.
    pub fn format(self, pattern: &str) -> impl fmt::Display {
        self.0.strftime(pattern)
    }

    /// `2026-12-24T10:00:00+00:00`. serde writes `Z` instead.
    pub fn to_rfc3339(self) -> String {
        self.to_rfc3339_opts(SecondsFormat::AutoSi, false)
    }

    /// With `use_z`, `Z` for `+00:00`.
    pub fn to_rfc3339_opts(self, seconds: SecondsFormat, use_z: bool) -> String {
        self.rfc3339(seconds, use_z).to_string()
    }

    fn rfc3339(self, seconds: SecondsFormat, use_z: bool) -> Rfc3339 {
        Rfc3339 {
            local: self.naive_utc().jiff(),
            offset_seconds: 0,
            seconds,
            use_z,
        }
    }
}

impl From<Timestamp> for Instant {
    fn from(at: Timestamp) -> Self {
        Self(at)
    }
}

/// An error outside the range.
impl TryFrom<SystemTime> for Instant {
    type Error = jiff::Error;

    fn try_from(at: SystemTime) -> Result<Self, jiff::Error> {
        Timestamp::try_from(at).map(Self)
    }
}

/// An error if the platform's clock cannot hold it.
impl TryFrom<Instant> for SystemTime {
    type Error = jiff::Error;

    fn try_from(at: Instant) -> Result<Self, jiff::Error> {
        Self::try_from(at.0)
    }
}

impl From<OffsetInstant> for Instant {
    fn from(at: OffsetInstant) -> Self {
        at.to_utc()
    }
}

/// `2026-12-24 10:00:00 UTC`.
impl fmt::Display for Instant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} UTC", self.naive_utc())
    }
}

/// `2026-12-24T10:00:00Z`.
impl fmt::Debug for Instant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}Z", self.naive_utc())
    }
}

/// Any offset, converted to UTC.
impl FromStr for Instant {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        text.parse::<OffsetInstant>().map(OffsetInstant::to_utc)
    }
}

ops::duration_ops!(Instant);
crate::serde_as_text!(
    Instant,
    "an RFC 3339 formatted date and time string",
    |at| at.rfc3339(SecondsFormat::AutoSi, true)
);
