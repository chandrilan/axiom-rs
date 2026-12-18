//! Retention by backup state, not by archive series (V-141): all archives
//! of one run carry the same time stamp and are kept or removed together.
//! The rule is Borg's own: the last state of each of the newest days that
//! have one, and the last of each of the newest months.

use std::collections::BTreeSet;

/// The sortable stamp `YYYYMMDD_HHMMSS` of one of this host's archives:
/// `<stamp>-<host>[-<name>]` (V-146) or the older
/// `<host>-YYYY-MM-DD_HH-MM[-<name>]`. Anything else (AIO's archives, test
/// archives) has none.
#[must_use]
pub fn stamp_of(archive: &str, host: &str) -> Option<String> {
    new_stamp(archive, host).or_else(|| old_stamp(archive, host))
}

fn new_stamp(archive: &str, host: &str) -> Option<String> {
    let stamp = archive.get(..15)?;
    let shape = stamp.bytes().enumerate().all(|(i, b)| match i {
        8 => b == b'_',
        _ => b.is_ascii_digit(),
    });
    let rest = archive.get(15..)?.strip_prefix('-')?.strip_prefix(host)?;
    (shape && matches!(rest.as_bytes().first(), None | Some(b'-'))).then(|| stamp.to_owned())
}

fn old_stamp(archive: &str, host: &str) -> Option<String> {
    let rest = archive.strip_prefix(host)?.strip_prefix('-')?;
    let stamp = rest.get(..16)?;
    let shape = stamp.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 | 13 => b == b'-',
        10 => b == b'_',
        _ => b.is_ascii_digit(),
    });
    (shape && matches!(rest.as_bytes().get(16), None | Some(b'-'))).then(|| {
        format!(
            "{}{}{}_{}{}00",
            &stamp[..4],
            &stamp[5..7],
            &stamp[8..10],
            &stamp[11..13],
            &stamp[14..16]
        )
    })
}

/// The stamps that stay: the newest of each of the `daily` newest days and
/// of each of the `monthly` newest months.
#[must_use]
pub fn keep(stamps: &[String], daily: usize, monthly: usize) -> BTreeSet<String> {
    let mut sorted: Vec<&String> = stamps.iter().collect();
    sorted.sort();
    sorted.dedup();
    let mut kept = BTreeSet::new();
    for (width, limit) in [(8, daily), (6, monthly)] {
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
    fn the_stamp_is_read_from_new_and_old_names() {
        assert_eq!(
            stamp_of("20261218_030012-srv", "srv").as_deref(),
            Some("20261218_030012")
        );
        assert_eq!(
            stamp_of("20261218_030012-srv-chat", "srv").as_deref(),
            Some("20261218_030012")
        );
        assert_eq!(
            stamp_of("srv-2026-12-18_03-00-chat", "srv").as_deref(),
            Some("20261218_030000")
        );
        assert_eq!(stamp_of("20261218_021606-nextcloud-aio", "srv"), None);
        assert_eq!(stamp_of("20261218_030012-srvx", "srv"), None);
        assert_eq!(stamp_of("srv-2026-12-18_03-00x", "srv"), None);
        assert_eq!(stamp_of("borg-benchmark-crud2", "srv"), None);
    }

    #[test]
    fn the_newest_state_of_each_recent_day_and_month_stays() {
        let all = stamps(&[
            "20261005_030000",
            "20261130_030000",
            "20261201_030000",
            "20261201_150000",
            "20261202_030000",
        ]);
        let kept = keep(&all, 2, 2);
        // two newest days: 12-02 and 12-01 (its later state); months: 12 and 11.
        assert_eq!(
            kept.into_iter().collect::<Vec<_>>(),
            ["20261130_030000", "20261201_150000", "20261202_030000"]
        );
    }
}
