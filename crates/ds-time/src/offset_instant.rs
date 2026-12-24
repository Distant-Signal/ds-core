use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

use jiff::{SignedDuration, tz::Offset};

use crate::{ClockTime, Day, DayTime, Instant, ParseError, SecondsFormat, ops, parse, text};

/// A moment in time shown at a fixed offset from UTC: chrono's
/// `DateTime<FixedOffset>`.
///
/// Equality, order and hash look at the moment only, as in chrono: 10:00Z
/// equals 11:00+01:00. Arithmetic keeps the offset, so convert to UTC before
/// adding time across a clock change.
#[must_use]
#[derive(Clone, Copy)]
pub struct OffsetInstant {
    at: Instant,
    offset: Offset,
}

impl OffsetInstant {
    pub const fn new(at: Instant, offset: Offset) -> Self {
        Self { at, offset }
    }

    pub const fn to_utc(self) -> Instant {
        self.at
    }

    pub const fn offset(self) -> Offset {
        self.offset
    }

    /// The offset in seconds, above zero if the local time is ahead of UTC.
    pub const fn local_minus_utc(self) -> i32 {
        self.offset.seconds()
    }

    /// The date and time at the offset.
    pub fn naive_local(self) -> DayTime {
        self.offset.to_datetime(self.at.jiff()).into()
    }

    /// The date at the offset.
    pub fn date_naive(self) -> Day {
        self.naive_local().date()
    }

    /// The time of day at the offset.
    pub fn time(self) -> ClockTime {
        self.naive_local().time()
    }

    pub fn checked_add_signed(self, duration: SignedDuration) -> Option<Self> {
        let at = self.at.checked_add_signed(duration)?;
        Some(Self::new(at, self.offset))
    }

    pub fn checked_sub_signed(self, duration: SignedDuration) -> Option<Self> {
        let at = self.at.checked_sub_signed(duration)?;
        Some(Self::new(at, self.offset))
    }

    /// Below zero if `earlier` is the later one.
    pub fn signed_duration_since(self, earlier: Self) -> SignedDuration {
        self.at.signed_duration_since(earlier.at)
    }

    /// The local date and time in the text by a `strftime` pattern.
    pub fn format(self, pattern: &str) -> impl fmt::Display {
        self.at
            .jiff()
            .to_zoned_datetime(self.offset.to_time_zone())
            .strftime(pattern)
    }

    /// `2026-12-24T10:00:00+00:00`. serde writes `Z` for a zero offset.
    pub fn to_rfc3339(self) -> String {
        self.to_rfc3339_opts(SecondsFormat::AutoSi, false)
    }

    /// With `use_z`, `Z` for `+00:00`.
    pub fn to_rfc3339_opts(self, seconds: SecondsFormat, use_z: bool) -> String {
        self.rfc3339(seconds, use_z).to_string()
    }

    fn rfc3339(self, seconds: SecondsFormat, use_z: bool) -> text::Rfc3339 {
        text::Rfc3339 {
            local: self.naive_local().jiff(),
            offset_seconds: self.local_minus_utc(),
            seconds,
            use_z,
        }
    }

    /// Strict RFC 3339, except that a space may stand for the `T`. `str::parse`
    /// also takes spaces, missing leading zeros and offsets such as `+0100`.
    pub fn parse_from_rfc3339(text: &str) -> Result<Self, ParseError> {
        parse::rfc3339(text).ok_or(ParseError::new("an RFC 3339 date and time"))
    }
}

impl From<Instant> for OffsetInstant {
    fn from(at: Instant) -> Self {
        Self::new(at, Offset::UTC)
    }
}

impl PartialEq for OffsetInstant {
    fn eq(&self, other: &Self) -> bool {
        self.at == other.at
    }
}

impl Eq for OffsetInstant {}

impl PartialOrd for OffsetInstant {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OffsetInstant {
    fn cmp(&self, other: &Self) -> Ordering {
        self.at.cmp(&other.at)
    }
}

impl Hash for OffsetInstant {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.at.hash(state);
    }
}

/// `2026-12-24 10:00:00 +00:00`.
impl fmt::Display for OffsetInstant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ", self.naive_local())?;
        text::write_offset(f, self.local_minus_utc())
    }
}

/// `2026-12-24T10:00:00+00:00`.
impl fmt::Debug for OffsetInstant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.naive_local())?;
        text::write_offset(f, self.local_minus_utc())
    }
}

impl FromStr for OffsetInstant {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        parse::instant(text).ok_or(ParseError::new(
            "a date and time with an offset, such as 2026-12-24T10:00:00Z",
        ))
    }
}

ops::duration_ops!(OffsetInstant);
crate::serde_as_text!(
    OffsetInstant,
    "an RFC 3339 formatted date and time string",
    |at| at.rfc3339(SecondsFormat::AutoSi, true)
);
