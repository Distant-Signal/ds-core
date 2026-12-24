//! The text chrono writes for dates, times and offsets.

use std::fmt;

use jiff::civil;

/// How many digits of a second's fraction [`crate::Instant::to_rfc3339_opts`]
/// writes. Digits that are left out are cut, not rounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecondsFormat {
    /// None.
    Secs,
    /// Three.
    Millis,
    /// Six.
    Micros,
    /// Nine.
    Nanos,
    /// None, three, six or nine: the fewest that lose nothing.
    AutoSi,
}

pub(crate) fn write_date(f: &mut fmt::Formatter<'_>, date: civil::Date) -> fmt::Result {
    let year = date.year();
    if (0..=9999).contains(&year) {
        write!(f, "{year:04}")?;
    } else {
        write!(f, "{year:+05}")?;
    }
    write!(f, "-{:02}-{:02}", date.month(), date.day())
}

pub(crate) fn write_time(
    f: &mut fmt::Formatter<'_>,
    time: civil::Time,
    seconds: SecondsFormat,
) -> fmt::Result {
    write!(
        f,
        "{:02}:{:02}:{:02}",
        time.hour(),
        time.minute(),
        time.second()
    )?;
    let nanos = time.subsec_nanosecond();
    match seconds {
        SecondsFormat::Secs => Ok(()),
        SecondsFormat::Millis => write!(f, ".{:03}", nanos / 1_000_000),
        SecondsFormat::Micros => write!(f, ".{:06}", nanos / 1_000),
        SecondsFormat::AutoSi if nanos == 0 => Ok(()),
        SecondsFormat::AutoSi if nanos % 1_000_000 == 0 => {
            write!(f, ".{:03}", nanos / 1_000_000)
        }
        SecondsFormat::AutoSi if nanos % 1_000 == 0 => write!(f, ".{:06}", nanos / 1_000),
        SecondsFormat::Nanos | SecondsFormat::AutoSi => write!(f, ".{nanos:09}"),
    }
}

/// `+01:00`, with the seconds if there are any (`-00:01:15`).
pub(crate) fn write_offset(f: &mut fmt::Formatter<'_>, seconds: i32) -> fmt::Result {
    let sign = if seconds < 0 { '-' } else { '+' };
    let seconds = seconds.unsigned_abs();
    write!(f, "{sign}{:02}:{:02}", seconds / 3600, seconds / 60 % 60)?;
    if seconds.is_multiple_of(60) {
        Ok(())
    } else {
        write!(f, ":{:02}", seconds % 60)
    }
}

/// RFC 3339 text: `2026-12-24T10:00:00.120Z`.
pub(crate) struct Rfc3339 {
    pub(crate) local: civil::DateTime,
    pub(crate) offset_seconds: i32,
    pub(crate) seconds: SecondsFormat,
    /// Write a zero offset as `Z`, not `+00:00`.
    pub(crate) use_z: bool,
}

impl fmt::Display for Rfc3339 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_date(f, self.local.date())?;
        f.write_str("T")?;
        write_time(f, self.local.time(), self.seconds)?;
        if self.use_z && self.offset_seconds == 0 {
            return f.write_str("Z");
        }
        // RFC 3339 offsets have no seconds: to the nearest minute.
        let minutes = (self.offset_seconds.abs() + 30) / 60;
        write_offset(f, minutes * 60 * self.offset_seconds.signum())
    }
}
