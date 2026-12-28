//! V-501: what runs now, and looking into it (`axiom watch`) without
//! touching it: the log as it grows and the progress of long calls. Ctrl+C
//! ends the look, never the run.

use crate::lock::Locks;
use crate::paths::Paths;
use std::io::{Read as _, Seek as _, SeekFrom, Write};
use std::time::Duration;

/// So much of the log is shown from before the look began.
const BEFORE: u64 = 8 * 1024;

/// Where the locks of this process are, for [`running_here`].
static HERE: std::sync::OnceLock<Paths> = std::sync::OnceLock::new();

/// Notes the paths of this process; the first call counts.
pub fn remember(paths: &Paths) {
    let _ = HERE.set(paths.clone());
}

/// [`running`] for an error message, which knows no paths.
#[must_use]
pub fn running_here() -> Option<String> {
    running(HERE.get()?, jiff::Timestamp::now().as_second())
}

/// `updates run, since 02:10 (12 min, PID 4711)`; `None` while nothing holds
/// the maintenance.
#[must_use]
pub fn running(paths: &Paths, now: i64) -> Option<String> {
    let locks = Locks::open(paths.lock_dir()).ok()?;
    let name = ["maintenance", "nightly"]
        .into_iter()
        .find(|name| locks.is_held(name))?;
    let job = locks.noted(name, "job").unwrap_or_else(|| name.to_owned());
    let since = locks.started(name).map(|at| {
        let clock = jiff::Timestamp::from_second(at)
            .map(|t| {
                t.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        let pid = locks.noted(name, "pid").unwrap_or_default();
        format!(
            ", since {clock} ({}, PID {pid})",
            crate::timefmt::duration((now - at).max(0))
        )
    });
    Some(format!("\"{job}\"{}", since.unwrap_or_default()))
}

/// What `path` got after `from`; where it starts again (rotated), from the top.
fn newer(path: &std::path::Path, from: &mut u64) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map_or(0, |m| m.len());
    if length < *from {
        *from = 0;
    }
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(*from)).is_err() || file.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    // Only whole lines; the rest comes with the next look.
    let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    *from += whole as u64;
    String::from_utf8_lossy(&bytes[..whole]).into_owned()
}

/// Follows the run until it ends.
pub fn follow(paths: &Paths, out: &mut dyn Write, now: &dyn Fn() -> i64, pause: &dyn Fn(Duration)) {
    let Some(job) = running(paths, now()) else {
        let _ = writeln!(
            out,
            "Nothing runs now. The last lines: sudo tail -n 50 {}",
            paths.log_file().display()
        );
        return;
    };
    let _ = writeln!(out, "Running: {job}. Ctrl+C ends only this look.\n");
    let log = paths.log_file();
    let length = std::fs::metadata(&log).map_or(0, |m| m.len());
    let mut at = length.saturating_sub(BEFORE);
    // Not from the middle of a line.
    let mut first = at > 0;
    let mut progress = Vec::new();
    loop {
        let still = running(paths, now()).is_some();
        let mut text = newer(&log, &mut at);
        if std::mem::take(&mut first) {
            text = text
                .split_once('\n')
                .map_or_else(String::new, |(_, rest)| rest.to_owned());
        }
        let _ = out.write_all(text.as_bytes());
        let lines = crate::progress::status_lines(paths, now());
        if lines != progress {
            for line in &lines {
                let _ = writeln!(out, "{line}");
            }
            progress = lines;
        }
        let _ = out.flush();
        if !still {
            break;
        }
        pause(Duration::from_secs(1));
    }
    let _ = writeln!(out, "\nThe run has ended.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn a_look_names_the_run_follows_its_log_and_ends_with_it() {
        let bench = Bench::new();
        let paths = &bench.paths;
        let mut out = Vec::new();
        follow(paths, &mut out, &|| 100, &|_| {});
        assert!(String::from_utf8_lossy(&out).contains("Nothing runs now"));
        std::fs::create_dir_all(paths.log_dir()).unwrap();
        std::fs::write(paths.log_file(), "one\n").unwrap();
        crate::lock::name_job("updates run");
        let locks = Locks::open(paths.lock_dir()).unwrap();
        let held = std::cell::RefCell::new(locks.maintenance().unwrap());
        assert!(running(paths, 100).unwrap().contains("\"updates run\""));
        let mut out = Vec::new();
        follow(paths, &mut out, &|| 100, &|_| {
            std::fs::write(paths.log_file(), "one\ntwo\nhalf").unwrap();
            held.borrow_mut().take();
        });
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("one\ntwo\n") && !text.contains("half"),
            "{text}"
        );
        assert!(text.contains("The run has ended"));
    }
}
