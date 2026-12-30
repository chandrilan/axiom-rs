//! `axiom history forecast-skip` (V-668): the operator chooses which change
//! of a disk its forecast leaves out.

use super::Clock;
use super::{OwnerCheck, Write, disk_of, fail, require_root};
use crate::error::{Error, Result};
use crate::exec::{Command, PRODUCTION_PATH, Runner, SystemRunner};
use crate::history::{History, Step};
use crate::paths::Paths;
use std::time::Duration;

/// What is used of the disk now, `(used, size)`; the Pi's disk is only known
/// from its own reports.
fn live(paths: &Paths, name: &str) -> Option<(u64, u64)> {
    let mount = match name {
        "root" => std::path::PathBuf::from("/"),
        "raid" => paths.data_mount()?,
        "backup" => paths.backup_mount(),
        _ => return None,
    };
    let runner = SystemRunner::with_path(PRODUCTION_PATH);
    if name != "root" {
        crate::storage::require_mountpoint(&runner, &mount).ok()?;
    }
    let shown = mount.display().to_string();
    let command = Command::new("df", &["-P", "-B1", "--", &shown], Duration::from_secs(15));
    let out = runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)?;
    let (used, free) = crate::nightly::measure::parse_df(&out.stdout)?;
    Some((used, used + free))
}

/// `2026-12-30 03:12` in the zone of the machine.
fn stamp(clock: &Clock, at: i64) -> String {
    jiff::Timestamp::from_second(at)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(clock.zone.clone())
        .strftime("%Y-%m-%d %H:%M")
        .to_string()
}

#[allow(clippy::cast_precision_loss)]
fn line(clock: &Clock, step: &Step) -> String {
    let to = step
        .to
        .map_or_else(|| "now             ".to_owned(), |at| stamp(clock, at));
    let out = if step.skipped { "  left out" } else { "" };
    format!(
        "{}  to  {to}  {:>+9.1} GB{out}",
        stamp(clock, step.from),
        step.bytes as f64 / 1e9
    )
}

/// The step that starts on the day, or at the day and time, that was typed.
fn chosen<'a>(clock: &Clock, steps: &'a [Step], typed: &str) -> Result<&'a Step> {
    let found: Vec<&Step> = steps
        .iter()
        .filter(|s| stamp(clock, s.from).starts_with(typed))
        .collect();
    match found.as_slice() {
        [one] if typed.len() >= 10 => Ok(one),
        [] => Err(Error::usage(format!(
            "No change starts at {typed}. The command without a date lists them."
        ))),
        _ => Err(Error::usage(format!(
            "More than one change starts at {typed}; give the time too:\n{}",
            found
                .iter()
                .map(|s| line(clock, s))
                .collect::<Vec<_>>()
                .join("\n")
        ))),
    }
}

/// `axiom history forecast-skip DISK [DATE [TIME]] [--undo]`.
pub(super) fn forecast_skip(
    args: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        let undo = args.last() == Some(&"--undo");
        let args = &args[..args.len() - usize::from(undo)];
        let (disk, typed) = args.split_first().unwrap_or((&"", &[]));
        let (shown, name) = disk_of("forecast-skip", disk)?;
        let typed = typed.join(" ");
        if undo && typed.is_empty() {
            return Err(Error::usage("--undo needs the date of the change."));
        }
        require_root(owner)?;
        let history = History::open(&paths.history_db())?;
        let steps = crate::history::forecast_steps(&history, clock.now, name, live(paths, name));
        if typed.is_empty() {
            let _ = writeln!(
                out,
                "Changes of the {shown} disk, last 30 days. Nothing is changed. To leave one out of the forecast, give the date it starts with: axiom history forecast-skip {disk} DATE"
            );
            for step in &steps {
                let _ = writeln!(out, "  {}", line(clock, step));
            }
            return Ok(());
        }
        let step = *chosen(clock, &steps, &typed)?;
        crate::history::forecast_skip(&history, clock.now, name, step.from, !undo)?;
        let done = if undo { "counts again" } else { "is left out" };
        let _ = writeln!(
            out,
            "This change of the {shown} disk {done} in the forecast:\n  {}",
            line(
                clock,
                &Step {
                    skipped: !undo,
                    ..step
                }
            )
        );
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DAY: i64 = 86_400;
    /// 2026-12-20 03:00 UTC.
    const NIGHT: i64 = 1_797_735_600;

    #[test]
    fn a_change_is_listed_and_left_out_by_its_date() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        std::fs::create_dir_all(paths.history_db().parent().unwrap()).unwrap();
        let history = History::open(&paths.history_db()).unwrap();
        // The Pi: its disk is never read live.
        for (day, used) in [(0, 10), (1, 50), (2, 20)] {
            let fields = [
                ("p", json!("pi")),
                ("u", json!(used * 1_000_000_000_i64)),
                ("f", json!(50_000_000_000_i64)),
            ];
            history
                .try_record(NIGHT + day * DAY, "mnt", None, &fields)
                .unwrap();
        }
        let clock = Clock {
            now: NIGHT + 3 * DAY,
            zone: jiff::tz::TimeZone::UTC,
        };
        let run = |args: &[&str]| {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = forecast_skip(args, &paths, OwnerCheck::Ignore, &clock, &mut out, &mut err);
            let text = [out, err].concat();
            (code, String::from_utf8(text).unwrap())
        };
        let (code, listed) = run(&["pi"]);
        assert_eq!(code, 0, "{listed}");
        assert!(
            listed.contains("2026-12-21 03:00  to  2026-12-22 03:00      -30.0 GB\n"),
            "{listed}"
        );
        assert!(run(&["pi", "2026-12-21"]).1.contains("is left out"));
        assert!(run(&["pi"]).1.contains("-30.0 GB  left out"));
        assert!(
            run(&["pi", "2026-12-21", "--undo"])
                .1
                .contains("counts again")
        );
        assert!(!run(&["pi"]).1.contains("GB  left out"));
        assert_ne!(run(&["pi", "2026-12"]).0, 0);
        assert_ne!(run(&["pi", "2026-11-01"]).0, 0);
    }
}
