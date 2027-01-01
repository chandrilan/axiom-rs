//! The nightly measurements: used and free bytes of the file systems that
//! matter, the data of the trends and the storage forecast. Every command
//! has a time limit; a measurement that fails is left out. Never fails.

use crate::exec::{Command, Runner};
use crate::history::History;
use crate::log::Logger;
use crate::paths::Paths;
use serde_json::json;
use std::path::Path;
use std::time::Duration;

fn is_mount(runner: &dyn Runner, path: &Path) -> bool {
    let shown = path.display().to_string();
    let command = Command::new("mountpoint", &["-q", "--", &shown], Duration::from_secs(15));
    runner.run(&command).is_ok_and(|out| out.success())
}

/// The sizes `(used, free)` in bytes from the last line of `df -P -B1`.
pub(crate) fn parse_df(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().last()?;
    let mut fields = line.split_whitespace().skip(2);
    let number = |field: Option<&str>| {
        field
            .filter(|f| (1..=15).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|f| f.parse::<u64>().ok())
    };
    let used = number(fields.next())?;
    let free = number(fields.next())?;
    Some((used, free))
}

/// Records one `mnt` event per mounted file system (`root`, `backup`,
/// `raid`). A disk that is not mounted would show the numbers of the file
/// system below it and distort the forecast, so it is left out.
pub fn record(runner: &dyn Runner, history: &History, logger: &Logger, paths: &Paths, now: i64) {
    let mut entries = vec![
        ("root", Path::new("/").to_path_buf()),
        ("backup", paths.backup_mount()),
    ];
    entries.extend(paths.data_mount().map(|data| ("raid", data)));
    for (name, path) in entries {
        if name != "root" && !is_mount(runner, &path) {
            continue;
        }
        let shown = path.display().to_string();
        let command = Command::new("df", &["-P", "-B1", "--", &shown], Duration::from_secs(15));
        let Ok(out) = runner.run(&command) else {
            continue;
        };
        if !out.success() {
            continue;
        }
        let Some((used, free)) = parse_df(&out.stdout) else {
            continue;
        };
        let mut fields = vec![("p", json!(name)), ("u", json!(used)), ("f", json!(free))];
        // Which file system it is: another one is a disk swap (V-590), another
        // type a conversion (V-650).
        let command = Command::new(
            "findmnt",
            &["-n", "-o", "FSTYPE,UUID", "--target", &shown],
            Duration::from_secs(15),
        );
        if let Some(id) = runner
            .run(&command)
            .ok()
            .filter(crate::exec::Output::success)
        {
            let mut words = id.stdout.split_whitespace();
            let kind = words.next();
            if let Some(id) = words.next() {
                fields.push(("id", json!(id)));
            }
            if let Some(kind) = kind {
                fields.push(("t", json!(kind)));
            }
        }
        history.record(logger, now, "mnt", None, &fields);
    }
}

/// A night comes every 24 hours; so much later one has left no measurement.
const GAP: i64 = 30 * 3600;

/// V-754: a night that ended early, failed or never ran leaves no numbers of
/// the disks. The monitor then takes them and says so. A machine that never
/// measured has no gap.
pub fn fill_gap(runner: &dyn Runner, history: &History, logger: &Logger, paths: &Paths, now: i64) {
    let last = history
        .events(&crate::history::Query {
            kind: Some("mnt".to_owned()),
            since: None,
            until: None,
        })
        .ok()
        .and_then(|events| events.last().map(|e| e.time));
    if let Some(last) = last
        && now - last > GAP
    {
        logger.warn(&format!(
            "No measurement of the disks for {} hours: a night left none. Measured now.",
            (now - last) / 3600
        ));
        record(runner, history, logger, paths, now);
    }
}

