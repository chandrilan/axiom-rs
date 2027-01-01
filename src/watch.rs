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

/// V-756: when the run in the output file of a job began and its process,
/// if it has not ended.
fn at_work(paths: &Paths, job: &str) -> Option<i64> {
    let text = std::fs::read(crate::output::dir(paths).join(job)).ok()?;
    let text = String::from_utf8_lossy(&text);
    let mut words = text.lines().next()?.strip_prefix("#run ")?.split(' ');
    let (since, pid) = (words.next()?.parse().ok()?, words.next()?);
    let alive = !pid.is_empty()
        && pid.bytes().all(|b| b.is_ascii_digit())
        && paths.proc_dir().join(pid).exists();
    (alive && !text.lines().any(|l| l.starts_with("#end "))).then_some(since)
}

/// V-761: how long the last run that went through took.
fn usual(paths: &Paths, job: &str) -> String {
    crate::output::took(paths, job).map_or_else(String::new, |seconds| {
        format!(" (last time {})", crate::timefmt::duration(seconds))
    })
}

/// Every job that is at work, also one that runs beside maintenance.
fn jobs(paths: &Paths) -> Vec<(String, i64)> {
    let mut found: Vec<(String, i64)> = std::fs::read_dir(crate::output::dir(paths))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        // The cockpit always runs.
        .filter(|name| name != "web" && crate::scripts::valid_name(name))
        .filter_map(|name| at_work(paths, &name).map(|since| (name, since)))
        .collect();
    found.sort();
    found
}

/// The output of one job as a person reads it: the marks become headings.
fn readable(text: &str) -> String {
    text.lines()
        .filter_map(|line| {
            if let Some(step) = line.strip_prefix("#step ") {
                step.split_once(' ').map(|(_, name)| format!("== {name}\n"))
            } else if line.starts_with('#') {
                None
            } else {
                Some(format!("{line}\n"))
            }
        })
        .collect()
}

/// So many seconds between two questions for how far a job is.
const HOW_FAR: u64 = 30;

/// `axiom watch JOB`: the output of that job until it ends.
/// `false`: there is no output of such a job.
#[must_use]
pub fn follow_job(
    paths: &Paths,
    job: &str,
    out: &mut dyn Write,
    pause: &dyn Fn(Duration),
    how_far: &dyn Fn() -> Vec<String>,
) -> bool {
    let file = crate::output::dir(paths).join(job);
    if !crate::scripts::valid_name(job) || !file.is_file() {
        let _ = writeln!(
            out,
            "No output of \"{job}\" since the last start. 'sudo axiom watch' lists what runs."
        );
        return false;
    }
    if at_work(paths, job).is_some() {
        let _ = writeln!(out, "\"{job}\" runs{}.", usual(paths, job));
    }
    let mut at = 0;
    let mut said = Vec::new();
    for round in 0_u64.. {
        let still = at_work(paths, job).is_some();
        let _ = out.write_all(readable(&newer(&file, &mut at)).as_bytes());
        // V-761: what the long calls say about themselves, looked at rarely.
        if still && round % HOW_FAR == 0 {
            let mut lines =
                crate::progress::status_lines(paths, jiff::Timestamp::now().as_second());
            lines.extend(how_far());
            if lines != said {
                for line in &lines {
                    let _ = writeln!(out, "{line}");
                }
                said = lines;
            }
        }
        let _ = out.flush();
        if !still {
            break;
        }
        pause(Duration::from_secs(1));
    }
    let _ = writeln!(out, "\n\"{job}\" is not running.");
    true
}

/// Names what is at work and follows the run that holds the maintenance.
pub fn follow(paths: &Paths, out: &mut dyn Write, now: &dyn Fn() -> i64, pause: &dyn Fn(Duration)) {
    let others = jobs(paths);
    for (name, since) in &others {
        let _ = writeln!(
            out,
            "At work: {name}, {}{}. Its output: sudo axiom watch {name}",
            crate::timefmt::duration((now() - since).max(0)),
            usual(paths, name)
        );
    }
    let Some(job) = running(paths, now()) else {
        if others.is_empty() {
            let _ = writeln!(
                out,
                "Nothing runs now. The last lines: sudo tail -n 50 {}",
                paths.log_file().display()
            );
        }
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
    fn every_job_at_work_is_named_and_its_output_can_be_read() {
        // V-756.
        let bench = Bench::new();
        let paths = &bench.paths;
        bench.write("proc/42/stat", "");
        bench.write(
            "run/axiom/output/web-space",
            "#run 40 42 r\n#step 41 walk\nhello\n",
        );
        bench.write("run/axiom/output/backup", "#run 1 42 r\n#end 2 0\n");
        let mut out = Vec::new();
        follow(paths, &mut out, &|| 100, &|_| {});
        let text = String::from_utf8_lossy(&out).into_owned();
        assert!(text.contains("At work: web-space"), "{text}");
        assert!(!text.contains("backup") && !text.contains("Nothing runs"));
        let mut out = Vec::new();
        assert!(follow_job(
            paths,
            "web-space",
            &mut out,
            &|_| {
                bench.write(
                    "run/axiom/output/web-space",
                    "#run 40 42 r\n#step 41 walk\nhello\nbye\n#end 50 0\n",
                );
            },
            &|| vec!["half done".to_owned()]
        ));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("== walk\nhello\n"), "{text}");
        assert!(
            text.contains("half done\n") && text.contains("bye\n"),
            "{text}"
        );
    }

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
