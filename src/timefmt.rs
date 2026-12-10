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

#[cfg(test)]
mod tests {
    use super::*;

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
