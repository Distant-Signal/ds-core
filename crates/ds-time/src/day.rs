use std::fmt;
use std::str::FromStr;

use jiff::{SignedDuration, Span, civil};

use crate::{ClockTime, DayTime, ParseError, Weekday, duration, ops, parse, text};

/// A calendar date with no zone: chrono's `NaiveDate`.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(civil::Date);

/// The day chrono counts as 1.
const FIRST_COMMON_ERA_DAY: civil::Date = civil::Date::constant(1, 1, 1);

impl Day {
    /// -9999-01-01.
    pub const MIN: Self = Self(civil::Date::MIN);
    /// 9999-12-31.
    pub const MAX: Self = Self(civil::Date::MAX);

    /// `None` if there is no such day.
    pub fn from_ymd_opt(year: i32, month: u32, day: u32) -> Option<Self> {
        let year = i16::try_from(year).ok()?;
        let month = i8::try_from(month).ok()?;
        let day = i8::try_from(day).ok()?;
        civil::Date::new(year, month, day).ok().map(Self)
    }

    /// The jiff value.
    pub const fn jiff(self) -> civil::Date {
        self.0
    }

    pub fn year(self) -> i32 {
        i32::from(self.0.year())
    }

    /// 1 to 12.
    pub fn month(self) -> u32 {
        u32::from(self.0.month().unsigned_abs())
    }

    /// 1 to 31.
    pub fn day(self) -> u32 {
        u32::from(self.0.day().unsigned_abs())
    }

    /// The day of the year, from 1.
    pub fn ordinal(self) -> u32 {
        u32::from(self.0.day_of_year().unsigned_abs())
    }

    pub fn weekday(self) -> Weekday {
        self.0.weekday()
    }

    /// Days since 0000-12-31, so 0001-01-01 is 1.
    ///
    /// An `i32`, as chrono's: the schedule digests hash its four bytes.
    #[expect(
        clippy::expect_used,
        reason = "the range is under four million days each way"
    )]
    pub fn num_days_from_ce(self) -> i32 {
        let days = duration::whole_days(self.0.duration_since(FIRST_COMMON_ERA_DAY));
        i32::try_from(days + 1).expect("a day number fits an i32")
    }

    /// The next day.
    pub fn succ_opt(self) -> Option<Self> {
        self.0.tomorrow().ok().map(Self)
    }

    /// The day before.
    pub fn pred_opt(self) -> Option<Self> {
        self.0.yesterday().ok().map(Self)
    }

    pub fn checked_add_days(self, days: i64) -> Option<Self> {
        let days = Span::new().try_days(days).ok()?;
        self.0.checked_add(days).ok().map(Self)
    }

    pub fn checked_sub_days(self, days: i64) -> Option<Self> {
        self.checked_add_days(days.checked_neg()?)
    }

    /// The last day of the month if the month is too short.
    pub fn checked_add_months(self, months: i64) -> Option<Self> {
        let months = Span::new().try_months(months).ok()?;
        self.0.checked_add(months).ok().map(Self)
    }

    /// The last day of the month if the month is too short.
    pub fn checked_sub_months(self, months: i64) -> Option<Self> {
        self.checked_add_months(months.checked_neg()?)
    }

    /// Whole days only: 47 hours is one day.
    pub fn checked_add_signed(self, duration: SignedDuration) -> Option<Self> {
        self.checked_add_days(duration::whole_days(duration))
    }

    /// Whole days only: 47 hours is one day.
    pub fn checked_sub_signed(self, duration: SignedDuration) -> Option<Self> {
        self.checked_sub_days(duration::whole_days(duration))
    }

    /// 24 hours for each day from `earlier` to this one.
    pub fn signed_duration_since(self, earlier: Self) -> SignedDuration {
        self.0.duration_since(earlier.0)
    }

    /// This day and every one after it.
    pub fn iter_days(self) -> impl Iterator<Item = Self> {
        std::iter::successors(Some(self), |day| day.succ_opt())
    }

    pub const fn and_time(self, time: ClockTime) -> DayTime {
        DayTime::new(self, time)
    }

    /// `None` if there is no such time.
    pub fn and_hms_opt(self, hour: u32, minute: u32, second: u32) -> Option<DayTime> {
        Some(self.and_time(ClockTime::from_hms_opt(hour, minute, second)?))
    }

    /// The day in the text by a `strftime` pattern.
    pub fn format(self, pattern: &str) -> impl fmt::Display {
        self.0.strftime(pattern)
    }

    /// Reads by a pattern of `%Y %y %m %d %b %H %M %S %.f`, spaces and other
    /// characters. `%y` is 1970 to 2069. With any other `%` item every text is
    /// an error, for which [`ParseError::is_unsupported_pattern`] is true.
    pub fn parse_from_str(text: &str, pattern: &str) -> Result<Self, ParseError> {
        parse::by_pattern(text, pattern, "a date in the given format", |fields| {
            fields.date().map(Self)
        })
    }
}

/// 1970-01-01, as in chrono (jiff's is in the year 0).
impl Default for Day {
    fn default() -> Self {
        Self(civil::Date::constant(1970, 1, 1))
    }
}

impl From<civil::Date> for Day {
    fn from(date: civil::Date) -> Self {
        Self(date)
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        text::write_date(f, self.0)
    }
}

impl fmt::Debug for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Day {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        parse::date(text)
            .map(Self)
            .ok_or(ParseError::new("a date such as 2026-12-24"))
    }
}

ops::duration_ops!(Day);
crate::serde_as_text!(Day, "a formatted date string", |day| *day);
