//! sqlx's traits, as its `chrono` feature has them for chrono's types.
//!
//! Postgres keeps microseconds, so writing cuts the rest off, towards
//! 2000-01-01 as chrono's do. A value this crate cannot hold (`infinity`, a
//! `timestamptz` past 9999-12-30T22:00:00.999999Z) is an error to read; with
//! chrono `infinity` could panic.

use jiff::{SignedDuration, Timestamp, civil, tz::Offset};
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::postgres::types::Oid;
use sqlx::postgres::{
    PgArgumentBuffer, PgHasArrayType, PgTypeInfo, PgValueFormat, PgValueRef, Postgres,
};
use sqlx::{Decode, Encode, Type};

use crate::{ClockTime, Day, DayTime, Instant, OffsetInstant, duration, parse};

const EPOCH: civil::Date = civil::Date::constant(2000, 1, 1);
const MICROS_PER_DAY: i64 = 86_400_000_000;

/// The type and array type numbers are fixed in Postgres's catalogue
/// (`pg_type.dat`).
macro_rules! postgres_type {
    ($ty:ty, $oid:literal, $array_oid:literal) => {
        impl Type<Postgres> for $ty {
            fn type_info() -> PgTypeInfo {
                PgTypeInfo::with_oid(Oid($oid))
            }
        }

        impl PgHasArrayType for $ty {
            fn array_type_info() -> PgTypeInfo {
                PgTypeInfo::with_oid(Oid($array_oid))
            }
        }
    };
}

postgres_type!(Instant, 1184, 1185);
postgres_type!(OffsetInstant, 1184, 1185);
postgres_type!(DayTime, 1114, 1115);
postgres_type!(Day, 1082, 1182);
postgres_type!(ClockTime, 1083, 1183);

fn micros(duration: SignedDuration) -> Result<i64, BoxDynError> {
    Ok(i64::try_from(duration.as_micros())?)
}

impl Encode<'_, Postgres> for Day {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        let days = duration::whole_days(self.jiff().duration_since(EPOCH));
        Encode::<Postgres>::encode(i32::try_from(days)?, buf)
    }

    fn size_hint(&self) -> usize {
        size_of::<i32>()
    }
}

impl<'r> Decode<'r, Postgres> for Day {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        match value.format() {
            PgValueFormat::Binary => {
                let days = <i32 as Decode<Postgres>>::decode(value)?;
                Self::from(EPOCH)
                    .checked_add_days(days.into())
                    .ok_or_else(|| "a Postgres date outside the years -9999 to 9999".into())
            }
            PgValueFormat::Text => Ok(value.as_str()?.parse()?),
        }
    }
}

impl Encode<'_, Postgres> for ClockTime {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        let micros = micros(self.signed_duration_since(Self::MIN))?;
        Encode::<Postgres>::encode(micros, buf)
    }

    fn size_hint(&self) -> usize {
        size_of::<i64>()
    }
}

impl<'r> Decode<'r, Postgres> for ClockTime {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        match value.format() {
            PgValueFormat::Binary => {
                let micros = <i64 as Decode<Postgres>>::decode(value)?;
                // Postgres has a 24:00:00; it reads as midnight.
                Ok(Self::MIN + SignedDuration::from_micros(micros % MICROS_PER_DAY))
            }
            PgValueFormat::Text => Ok(value.as_str()?.parse()?),
        }
    }
}

impl Encode<'_, Postgres> for DayTime {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        let epoch = EPOCH.to_datetime(civil::Time::MIN);
        Encode::<Postgres>::encode(micros(self.jiff().duration_since(epoch))?, buf)
    }

    fn size_hint(&self) -> usize {
        size_of::<i64>()
    }
}

/// The date and time as written, and its offset (zero but in text).
fn date_time(value: PgValueRef<'_>) -> Result<(civil::DateTime, Offset), BoxDynError> {
    match value.format() {
        PgValueFormat::Binary => {
            let micros = <i64 as Decode<Postgres>>::decode(value)?;
            let local = EPOCH
                .to_datetime(civil::Time::MIN)
                .checked_add(SignedDuration::from_micros(micros))?;
            Ok((local, Offset::UTC))
        }
        PgValueFormat::Text => parse::postgres_date_time(value.as_str()?)
            .ok_or_else(|| "not a Postgres date and time in the ISO style".into()),
    }
}

impl<'r> Decode<'r, Postgres> for DayTime {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        Ok(date_time(value)?.0.into())
    }
}

impl Encode<'_, Postgres> for Instant {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        Encode::<Postgres>::encode(self.naive_utc(), buf)
    }

    fn size_hint(&self) -> usize {
        size_of::<i64>()
    }
}

impl<'r> Decode<'r, Postgres> for Instant {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        let (local, offset) = date_time(value)?;
        let at: Timestamp = offset.to_timestamp(local)?;
        Ok(at.into())
    }
}

impl Encode<'_, Postgres> for OffsetInstant {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        Encode::<Postgres>::encode(self.to_utc(), buf)
    }

    fn size_hint(&self) -> usize {
        size_of::<i64>()
    }
}

/// Postgres keeps no offset, so this has UTC's.
impl<'r> Decode<'r, Postgres> for OffsetInstant {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        Ok(<Instant as Decode<Postgres>>::decode(value)?.into())
    }
}
