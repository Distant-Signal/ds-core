//! chrono's grammar for dates and times.
//!
//! jiff's parsers are not used for this: they refuse the looser forms chrono
//! takes (`8:30`, `2026-1-2`, spaces around a number) and take others it
//! refuses (`20261224`, a date out of a full date and time).

use std::fmt;

use jiff::{Timestamp, civil, tz::Offset};

use crate::duration::whole_days;
use crate::{Instant, OffsetInstant};

/// Text that is not the date or time it should be, or is outside the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError {
    expected: &'static str,
}

const SUPPORTED_PATTERN: &str =
    "a pattern of %Y, %y, %m, %d, %b, %H, %M, %S and %.f only (the text was not read)";

impl ParseError {
    pub(crate) const fn new(expected: &'static str) -> Self {
        Self { expected }
    }

    /// The pattern given to `parse_from_str` has an item it does not read: a
    /// mistake in the code, whatever the text was.
    pub fn is_unsupported_pattern(&self) -> bool {
        self.expected == SUPPORTED_PATTERN
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected {}", self.expected)
    }
}

impl std::error::Error for ParseError {}

/// What is left to read. Every method takes what it reads off the front, or
/// gives `None`.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a str);

impl<'a> Reader<'a> {
    fn spaces(&mut self) {
        self.0 = self.0.trim_start();
    }

    fn literal(&mut self, wanted: char) -> Option<()> {
        self.0 = self.0.strip_prefix(wanted)?;
        Some(())
    }

    /// One to `max` ASCII digits.
    fn digits(&mut self, max: usize) -> Option<&'a str> {
        let len = self
            .0
            .bytes()
            .take(max)
            .take_while(u8::is_ascii_digit)
            .count();
        let (digits, rest) = self.0.split_at(len);
        self.0 = rest;
        (len > 0).then_some(digits)
    }

    /// Exactly two digits.
    fn two_digits(&mut self) -> Option<i8> {
        self.digits(2).filter(|d| d.len() == 2)?.parse().ok()
    }

    /// Spaces, then one or two digits.
    fn number(&mut self) -> Option<i8> {
        self.spaces();
        self.digits(2)?.parse().ok()
    }

    /// Spaces, then up to four digits, or a sign and any number of them.
    fn year(&mut self) -> Option<i32> {
        self.spaces();
        if self.literal('-').is_some() {
            let year: i32 = self.digits(usize::MAX)?.parse().ok()?;
            Some(-year)
        } else if self.literal('+').is_some() {
            self.digits(usize::MAX)?.parse().ok()
        } else {
            self.digits(4)?.parse().ok()
        }
    }

    /// `2026-12-24`, with spaces allowed before each number and each `-`.
    fn date(&mut self) -> Option<SentDate> {
        let year = self.year()?;
        self.spaces();
        self.literal('-')?;
        let month = self.number()?;
        self.spaces();
        self.literal('-')?;
        let day = self.number()?;
        SentDate::new(year, month, day)
    }

    /// `10:00`, with spaces allowed before each number and the `:`.
    fn hour_minute(&mut self) -> Option<(i8, i8)> {
        let hour = self.number()?;
        self.spaces();
        self.literal(':')?;
        Some((hour, self.number()?))
    }

    /// `:15.250`, with spaces allowed before and after the `:`.
    fn second(&mut self) -> Option<(i8, i32)> {
        self.spaces();
        self.literal(':')?;
        let second = self.number()?;
        Some((second, self.fraction()?))
    }

    /// The nanoseconds of an optional `.` and digits. Digits after the ninth
    /// are dropped.
    fn fraction(&mut self) -> Option<i32> {
        if self.literal('.').is_none() {
            return Some(0);
        }
        let digits = self.digits(9)?;
        let scale = (digits.len()..9).fold(1, |scale, _| scale * 10);
        let nanos = digits.parse::<i32>().ok()? * scale;
        self.0 = self.0.trim_start_matches(|c: char| c.is_ascii_digit());
        Some(nanos)
    }

    fn full_time(&mut self) -> Option<civil::Time> {
        let (hour, minute) = self.hour_minute()?;
        let (second, nanos) = self.second()?;
        time_of(hour, minute, second, nanos)
    }

    /// `Z`, or a sign, two digits, whatever `separator` takes, two digits.
    fn offset(&mut self, separator: impl FnOnce(&mut Self) -> Option<()>) -> Option<Offset> {
        if self.literal('Z').is_some() || self.literal('z').is_some() {
            return Some(Offset::UTC);
        }
        let sign = if self.literal('+').is_some() {
            1
        } else if self.literal('-').is_some() || self.literal('\u{2212}').is_some() {
            -1
        } else {
            return None;
        };
        let hours = i32::from(self.two_digits()?);
        separator(self)?;
        let minutes = i32::from(self.two_digits()?);
        // jiff takes offsets past a day, chrono does not.
        if hours > 23 || minutes > 59 {
            return None;
        }
        Offset::from_seconds(sign * (hours * 3600 + minutes * 60)).ok()
    }

    fn end(&mut self) -> Option<()> {
        self.spaces();
        self.0.is_empty().then_some(())
    }
}

