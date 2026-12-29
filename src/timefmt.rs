//! Formatting of epoch seconds in a given time zone (the local one in
//! production, a fixed one in tests).

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// `epoch` formatted with the strftime pattern `pattern` in `zone`; the
/// plain number if the epoch is out of range.
#[must_use]
pub fn format_epoch(epoch: i64, zone: &TimeZone, pattern: &str) -> String {
    match Timestamp::from_second(epoch) {
        Ok(timestamp) => timestamp
            .to_zoned_datetime(zone.clone())
            .strftime(pattern)
            .to_string(),
        Err(_) => epoch.to_string(),
    }
}

/// Whether `then` lies less than `window` seconds back. A time in the future
/// does not: a clock that ran ahead and was set right must not keep a pause
/// going for the length of the jump.
#[must_use]
pub fn within(then: i64, now: i64, window: i64) -> bool {
    then <= now && now.saturating_sub(then) < window
}

/// The epoch of today's `HH:MM` (as `clock` says) in `zone`, for the day
/// that `now` is in; `None` if the text is not a time of day.
#[must_use]
pub fn clock_today(now: i64, zone: &TimeZone, clock: &str) -> Option<i64> {
    let (hours, minutes) = clock.trim().split_once(':')?;
    let (hours, minutes): (i8, i8) = (hours.parse().ok()?, minutes.parse().ok()?);
    if !(0..24).contains(&hours) || !(0..60).contains(&minutes) {
        return None;
    }
    let today = Timestamp::from_second(now)
        .ok()?
        .to_zoned_datetime(zone.clone());
    let local = today.date().at(hours, minutes, 0, 0);
    let at = zone.to_ambiguous_timestamp(local).compatible().ok()?;
    Some(at.as_second())
}

/// How long something took, the one format everywhere (V-254): the two largest
/// units, `2 d 3 h`, `1 h 2 min`, `5 min 7 s` or `42 s`; whole minutes go
/// without seconds (`20 min`), a negative value counts as zero.
#[must_use]
pub fn duration(seconds: impl TryInto<i64>) -> String {
    let s = seconds.try_into().unwrap_or(i64::MAX).max(0);
    match s {
        86_400.. => format!("{} d {} h", s / 86_400, s % 86_400 / 3600),
        3600.. => format!("{} h {} min", s / 3600, s % 3600 / 60),
        60.. if s % 60 > 0 => format!("{} min {} s", s / 60, s % 60),
        60.. => format!("{} min", s / 60),
        _ => format!("{s} s"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_time_in_the_future_is_not_within_a_window() {
        assert!(super::within(100, 100, 10));
        assert!(super::within(100, 109, 10));
        assert!(!super::within(100, 110, 10));
        assert!(!super::within(3_700, 100, 10));
    }

    use super::*;

    #[test]
    fn durations_are_short_and_name_two_units() {
        let shown = [-3, 45, 125, 3 * 3600 + 120, 2 * 86_400 + 5 * 3600 + 99].map(duration);
        assert_eq!(shown, ["0 s", "45 s", "2 min 5 s", "3 h 2 min", "2 d 5 h"]);
        assert_eq!([1200, 7200].map(duration), ["20 min", "2 h 0 min"]);
    }

    #[test]
    fn a_time_of_day_becomes_an_epoch_of_the_same_day() {
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        let at = |text: &str| clock_today(1_796_868_241, &berlin, text).unwrap();
        assert_eq!(at("05:00") - at("03:00"), 7200);
        assert!(at("03:04") <= 1_796_868_241 && 1_796_868_241 - at("03:04") < 60);
        assert_eq!(clock_today(1_796_868_241, &berlin, "25:00"), None);
        assert_eq!(clock_today(1_796_868_241, &berlin, "soon"), None);
    }

    #[test]
    fn formats_in_the_given_zone() {
        let berlin = TimeZone::get("Europe/Berlin").unwrap();
        assert_eq!(
            format_epoch(1_796_868_241, &berlin, "%Y-%m-%d %H:%M"),
            "2026-12-10 03:04"
        );
        assert_eq!(format_epoch(0, &TimeZone::UTC, "%F"), "1970-01-01");
    }
}
