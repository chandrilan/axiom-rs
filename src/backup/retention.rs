//! Retention by backup state, not by archive series (V-141): all archives
//! of one run carry the same time stamp and are kept or removed together.
//! The rule is Borg's own: the last state of each of the newest days that
//! have one, and the last of each of the newest months.

use std::collections::BTreeSet;

/// The suffix of the archive of a night that holds the system too (V-461).
pub const FULL: &str = "-full";

/// The sortable stamp `YYYYMMDD_HHMMSS` of one of this host's archives:
/// `<stamp>-<host>[-<name>]` (V-146) or the older
/// `<host>-YYYY-MM-DD_HH-MM[-<name>]`. Anything else (AIO's archives, test
/// archives) has none.
#[must_use]
pub fn stamp_of(archive: &str, host: &str) -> Option<String> {
    new_stamp(archive, host).or_else(|| old_stamp(archive, host))
}

/// Stamp and series name of one of this host's archives: `20261218_030012-srv-chat`
/// is `("20261218_030012", "-chat")`, `20261218_030012-srv` is
/// `("20261218_030012", "")`. Each suffix is a series of its own, so that
/// archives with different stamps of one run never replace each other.
#[must_use]
pub fn series_of(archive: &str, host: &str) -> Option<(String, String)> {
    let stamp = stamp_of(archive, host)?;
    let suffix = if archive.get(..15) == Some(stamp.as_str()) {
        archive.get(16 + host.len()..)?
    } else {
        archive.get(host.len() + 1 + 16..)?
    };
    Some((stamp, suffix.to_owned()))
}

/// The archive an interrupted `borg create` was writing, if `name` is its
/// leftover: `<name>.checkpoint` or `<name>.checkpoint.<n>` (Borg's rule).
#[must_use]
pub fn checkpoint_base(name: &str) -> Option<&str> {
    let (base, rest) = name.rsplit_once(".checkpoint")?;
    let numbered = rest
        .strip_prefix('.')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    (rest.is_empty() || numbered).then_some(base)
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

/// What stays, for several archive series that share their backup states
/// (AXIOM's and AIO's, V-141): the `daily` newest days and `monthly`
/// newest months are chosen over all series together; in each series the
/// last state of each of those days and months stays, and the newest state
/// of the series unless it has `ended`. Returns the kept stamps per series.
#[must_use]
pub fn keep(
    series: &[Vec<String>],
    ended: &[bool],
    daily: usize,
    monthly: usize,
) -> Vec<BTreeSet<String>> {
    let mut all: Vec<&String> = series.iter().flatten().collect();
    all.sort();
    all.dedup();
    let newest = |width: usize, limit: usize| -> Vec<&str> {
        let mut periods: Vec<&str> = Vec::new();
        for stamp in all.iter().rev() {
            let period = &stamp[..width];
            if !periods.contains(&period) {
                if periods.len() >= limit {
                    break;
                }
                periods.push(period);
            }
        }
        periods
    };
    let days = newest(8, daily);
    let months = newest(6, monthly);
    series
        .iter()
        .enumerate()
        .map(|(n, stamps)| {
            let mut sorted: Vec<&String> = stamps.iter().collect();
            sorted.sort();
            let mut kept = BTreeSet::new();
            if let Some(last) = sorted.last().filter(|_| !ended.get(n).is_some_and(|e| *e)) {
                kept.insert((*last).clone());
            }
            for (width, periods) in [(8, &days), (6, &months)] {
                for period in periods {
                    if let Some(last) = sorted.iter().rev().find(|s| s[..width] == **period) {
                        kept.insert((*last).clone());
                    }
                }
            }
            kept
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_borgs_checkpoint_names_are_leftovers() {
        assert_eq!(checkpoint_base("a-srv.checkpoint"), Some("a-srv"));
        assert_eq!(checkpoint_base("a-srv.checkpoint.2"), Some("a-srv"));
        for other in [
            "a-srv",
            "a-srv.checkpoints",
            "a.checkpoint-x",
            "a.checkpoint.",
        ] {
            assert_eq!(checkpoint_base(other), None, "{other}");
        }
    }

    #[test]
    fn the_series_is_the_service_of_an_archive() {
        let pair = |a: &str| series_of(a, "srv");
        assert_eq!(
            pair("20261218_030012-srv"),
            Some(("20261218_030012".to_owned(), String::new()))
        );
        assert_eq!(
            pair("20261218_030145-srv-matrix-chat"),
            Some(("20261218_030145".to_owned(), "-matrix-chat".to_owned()))
        );
        assert_eq!(
            pair("srv-2026-12-18_03-00-chat"),
            Some(("20261218_030000".to_owned(), "-chat".to_owned()))
        );
        assert_eq!(pair("20261218_021606-nextcloud-aio"), None);
    }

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
        let kept = &keep(&[all], &[], 2, 2)[0];
        // two newest days: 12-02 and 12-01 (its later state); months: 12 and 11.
        assert_eq!(
            kept.iter().cloned().collect::<Vec<_>>(),
            ["20261130_030000", "20261201_150000", "20261202_030000"]
        );
    }

    #[test]
    fn days_are_chosen_over_all_series_and_each_series_keeps_its_newest() {
        let ours = stamps(&["20261201_030000", "20261203_030000"]);
        let aio = stamps(&["20261101_020000", "20261202_020000", "20261203_020000"]);
        let kept = keep(&[ours, aio], &[], 2, 0);
        // days: 12-03 and 12-02. Ours has no state on 12-02, so only 12-03
        // stays; AIO keeps both of its states on those days.
        assert_eq!(
            kept[0].iter().cloned().collect::<Vec<_>>(),
            ["20261203_030000"]
        );
        assert_eq!(
            kept[1].iter().cloned().collect::<Vec<_>>(),
            ["20261202_020000", "20261203_020000"]
        );
        // A series that stopped long ago still keeps its newest state.
        let old = [stamps(&["20260101_030000"]), stamps(&["20261203_020000"])];
        // V-461: a series that has ended keeps nothing beyond the days.
        assert!(keep(&old, &[true, false], 1, 0)[0].is_empty());
        let stale = keep(
            &[
                stamps(&["20260101_030000", "20260102_030000"]),
                stamps(&["20261203_020000"]),
            ],
            &[],
            1,
            0,
        );
        assert_eq!(
            stale[0].iter().cloned().collect::<Vec<_>>(),
            ["20260102_030000"]
        );
    }
}
