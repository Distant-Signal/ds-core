//! The workspace's date and time types.
//!
//! | Type | Replaces |
//! |---|---|
//! | [`Instant`] | `chrono::DateTime<Utc>` |
//! | [`OffsetInstant`] | `chrono::DateTime<FixedOffset>` |
//! | [`Day`] | `chrono::NaiveDate` |
//! | [`ClockTime`] | `chrono::NaiveTime` |
//! | [`DayTime`] | `chrono::NaiveDateTime` |
//!
//! chrono is unmaintained, so these are built on jiff, but they write, read
//! and default as chrono's types do: other builds of the services, stored
//! rows, Redis messages and API clients all see that text. A method that
//! does what a chrono method does has its name.
//!
//! - There is no `Deref` to the jiff value, because jiff's own text and
//!   parsing differ. `jiff()` on each type gives the value on purpose.
//! - Parsing accepts and refuses what chrono does, spaces and missing
//!   leading zeros included. The exception is a leap second, which jiff
//!   cannot hold: `:60` reads as `:59`.
//! - The range is jiff's, far inside chrono's. [`Day`] and [`DayTime`] have
//!   the years -9999 to 9999. [`Instant`] and [`OffsetInstant`] end about a
//!   day inside that, at any offset: -9999-01-02T01:59:59Z to
//!   9999-12-30T22:00:00.999999999Z. So `9999-12-31T23:59:59Z` is refused,
//!   though its date is a [`Day`].
//! - Parsing, serde, Postgres and the `checked_` and `_opt` methods refuse a
//!   value outside the range (an error or `None`). As with chrono, an
//!   operator (`+`, `-`) that leaves the range panics.
//! - [`DayTime::and_utc`] and the `From` conversions of `compat` clamp to the
//!   nearest end instead. That suits sentinels and comparisons only. For a
//!   value from a feed, a request or the database, use
//!   [`DayTime::checked_and_utc`] and the `try_` functions of `compat`.
//! - [`Clamped`] reads the text of a [`Day`] or [`Instant`] in any year chrono
//!   takes, for a request parameter that is cut to a shorter range anyway.
//! - Elapsed time is jiff's [`SignedDuration`] and a day of the week jiff's
//!   [`Weekday`]. Their own `Display` and `Debug` are not chrono's text: write
//!   them with [`duration::text`] and [`weekday::short_name`].
//!
//! Time zones are not here: see `common::local_time`.

mod clamped;
mod clock_time;
#[cfg(feature = "chrono-compat")]
pub mod compat;
mod day;
mod day_time;
pub mod duration;
mod instant;
mod offset_instant;
mod ops;
mod parse;
#[cfg(feature = "postgres")]
mod postgres;
mod text;
#[cfg(feature = "ts")]
mod ts;
pub mod weekday;

pub use clamped::Clamped;
pub use clock_time::ClockTime;
pub use day::Day;
pub use day_time::DayTime;
pub use instant::Instant;
pub use jiff::SignedDuration;
pub use jiff::civil::Weekday;
pub use offset_instant::OffsetInstant;
pub use parse::ParseError;
pub use text::SecondsFormat;

/// `Deserialize` from a string, by `FromStr`.
macro_rules! deserialize_text {
    ($ty:ty, $expecting:literal) => {
        impl<'de> serde::Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct Visitor;

                impl serde::de::Visitor<'_> for Visitor {
                    type Value = $ty;

                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str($expecting)
                    }

                    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<$ty, E> {
                        value.parse().map_err(E::custom)
                    }
                }

                deserializer.deserialize_str(Visitor)
            }
        }
    };
}
pub(crate) use deserialize_text;

/// serde as a string: `$text` gives what is written, `FromStr` reads.
macro_rules! serde_as_text {
    ($ty:ty, $expecting:literal, $text:expr) => {
        impl serde::Serialize for $ty {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let text: fn(&$ty) -> _ = $text;
                serializer.collect_str(&text(self))
            }
        }

        crate::deserialize_text!($ty, $expecting);
    };
}
pub(crate) use serde_as_text;
