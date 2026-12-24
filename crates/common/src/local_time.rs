//! [`crate::zone`], [`crate::rail_day`] and [`crate::transit::service_date`]
//! for [`crate::time`]'s types.
//!
//! The rules and names are those modules', so moving a caller is a change of
//! import and types. They go when the last caller has moved.

use jiff::tz::{AmbiguousOffset, Offset};

use crate::time::{ClockTime, Day, DayTime, Instant, OffsetInstant, SignedDuration, duration};
use crate::zone::Zone;

/// What a local wall-clock reading means in a [`Zone`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalTime {
    /// Exactly one instant.
    Single(Instant),
    /// A repeated time (the clocks went back): both instants, in order.
    Ambiguous { earliest: Instant, latest: Instant },
    /// A skipped time (the clocks went forward), or one outside the range of
    /// [`Instant`]: no instant.
    Gap,
}

/// `at` with the zone's offset at that instant. Arithmetic on the result
/// keeps that offset, so convert back to UTC before adding durations across
/// a clock change.
pub fn local(zone: Zone, at: Instant) -> OffsetInstant {
    OffsetInstant::new(at, zone.tz().to_offset(at.jiff()))
}

/// The local date and time at `at`.
pub fn naive_local(zone: Zone, at: Instant) -> DayTime {
    local(zone, at).naive_local()
}

/// The local calendar date at `at`.
pub fn date(zone: Zone, at: Instant) -> Day {
    local(zone, at).date_naive()
}

/// The local time of day at `at`.
pub fn time(zone: Zone, at: Instant) -> ClockTime {
    local(zone, at).time()
}

/// What `local` means in `zone`.
pub fn resolve(zone: Zone, local: DayTime) -> LocalTime {
    let at = |offset: Offset| offset.to_timestamp(local.jiff()).ok().map(Instant::from);
    match zone.tz().to_ambiguous_timestamp(local.jiff()).offset() {
        AmbiguousOffset::Unambiguous { offset } => {
            at(offset).map_or(LocalTime::Gap, LocalTime::Single)
        }
        // `before` is the offset of the first reading, `after` the second's.
        AmbiguousOffset::Fold { before, after } => match (at(before), at(after)) {
            (Some(earliest), Some(latest)) => LocalTime::Ambiguous { earliest, latest },
            _ => LocalTime::Gap,
        },
        AmbiguousOffset::Gap { .. } => LocalTime::Gap,
    }
}

/// The first reading of a repeated time, `None` for a skipped one.
pub fn to_utc_earliest(zone: Zone, local: DayTime) -> Option<Instant> {
    match resolve(zone, local) {
        LocalTime::Single(at) | LocalTime::Ambiguous { earliest: at, .. } => Some(at),
        LocalTime::Gap => None,
    }
}

/// The first reading of a repeated time, and for a skipped time the first
/// reading of the time one hour later. `None` only if neither exists.
pub fn to_utc_gap_shifted(zone: Zone, local: DayTime) -> Option<Instant> {
    to_utc_earliest(zone, local).or_else(|| {
        let later = local.checked_add_signed(SignedDuration::from_hours(1))?;
        to_utc_earliest(zone, later)
    })
}

/// `at` in London ([`local`]).
pub fn london_local(at: Instant) -> OffsetInstant {
    local(Zone::LONDON, at)
}

/// The London calendar date at `at` (not the service date: see
/// [`current_rail_day`] for the 02:00 cutoff).
pub fn london_date(at: Instant) -> Day {
    date(Zone::LONDON, at)
}

/// The London time of day at `at`.
pub fn london_time(at: Instant) -> ClockTime {
    time(Zone::LONDON, at)
}

/// The London date and time at `at`.
pub fn london_naive(at: Instant) -> DayTime {
    naive_local(Zone::LONDON, at)
}

/// What a London wall-clock reading means ([`resolve`]).
pub fn london_resolve(local: DayTime) -> LocalTime {
    resolve(Zone::LONDON, local)
}

/// A London wall-clock time as an instant ([`to_utc_earliest`]).
pub fn london_to_utc_earliest(local: DayTime) -> Option<Instant> {
    to_utc_earliest(Zone::LONDON, local)
}