/// Records one `repo` event per Borg repository: its size in bytes
/// (`du -sb`, five minutes at most). A repository that is missing, is a
/// symlink or cannot be measured is left out.
pub fn record_repositories(
    runner: &dyn Runner,
    history: &History,
    logger: &Logger,
    repositories: &[(&str, String)],
    now: i64,
) {
    for (id, path) in repositories {
        let is_dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
        if !is_dir {
            continue;
        }
        let command = Command::new("du", &["-sb", "--", path], Duration::from_mins(5));
        let Ok(out) = runner.run(&command) else {
            continue;
        };
        if !out.success() {
            continue;
        }
        let bytes = out.stdout.split_whitespace().next().unwrap_or("");
        if !(1..=15).contains(&bytes.len()) || !bytes.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(bytes) = bytes.parse::<u64>() else {
            continue;
        };
        history.record(
            logger,
            now,
            "repo",
            None,
            &[("n", json!(id)), ("b", json!(bytes))],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Query;
    use crate::testing::Bench;

    #[test]
    fn df_output_is_parsed_strictly() {
        let text = "Filesystem 1-blocks Used Available Capacity Mounted on\n/dev/sda1 1000 400 600 40% /\n";
        assert_eq!(parse_df(text), Some((400, 600)));
        assert_eq!(parse_df("x y z"), None);
        assert_eq!(parse_df("a b 1x 2 3 4"), None);
        assert_eq!(parse_df("a b 1234567890123456 2 3 4"), None);
        assert_eq!(parse_df(""), None);
    }

    #[test]
    fn a_night_without_a_measurement_is_made_up() {
        // V-754.
        let bench = Bench::new();
        bench.route("df -P -B1 -- /", "h 1 400 600 40% /\n");
        let count = || {
            let query = Query {
                kind: Some("mnt".to_owned()),
                ..Query::default()
            };
            bench.history.events(&query).unwrap().len()
        };
        let look = |now| {
            fill_gap(
                bench.runner.as_ref(),
                &bench.history,
                &bench.logger,
                &bench.paths,
                now,
            );
        };
        look(1_000_000);
        assert_eq!(count(), 0, "never measured is no gap");
        bench
            .history
            .try_record(1_000_000, "mnt", None, &[])
            .unwrap();
        look(1_000_000 + GAP);
        assert_eq!(count(), 1);
        look(1_000_000 + GAP + 1);
        assert_eq!(count(), 2);
    }

    #[test]
    fn only_mounted_disks_are_recorded() {
        let bench = Bench::new();
        let backup = bench.paths.backup_mount().display().to_string();
        let raid = bench.paths.data_mount().unwrap().display().to_string();
        bench.route("df -P -B1 -- /", "h 1 400 600 40% /\n");
        bench.route("findmnt -n -o FSTYPE,UUID --target /", "btrfs 1234-abcd\n");
        bench.route(&format!("mountpoint -q -- {backup}"), "");
        bench.route(&format!("df -P -B1 -- {backup}"), "h 1 10 20 33% /b\n");
        crate::aio::tests::answer(&bench.runner, &format!("mountpoint -q -- {raid}"), 1, "");
        record(
            bench.runner.as_ref(),
            &bench.history,
            &bench.logger,
            &bench.paths,
            1_796_868_000,
        );
        let events = bench
            .history
            .events(&Query {
                kind: Some("mnt".to_owned()),
                ..Query::default()
            })
            .unwrap();
        let shown: Vec<String> = events
            .into_iter()
            .map(|e| serde_json::Value::Object(e.data).to_string())
            .collect();
        assert_eq!(
            shown,
            [
                r#"{"p":"root","u":400,"f":600,"id":"1234-abcd","t":"btrfs"}"#,
                r#"{"p":"backup","u":10,"f":20}"#
            ]
        );
    }

    #[test]
    fn repositories_are_measured_by_du_and_missing_ones_are_left_out() {
        let bench = Bench::new();
        let present = bench.dir.path().join("repo");
        std::fs::create_dir_all(&present).unwrap();
        let shown = present.display().to_string();
        bench.route(&format!("du -sb -- {shown}"), &format!("913000\t{shown}\n"));
        let repositories = vec![
            ("aio-borg", shown),
            ("manual-borg", "/nonexistent/borg".to_owned()),
        ];
        record_repositories(
            bench.runner.as_ref(),
            &bench.history,
            &bench.logger,
            &repositories,
            1_796_868_000,
        );
        let events = bench
            .history
            .events(&Query {
                kind: Some("repo".to_owned()),
                ..Query::default()
            })
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data["n"], "aio-borg");
        assert_eq!(events[0].data["b"], 913_000);
    }
}
