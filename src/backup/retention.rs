//! Retention by backup state, not by archive series (V-141): all archives
//! of one run carry the same time stamp and are kept or removed together.
//! The rule is Borg's own: the last state of each of the newest days that
//! have one, and the last of each of the newest months.

use std::collections::BTreeSet;

/// The `YYYY-MM-DD_HH-MM` stamp of `<host>-<stamp>[-<name>]`.
#[must_use]
pub fn stamp_of(archive: &str, host: &str) -> Option<String> {
    let rest = archive.strip_prefix(host)?.strip_prefix('-')?;
    let stamp = rest.get(..16)?;
    let shape = stamp.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 | 13 => b == b'-',
        10 => b == b'_',
        _ => b.is_ascii_digit(),
    });
    (shape && matches!(rest.as_bytes().get(16), None | Some(b'-'))).then(|| stamp.to_owned())
}

/// The stamps that stay: the newest of each of the `daily` newest days and
/// of each of the `monthly` newest months.
#[must_use]
pub fn keep(stamps: &[String], daily: usize, monthly: usize) -> BTreeSet<String> {
    let mut sorted: Vec<&String> = stamps.iter().collect();
    sorted.sort();
    sorted.dedup();
    let mut kept = BTreeSet::new();
    for (width, limit) in [(10, daily), (7, monthly)] {
        let mut seen: Vec<&str> = Vec::new();
        for stamp in sorted.iter().rev() {
            let period = &stamp[..width];
            if seen.contains(&period) {
                continue;
            }
            if seen.len() >= limit {
                break;
            }
            seen.push(period);
            kept.insert((*stamp).clone());
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamps(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_stamp_is_read_from_plain_and_suffixed_names() {
        assert_eq!(
            stamp_of("srv-2026-12-18_03-00", "srv").as_deref(),
            Some("2026-12-18_03-00")
        );
        assert_eq!(
            stamp_of("srv-2026-12-18_03-00-chat", "srv").as_deref(),
            Some("2026-12-18_03-00")
        );
        assert_eq!(stamp_of("other-2026-12-18_03-00", "srv"), None);
        assert_eq!(stamp_of("srv-2026-12-18_03-00x", "srv"), None);
        assert_eq!(stamp_of("srv-manual", "srv"), None);
    }

    #[test]
    fn the_newest_state_of_each_recent_day_and_month_stays() {
        let all = stamps(&[
            "2026-10-05_03-00",
            "2026-11-30_03-00",
            "2026-12-01_03-00",
            "2026-12-01_15-00",
            "2026-12-02_03-00",
        ]);
        let kept = keep(&all, 2, 2);
        // two newest days: 12-02 and 12-01 (its later state); months: 12 and 11.
        assert_eq!(
            kept.into_iter().collect::<Vec<_>>(),
            ["2026-11-30_03-00", "2026-12-01_15-00", "2026-12-02_03-00"]
        );
    }
}