/// A London wall-clock time as an instant ([`to_utc_gap_shifted`]).
pub fn london_to_utc_gap_shifted(local: DayTime) -> Option<Instant> {
    to_utc_gap_shifted(Zone::LONDON, local)
}

/// A Dublin wall-clock time as an instant ([`to_utc_earliest`]).
pub fn dublin_to_utc_earliest(local: DayTime) -> Option<Instant> {
    to_utc_earliest(Zone::DUBLIN, local)
}

/// `at` in Dublin ([`local`]).
pub fn dublin_local(at: Instant) -> OffsetInstant {
    local(Zone::DUBLIN, at)
}

/// When a rail day starts and ends, in London.
#[expect(clippy::expect_used, reason = "a constant time is always valid")]
fn rail_day_cutoff() -> ClockTime {
    ClockTime::from_hms_opt(2, 0, 0).expect("02:00:00 is a valid time")
}

/// The next rail-day boundary (02:00 Europe/London) strictly after `at`.
///
/// UK clocks change exactly at the 01:00/02:00 boundary in both directions,
/// so local 02:00 itself is never ambiguous or missing on a transition day.
pub fn next_rail_day_boundary(at: Instant) -> Instant {
    let boundary = (current_rail_day(at) + duration::days(1)).and_time(rail_day_cutoff());
    match london_resolve(boundary) {
        LocalTime::Single(at) => at,
        other => panic!(
            "unexpected {other:?} resolving rail-day boundary {boundary} in Europe/London; \
             02:00 local should never be ambiguous or missing"
        ),
    }
}

/// Which rail day `at` falls in: the London date, or the one before it until
/// 02:00.
pub fn current_rail_day(at: Instant) -> Day {
    let local = london_naive(at);
    if local.time() < rail_day_cutoff() {
        local.date() - duration::days(1)
    } else {
        local.date()
    }
}

/// A Europe/London wall-clock time on `date` (a CIF booked time, say) as an
/// instant: the first reading of a repeated time, and the instant one hour
/// later for a skipped one, so no booked time is ever lost.
///
/// A time that has no instant either way is only possible at the ends of
/// [`Instant`]'s range. It is read as UTC and clamped to the end of the
/// range ([`DayTime::and_utc`]), where the chrono version, whose range goes
/// on, gives the time itself. For a date that is not already known to be an
/// ordinary one, use [`london_to_utc_gap_shifted`], which gives `None`.
pub fn london_to_utc(date: Day, time: ClockTime) -> Instant {
    let local = date.and_time(time);
    london_to_utc_gap_shifted(local).unwrap_or_else(|| local.and_utc())
}

/// The service date `at` falls on, for transit networks: its London date.
pub fn service_date(at: Instant) -> Day {
    london_date(at)
}

