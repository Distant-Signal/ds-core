//! What chrono's `TimeDelta` had and [`SignedDuration`] does not.
//!
//! `num_minutes`, `num_hours` and `num_seconds` are `as_mins`, `as_hours` and
//! `as_secs` on [`SignedDuration`]: all of them cut towards zero.

use jiff::SignedDuration;

const SECONDS_PER_DAY: i64 = 86_400;

/// `days` times 24 hours. Elapsed time, not calendar days: to move a date,
/// use [`crate::Day::checked_add_days`]. Panics past about 10^14 days.
pub const fn days(days: i64) -> SignedDuration {
    match days.checked_mul(SECONDS_PER_DAY) {
        Some(seconds) => SignedDuration::from_secs(seconds),
        None => panic!("the days are more seconds than an i64 holds"),
    }
}

/// The whole days in `duration`, cut towards zero (`num_days`).
pub const fn whole_days(duration: SignedDuration) -> i64 {
    duration.as_secs() / SECONDS_PER_DAY
}

/// ISO 8601 text as chrono writes it: `PT90S`, `-PT0.5S`, `P0D`. The
/// `Display` and `Debug` of [`SignedDuration`] write other text.
pub fn text(duration: SignedDuration) -> String {
    if duration.is_zero() {
        return "P0D".to_owned();
    }
    let sign = if duration.is_negative() { "-" } else { "" };
    let seconds = duration.as_secs().unsigned_abs();
    let nanos = duration.subsec_nanos().unsigned_abs();
    if nanos == 0 {
        return format!("{sign}PT{seconds}S");
    }
    let fraction = format!("{nanos:09}");
    format!("{sign}PT{seconds}.{}S", fraction.trim_end_matches('0'))
}
