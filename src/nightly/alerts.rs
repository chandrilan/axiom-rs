//! The alerts of the nightly steps in one place (V-234): a night tells its
//! causes once, in its report, instead of one message per step.
//!
//! The file lies in the state directory, so it survives a night that broke
//! off or a machine that crashed: boot recovery or the next night then sends
//! what was collected.

use crate::fsutil;
use crate::log::Logger;
use crate::notify::{Level, Notify, Why};
use crate::paths::Paths;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// Longest text of one alert in the report; the log and the incident file
/// hold the rest.
const TEXT_MAX: usize = 700;

fn file(paths: &Paths) -> PathBuf {
    paths.state_dir().join("night-alerts")
}

/// Keeps one alert for the report; `false`: it could not be written, the
/// caller sends it itself. `text` must be free of secrets.
#[must_use]
pub fn add(paths: &Paths, subject: &str, text: &str) -> bool {
    if fsutil::create_private_dir(&paths.state_dir()).is_err() {
        return false;
    }
    let line = format!("{}\n", serde_json::json!([subject, text]));
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(file(paths))
        .and_then(|mut f| f.write_all(line.as_bytes()).and_then(|()| f.sync_all()))
        .is_ok()
}

/// The collected alerts as (subject, text on one line), each once.
#[must_use]
pub fn read(paths: &Paths) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in std::fs::read_to_string(file(paths))
        .unwrap_or_default()
        .lines()
    {
        // A line cut off by a crash is still told, as it is.
        let (subject, text) = serde_json::from_str::<(String, String)>(line)
            .unwrap_or_else(|_| ("AXIOM alert (damaged entry)".to_owned(), line.to_owned()));
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut short: String = text.chars().take(TEXT_MAX).collect();
        if short.len() < text.len() {
            short.push_str(" ...");
        }
        let item = (subject, short);
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// The report went out: nothing is left to tell.
pub fn clear(paths: &Paths) {
    let _ = std::fs::remove_file(file(paths));
}

/// Sends what a night collected that never came to its report.
pub fn flush(paths: &Paths, notify: &dyn Notify, logger: &Logger) {
    let alerts = read(paths);
    if alerts.is_empty() {
        return;
    }
    logger.warn("The last nightly run ended without a report; its alerts are sent now.");
    let list: Vec<String> = alerts
        .iter()
        .map(|(subject, text)| format!("- {subject}: {text}"))
        .collect();
    notify.notify_direct(
        Level::Alert(Why::DataAtRisk),
        "AXIOM nightly run broke off before its report",
        &format!("Until then it had to report:\n{}", list.join("\n")),
        None,
    );
    // Undelivered messages are kept by the notifier itself.
    clear(paths);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn alerts_are_kept_once_each_and_sent_when_the_night_broke_off() {
        let b = Bench::new();
        flush(&b.paths, &b.notify, &b.logger);
        assert!(b.notify.sent().is_empty());
        assert!(add(&b.paths, "A failed", "first\nsecond"));
        assert!(add(&b.paths, "A failed", "first\nsecond"));
        assert!(add(&b.paths, "B failed", &"x".repeat(2000)));
        let kept = read(&b.paths);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].1, "first second");
        assert_eq!(kept[1].1.len(), TEXT_MAX + 4);
        flush(&b.paths, &b.notify, &b.logger);
        flush(&b.paths, &b.notify, &b.logger);
        let sent = b.notify.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, Level::Alert(Why::DataAtRisk));
        assert!(sent[0].2.contains("- A failed: first second\n- B failed"));
    }

    #[test]
    fn a_line_cut_off_by_a_crash_is_still_told() {
        let b = Bench::new();
        assert!(add(&b.paths, "A failed", "x"));
        b.write("var/lib/axiom/night-alerts", "[\"A failed\",\"the dis");
        assert_eq!(read(&b.paths)[0].1, "[\"A failed\",\"the dis");
    }
}
