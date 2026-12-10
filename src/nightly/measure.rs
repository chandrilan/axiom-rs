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
fn parse_df(text: &str) -> Option<(u64, u64)> {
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
    let entries = [
        ("root", Path::new("/").to_path_buf()),
        ("backup", paths.backup_mount()),
        ("raid", paths.raid_mount()),
    ];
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
        history.record(
            logger,
            now,
            "mnt",
            None,
            &[("p", json!(name)), ("u", json!(used)), ("f", json!(free))],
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
    fn only_mounted_disks_are_recorded() {
        let bench = Bench::new();
        let backup = bench.paths.backup_mount().display().to_string();
        let raid = bench.paths.raid_mount().display().to_string();
        bench.route("df -P -B1 -- /", "h 1 400 600 40% /\n");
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
                r#"{"p":"root","u":400,"f":600}"#,
                r#"{"p":"backup","u":10,"f":20}"#
            ]
        );
    }
}
