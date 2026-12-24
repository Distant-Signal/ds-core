//! Weekday numbers and names as chrono has them.

use jiff::civil::Weekday;

const ALL: [Weekday; 7] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
    Weekday::Saturday,
    Weekday::Sunday,
];

/// 0 for Monday to 6 for Sunday.
pub fn num_days_from_monday(day: Weekday) -> u32 {
    u32::from(day.to_monday_zero_offset().unsigned_abs())
}

/// 1 for Monday to 7 for Sunday.
pub fn number_from_monday(day: Weekday) -> u32 {
    num_days_from_monday(day) + 1
}

/// `Monday`.
pub const fn long_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

/// `Mon`: what chrono's `Weekday` displays and serialises as.
pub fn short_name(day: Weekday) -> &'static str {
    long_name(day).get(..3).unwrap_or_default()
}

/// The day with this short or long name, in any case.
pub fn parse(name: &str) -> Option<Weekday> {
    ALL.into_iter().find(|day| {
        name.eq_ignore_ascii_case(long_name(*day)) || name.eq_ignore_ascii_case(short_name(*day))
    })
}
