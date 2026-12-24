//! The generated `TypeScript` and `OpenAPI`: the same as for chrono's types.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use ts_rs::{Config, TS};

use crate::{ClockTime, Day, DayTime, Instant, OffsetInstant};

macro_rules! string_type {
    ($ty:ty, $schema_name:literal, $format:literal) => {
        impl TS for $ty {
            type WithoutGenerics = Self;
            type OptionInnerType = Self;

            fn name(_: &Config) -> String {
                "string".to_owned()
            }

            fn inline(_: &Config) -> String {
                "string".to_owned()
            }
        }

        impl JsonSchema for $ty {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                $schema_name.into()
            }

            fn schema_id() -> Cow<'static, str> {
                concat!("ds_time::", stringify!($ty)).into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({ "type": "string", "format": $format })
            }
        }
    };
}

string_type!(Instant, "DateTime", "date-time");
string_type!(OffsetInstant, "DateTime", "date-time");
string_type!(Day, "NaiveDate", "date");
string_type!(ClockTime, "NaiveTime", "partial-time");
string_type!(DayTime, "NaiveDateTime", "partial-date-time");