/// Against the chrono functions, which are pinned by tables of their own.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rail_day, transit, zone};
    use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};

    /// Every 10 minutes, with a part of a second, for two days each side of
    /// the clock changes of 2025 to 2027 and of a plain winter day.
    fn instants() -> impl Iterator<Item = DateTime<Utc>> {
        [
            "2025-03-30",
            "2025-10-26",
            "2026-01-15",
            "2026-03-29",
            "2026-10-25",
            "2027-03-28",
            "2027-10-31",
        ]
        .into_iter()
        .flat_map(|day| {
            let day: DateTime<Utc> = format!("{day}T00:00:00.123456789Z").parse().unwrap();
            (-288..=288).map(move |step| day + TimeDelta::minutes(10 * step))
        })
    }

    fn zones() -> [Zone; 4] {
        [
            Zone::LONDON,
            Zone::DUBLIN,
            Zone::parse("America/New_York").unwrap(),
            Zone::parse("Australia/Lord_Howe").unwrap(),
        ]
    }

    fn old(local: LocalTime) -> zone::LocalTime {
        match local {
            LocalTime::Single(at) => zone::LocalTime::Single(at.into()),
            LocalTime::Ambiguous { earliest, latest } => zone::LocalTime::Ambiguous {
                earliest: earliest.into(),
                latest: latest.into(),
            },
            LocalTime::Gap => zone::LocalTime::Gap,
        }
    }

    #[test]
    fn local_views_match_the_chrono_functions() {
        for at in instants() {
            let new = Instant::from(at);
            for zone in zones() {
                assert_eq!(
                    local(zone, new).to_rfc3339(),
                    zone.local(at).to_rfc3339(),
                    "{zone} {at}"
                );
                assert_eq!(naive_local(zone, new), zone.naive_local(at).into());
                assert_eq!(date(zone, new), zone.date(at).into());
                assert_eq!(time(zone, new), zone.time(at).into());
            }
            assert_eq!(london_local(new), zone::london_local(at).into());
            assert_eq!(london_naive(new), zone::london_naive(at).into());
            assert_eq!(london_date(new), zone::london_date(at).into());
            assert_eq!(london_time(new), zone::london_time(at).into());
            assert_eq!(dublin_local(new), zone::dublin_local(at).into());
            assert_eq!(service_date(new), transit::service_date(at).into());
        }
    }

    #[test]
    fn wall_clock_times_match_the_chrono_functions() {
        let mut skipped = 0;
        let mut repeated = 0;
        for at in instants() {
            let naive: NaiveDateTime = at.naive_utc();
            let new = DayTime::from(naive);
            for zone in zones() {
                let resolved = resolve(zone, new);
                skipped += usize::from(resolved == LocalTime::Gap);
                repeated += usize::from(matches!(resolved, LocalTime::Ambiguous { .. }));
                assert_eq!(old(resolved), zone.resolve(naive), "{zone} {naive}");
                assert_eq!(
                    to_utc_earliest(zone, new),
                    zone.to_utc_earliest(naive).map(Into::into),
                );
                assert_eq!(
                    to_utc_gap_shifted(zone, new),
                    zone.to_utc_gap_shifted(naive).map(Into::into),
                );
            }
            assert_eq!(
                london_to_utc_earliest(new),
                zone::london_to_utc_earliest(naive).map(Into::into)
            );
            assert_eq!(
                london_to_utc_gap_shifted(new),
                zone::london_to_utc_gap_shifted(naive).map(Into::into)
            );
            assert_eq!(
                dublin_to_utc_earliest(new),
                zone::dublin_to_utc_earliest(naive).map(Into::into)
            );
            assert_eq!(
                london_to_utc(new.date(), new.time()),
                rail_day::london_to_utc(naive.date(), naive.time()).into()
            );
        }
        // The dates above do reach both kinds of clock change.
        assert!(skipped > 0 && repeated > 0, "{skipped} {repeated}");
    }

    #[test]
    fn rail_days_match_the_chrono_functions() {
        for at in instants() {
            let new = Instant::from(at);
            assert_eq!(
                current_rail_day(new),
                rail_day::current_rail_day(at).into(),
                "{at}"
            );
            assert_eq!(
                next_rail_day_boundary(new),
                rail_day::next_rail_day_boundary(at).into(),
                "{at}"
            );
        }
        // On the boundary itself, and a nanosecond before.
        for boundary in ["2026-03-29T01:00:00Z", "2026-10-25T02:00:00Z"] {
            let at: DateTime<Utc> = boundary.parse().unwrap();
            for at in [at, at - TimeDelta::nanoseconds(1)] {
                assert_eq!(
                    next_rail_day_boundary(at.into()),
                    rail_day::next_rail_day_boundary(at).into()
                );
            }
        }
    }

    #[test]
    fn the_ends_of_the_range_do_not_panic() {
        for at in [Instant::MIN, Instant::MAX] {
            let _ = london_naive(at);
        }
        assert_eq!(london_resolve(DayTime::MAX), LocalTime::Gap);
        assert_eq!(london_to_utc_gap_shifted(DayTime::MIN), None);
        assert_eq!(london_to_utc_gap_shifted(DayTime::MAX), None);
        assert_eq!(london_to_utc(Day::MAX, ClockTime::MAX), Instant::MAX);
        assert_eq!(london_to_utc(Day::MIN, ClockTime::MIN), Instant::MIN);
    }
}