/// A leap second is read as the second before it.
fn time_of(hour: i8, minute: i8, second: i8, nanos: i32) -> Option<civil::Time> {
    let second = if second == 60 { 59 } else { second };
    civil::Time::new(hour, minute, second, nanos).ok()
}

fn instant_of(local: civil::DateTime, offset: Offset) -> Option<OffsetInstant> {
    let at: Timestamp = offset.to_timestamp(local).ok()?;
    Some(OffsetInstant::new(Instant::from(at), offset))
}

/// A real calendar date, in any year.
#[derive(Clone, Copy)]
pub(crate) struct SentDate {
    year: i32,
    month: i8,
    day: i8,
}

const YEARS_PER_CYCLE: i32 = 400;
const DAYS_PER_CYCLE: i64 = 146_097;

impl SentDate {
    fn new(year: i32, month: i8, day: i8) -> Option<Self> {
        let date = Self { year, month, day };
        date.in_first_cycle().map(|_| date)
    }

    /// The same day in the years 0 to 399. The calendar repeats every 400
    /// years, so it exists if this one does.
    fn in_first_cycle(self) -> Option<civil::Date> {
        let year = i16::try_from(self.year.rem_euclid(YEARS_PER_CYCLE)).ok()?;
        civil::Date::new(year, self.month, self.day).ok()
    }

    /// `None` outside the years -9999 to 9999.
    pub(crate) fn civil(self) -> Option<civil::Date> {
        civil::Date::new(i16::try_from(self.year).ok()?, self.month, self.day).ok()
    }

    /// Days since 1970-01-01.
    pub(crate) fn days(self) -> Option<i64> {
        let epoch = civil::Date::constant(1970, 1, 1);
        let days = whole_days(self.in_first_cycle()?.duration_since(epoch));
        Some(days + i64::from(self.year.div_euclid(YEARS_PER_CYCLE)) * DAYS_PER_CYCLE)
    }
}

/// A date and time with an offset, in any year.
pub(crate) struct SentInstant {
    date: SentDate,
    time: civil::Time,
    offset: Offset,
}

impl SentInstant {
    /// The date as written, before the offset.
    pub(crate) fn date(&self) -> SentDate {
        self.date
    }

    /// Nanoseconds since 1970.
    pub(crate) fn nanos(&self) -> Option<i128> {
        let time = self.time.duration_since(civil::Time::MIN).as_nanos();
        let seconds = self.date.days()? * 86_400 - i64::from(self.offset.seconds());
        Some(i128::from(seconds) * 1_000_000_000 + time)
    }
}

pub(crate) fn date(text: &str) -> Option<civil::Date> {
    sent_date(text)?.civil()
}

pub(crate) fn sent_date(text: &str) -> Option<SentDate> {
    let mut reader = Reader(text);
    let date = reader.date()?;
    reader.end()?;
    Some(date)
}

/// The seconds may be left out.
pub(crate) fn time(text: &str) -> Option<civil::Time> {
    let mut reader = Reader(text);
    let (hour, minute) = reader.hour_minute()?;
    let mut with_seconds = reader;
    let (second, nanos) = match with_seconds.second() {
        Some(read) => {
            reader = with_seconds;
            read
        }
        None => (0, 0),
    };
    reader.end()?;
    time_of(hour, minute, second, nanos)
}

/// `2026-12-24T10:00:00`: a capital `T`, and spaces allowed before it.
pub(crate) fn date_time(text: &str) -> Option<civil::DateTime> {
    let mut reader = Reader(text);
    let date = reader.date()?;
    reader.spaces();
    reader.literal('T')?;
    let time = reader.full_time()?;
    reader.end()?;
    Some(date.civil()?.to_datetime(time))
}

/// RFC 3339, loosely: what `str::parse` and serde take.
pub(crate) fn instant(text: &str) -> Option<OffsetInstant> {
    let sent = sent_instant(text)?;
    instant_of(sent.date.civil()?.to_datetime(sent.time), sent.offset)
}

/// [`instant`], in any year.
pub(crate) fn sent_instant(text: &str) -> Option<SentInstant> {
    let mut reader = Reader(text);
    let date = reader.date()?;
    let rest = reader.0.strip_prefix(['T', 't', ' '])?;
    reader = Reader(rest);
    let time = reader.full_time()?;
    reader.spaces();
    let utc = reader
        .0
        .get(..3)
        .is_some_and(|zone| zone.eq_ignore_ascii_case("UTC"));
    let offset = if utc {
        reader.0 = reader.0.get(3..)?;
        Offset::UTC
    } else {
        reader.offset(|reader| {
            reader.0 = reader
                .0
                .trim_start_matches(|c: char| c == ':' || c.is_whitespace());
            Some(())
        })?
    };
    reader.end()?;
    Some(SentInstant { date, time, offset })
}

