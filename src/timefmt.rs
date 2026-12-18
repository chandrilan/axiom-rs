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

#[cfg(test)]
mod tests {
    use super::*;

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