/// RFC 3339, strictly, apart from a space for the `T`.
pub(crate) fn rfc3339(text: &str) -> Option<OffsetInstant> {
    let mut reader = Reader(text);
    let year = reader.digits(4).filter(|y| y.len() == 4)?.parse().ok()?;
    reader.literal('-')?;
    let month = reader.two_digits()?;
    reader.literal('-')?;
    let day = reader.two_digits()?;
    let rest = reader.0.strip_prefix(['T', 't', ' '])?;
    reader = Reader(rest);
    let hour = reader.two_digits()?;
    reader.literal(':')?;
    let minute = reader.two_digits()?;
    reader.literal(':')?;
    let second = reader.two_digits()?;
    let nanos = reader.fraction()?;
    let offset = reader.offset(|reader| reader.literal(':'))?;
    if !reader.0.is_empty() {
        return None;
    }
    let date = civil::Date::new(year, month, day).ok()?;
    instant_of(
        date.to_datetime(time_of(hour, minute, second, nanos)?),
        offset,
    )
}

/// `2026-12-24 10:00:00.250+00`: how Postgres writes a `timestamp` or, with
/// the offset, a `timestamptz` outside the binary protocol.
#[cfg(feature = "postgres")]
pub(crate) fn postgres_date_time(text: &str) -> Option<(civil::DateTime, Offset)> {
    let mut reader = Reader(text);
    let date = reader.date()?.civil()?;
    reader.literal(' ')?;
    let local = date.to_datetime(reader.full_time()?);
    if reader.0.is_empty() {
        return Some((local, Offset::UTC));
    }
    let sign = if reader.literal('+').is_some() {
        1
    } else {
        reader.literal('-')?;
        -1
    };
    let mut seconds = i32::from(reader.two_digits()?) * 3600;
    for unit in [60, 1] {
        if reader.literal(':').is_some() {
            seconds += i32::from(reader.two_digits()?) * unit;
        }
    }
    reader.end()?;
    Some((local, Offset::from_seconds(sign * seconds).ok()?))
}

/// What a pattern found.
#[derive(Default)]
pub(crate) struct Fields {
    year: Option<i16>,
    month: Option<i8>,
    day: Option<i8>,
    hour: Option<i8>,
    minute: Option<i8>,
    second: i8,
    nanos: i32,
}

impl Fields {
    pub(crate) fn date(&self) -> Option<civil::Date> {
        civil::Date::new(self.year?, self.month?, self.day?).ok()
    }

    /// The seconds may be missing, the hour and minute not.
    pub(crate) fn time(&self) -> Option<civil::Time> {
        time_of(self.hour?, self.minute?, self.second, self.nanos)
    }
}

const MONTHS: [(&str, i8); 12] = [
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
];

/// Reads `text` by a chrono pattern made of `%Y %y %m %d %b %H %M %S %.f`,
/// spaces (any number of them, or none) and other characters (exactly
/// those). `build` makes the value of what was found.
pub(crate) fn by_pattern<T>(
    text: &str,
    pattern: &str,
    expected: &'static str,
    build: impl FnOnce(&Fields) -> Option<T>,
) -> Result<T, ParseError> {
    if !is_supported(pattern) {
        return Err(ParseError::new(SUPPORTED_PATTERN));
    }
    read_pattern(text, pattern)
        .and_then(|fields| build(&fields))
        .ok_or(ParseError::new(expected))
}

/// Whether [`read_pattern`] knows every `%` item.
fn is_supported(pattern: &str) -> bool {
    let mut items = pattern.chars();
    while let Some(item) = items.next() {
        let known = item != '%'
            || match items.next() {
                Some('.') => items.next() == Some('f'),
                Some(item) => "YymdbHMS".contains(item),
                None => false,
            };
        if !known {
            return false;
        }
    }
    true
}

fn read_pattern(text: &str, pattern: &str) -> Option<Fields> {
    let mut reader = Reader(text);
    let mut fields = Fields::default();
    let mut items = pattern.chars();
    while let Some(item) = items.next() {
        if item.is_whitespace() {
            reader.spaces();
            continue;
        }
        if item != '%' {
            reader.literal(item)?;
            continue;
        }
        match items.next()? {
            'Y' => fields.year = Some(i16::try_from(reader.year()?).ok()?),
            'y' => {
                // As in chrono: 70 to 99 are the 1900s, the rest the 2000s.
                let year = i16::from(reader.number()?);
                fields.year = Some(if year < 70 { 2000 + year } else { 1900 + year });
            }
            'm' => fields.month = Some(reader.number()?),
            'd' => fields.day = Some(reader.number()?),
            'b' => {
                let name = reader.0.get(..3)?;
                let (_, month) = MONTHS
                    .into_iter()
                    .find(|(month, _)| name.eq_ignore_ascii_case(month))?;
                fields.month = Some(month);
                reader.0 = reader.0.get(3..)?;
            }
            'H' => fields.hour = Some(reader.number()?),
            'M' => fields.minute = Some(reader.number()?),
            'S' => fields.second = reader.number()?,
            '.' if items.next() == Some('f') => fields.nanos = reader.fraction()?,
            _ => return None,
        }
    }
    reader.0.is_empty().then_some(fields)
}
