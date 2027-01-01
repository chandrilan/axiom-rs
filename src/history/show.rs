//! `axiom history show`: the archive as readable text, oldest first.

use super::{Event, History, Query};
use crate::error::{Error, Result};
use crate::timefmt::format_epoch;
use jiff::tz::TimeZone;
use serde_json::Value;
use std::fmt::Write as _;
use std::io::Write;

/// Options of `history show`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShowOptions {
    /// `YYYY-MM` (UTC month of the event).
    pub month: Option<String>,
    pub kind: Option<String>,
    /// Text that must occur in the shown line.
    pub grep: Option<String>,
    pub days: Option<u64>,
}

fn usage(text: &str) -> Error {
    Error::usage(format!("history show: {text}"))
}

fn is_month(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 7
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && matches!(
            &text[5..],
            "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10" | "11" | "12"
        )
}

impl ShowOptions {
    /// Parses the words after `history show`.
    ///
    /// # Errors
    /// A usage error (exit 2) naming the bad option.
    pub fn parse(args: &[&str]) -> Result<Self> {
        let mut options = Self::default();
        let mut words = args.iter().copied();
        while let Some(option) = words.next() {
            let value = words.next();
            match option {
                "--month" => match value {
                    Some(v) if is_month(v) => options.month = Some(v.to_owned()),
                    _ => return Err(usage("--month needs YYYY-MM.")),
                },
                "--kind" => match value {
                    Some(v)
                        if !v.is_empty()
                            && v.split(',').all(|kind| {
                                !kind.is_empty()
                                    && kind.bytes().all(|b| {
                                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
                                    })
                            }) =>
                    {
                        options.kind = Some(v.to_owned());
                    }
                    _ => {
                        return Err(usage(
                            "--kind needs a kind such as step, run, pkg (or several, separated by commas).",
                        ));
                    }
                },
                "--grep" => match value {
                    Some(v) if !v.is_empty() => options.grep = Some(v.to_owned()),
                    _ => return Err(usage("--grep needs a text.")),
                },
                "--days" => match value {
                    Some(v)
                        if (1..=5).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        options.days = v.parse().ok();
                    }
                    _ => return Err(usage("--days needs a number.")),
                },
                other => return Err(usage(&format!("unknown option {other}."))),
            }
        }
        Ok(options)
    }
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The civil date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Start of a UTC month as epoch seconds.
#[must_use]
pub fn utc_month_start(year: i64, month: i64) -> i64 {
    days_from_civil(year, month, 1) * 86_400
}

/// Start of the UTC month before the one that contains `epoch`.
#[must_use]
pub fn previous_utc_month_start(epoch: i64) -> i64 {
    let (year, month, _) = civil_from_days(epoch.div_euclid(86_400));
    if month == 1 {
        utc_month_start(year - 1, 12)
    } else {
        utc_month_start(year, month - 1)
    }
}

/// The half-open epoch range of `YYYY-MM` (UTC).
fn month_range(month: &str) -> (i64, i64) {
    let year: i64 = month[..4].parse().unwrap_or(1970);
    let number: i64 = month[5..].parse().unwrap_or(1);
    let end = if number == 12 {
        utc_month_start(year + 1, 1)
    } else {
        utc_month_start(year, number + 1)
    };
    (utc_month_start(year, number), end)
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// One readable line for `event` (without the time).
#[allow(clippy::too_many_lines)] // one short arm per kind
pub(crate) fn describe(event: &Event) -> String {
    let field = |key: &str| -> String {
        event
            .data
            .get(key)
            .map(value_text)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "?".to_owned())
    };
    let optional = |key: &str, default: &str| -> String {
        event
            .data
            .get(key)
            .map(value_text)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| default.to_owned())
    };
    let run = event.run.clone().unwrap_or_else(|| "?".to_owned());
    match event.kind.as_str() {
        "mute" => format!(
            "alerts    {} {} (cockpit, {})",
            field("what"),
            optional("key", ""),
            optional("by", "?")
        ),
        "action" => {
            let why = optional("why", "");
            format!(
                "action    {} {} (cockpit, {}){}{why}",
                field("what"),
                optional("key", ""),
                optional("by", "?"),
                if why.is_empty() { "" } else { " failed: " }
            )
        }
        "step" => format!(
            "step      {} exit {} after {}s (run {run})",
            field("s"),
            field("st"),
            field("d")
        ),
        "run" => format!(
            "run       {} after {}s, {} steps (run {run})",
            field("st"),
            field("d"),
            field("n")
        ),
        "bkp" => format!("backup    {} after {}s", field("st"), field("d")),
        "bchk" => {
            let sample = event
                .data
                .get("sm")
                .map(value_text)
                .filter(|text| !text.is_empty())
                .map(|text| format!(", restore sample {text}"))
                .unwrap_or_default();
            format!(
                "borgcheck {} {} ({}) after {}s{sample}",
                field("r"),
                field("st"),
                field("mode"),
                field("d")
            )
        }
        "pkg" => format!(
            "apt       {} {} -> {}",
            field("n"),
            optional("o", "new"),
            field("v")
        ),
        "svc" => format!("service   {} {}", field("n"), field("st")),
        "phase" => format!("phase     {}", field("p")),
        "arc" => format!(
            "archive   {}: {} bytes, {} new, after {}s",
            optional("n", "all"),
            field("o"),
            field("w"),
            field("d")
        ),
        "pip" => format!("pi-pull   {}", field("st")),
        "nc" => format!("nextcloud {} (before: {})", field("v"), field("o")),
        "cmd" => format!("command   {} by {}", field("c"), field("u")),
        "web" => format!(
            "cockpit   {} by {} ({})",
            field("a"),
            field("u"),
            field("b")
        ),
        "inst" => {
            let before = event
                .data
                .get("ov")
                .map(|v| format!(" (was {})", value_text(v)))
                .unwrap_or_default();
            format!("installed {} {}{before}", field("component"), field("v"))
        }
        "inst_miss" => format!(
            "installed {} could not be read (last known value kept)",
            field("component")
        ),
        "ctu" | "ctr" => {
            let what = if event.kind == "ctr" {
                " restarted on a new image"
            } else {
                ""
            };
            let change = match (event.data.get("ov"), event.data.get("nv")) {
                (Some(old), Some(new)) => {
                    format!(" {} -> {}", value_text(old), value_text(new))
                }
                _ => String::new(),
            };
            format!(
                "container {}{what} ({}, image {}){change}",
                field("n"),
                field("img"),
                field("v")
            )
        }
        kind => {
            let mut text = kind.to_owned();
            if let Some(run) = &event.run {
                let _ = write!(text, " run={run}");
            }
            for (key, value) in &event.data {
                let _ = write!(text, " {key}={}", value_text(value));
            }
            text
        }
    }
}

/// Prints the archive as text, oldest first.
///
/// # Errors
/// Fails if the archive cannot be read or the output cannot be written.
pub fn show(
    history: &History,
    options: &ShowOptions,
    now: i64,
    zone: &TimeZone,
    out: &mut dyn Write,
) -> Result<()> {
    let days = options.days.or(if options.month.is_none() {
        Some(7)
    } else {
        None
    });
    let mut since = days.map(|d| now - i64::try_from(d).unwrap_or(0) * 86_400);
    let mut until = None;
    if let Some(month) = &options.month {
        let (start, end) = month_range(month);
        since = Some(since.map_or(start, |s| s.max(start)));
        until = Some(end);
    }
    // One kind is filtered by the archive, several (`pkg,ctu`) here; the word
    // `updates` stands for the installed packages and the updated containers.
    let wanted: Vec<&str> = options
        .kind
        .as_deref()
        .map(|k| {
            if k == "updates" {
                vec!["pkg", "ctu", "ctr"]
            } else {
                k.split(',').collect()
            }
        })
        .unwrap_or_default();
    let (events, skipped) = history.events_counted(&Query {
        kind: (wanted.len() == 1).then(|| wanted[0].to_owned()),
        since,
        until,
    })?;
    let events: Vec<_> = events
        .into_iter()
        .filter(|e| wanted.len() < 2 || wanted.contains(&e.kind.as_str()))
        // The phases of the runs only on request: they would drown the rest.
        .filter(|e| e.kind != "phase" || wanted.contains(&"phase"))
        .collect();
    let mut shown = 0;
    for event in &events {
        let line = format!(
            "{}  {}",
            format_epoch(event.time, zone, "%Y-%m-%d %H:%M"),
            describe(event)
        );
        if options
            .grep
            .as_ref()
            .is_some_and(|needle| !line.contains(needle))
        {
            continue;
        }
        writeln!(out, "{line}").map_err(|e| Error::failure(format!("cannot write output: {e}")))?;
        shown += 1;
    }
    if shown == 0 {
        writeln!(out, "No matching events.")
            .map_err(|e| Error::failure(format!("cannot write output: {e}")))?;
    }
    if skipped > 0 {
        writeln!(out, "Note: {skipped} corrupt entries were skipped.")
            .map_err(|e| Error::failure(format!("cannot write output: {e}")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_796_868_241; // 2026-12-10 03:04:01 Europe/Berlin

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    /// Epoch of a local Berlin time like `2026-12-04 03:03`.
    fn at(text: &str) -> i64 {
        let zoned: jiff::ZonedDateTime = format!("{}:00[Europe/Berlin]", text.replace(' ', "T"))
            .parse()
            .unwrap();
        zoned.timestamp().as_second()
    }

    fn open() -> (tempfile::TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("h/history.db")).unwrap();
        (dir, history)
    }

    fn put(history: &History, when: &str, kind: &str, run: Option<&str>, fields: &[(&str, Value)]) {
        history.try_record(at(when), kind, run, fields).unwrap();
    }

    fn render(history: &History, options: &ShowOptions) -> String {
        let mut out = Vec::new();
        show(history, options, NOW, &berlin(), &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    fn args(words: &[&str]) -> ShowOptions {
        ShowOptions::parse(words).unwrap()
    }

    /// Events behind lines of the real `axiom history show` of the server
    /// (`tests/fixtures/srv/axiom-history-show.txt`).
    #[allow(clippy::too_many_lines)] // a table of recorded events
    fn server_history() -> (tempfile::TempDir, History) {
        let (dir, h) = open();
        let run = Some("20261204T030001-817556");
        put(
            &h,
            "2026-12-04 03:03",
            "bkp",
            None,
            &[("st", json!("ok")), ("d", json!(233))],
        );
        put(
            &h,
            "2026-12-04 03:03",
            "step",
            run,
            &[("s", json!("backup")), ("st", json!(0)), ("d", json!(236))],
        );
        put(
            &h,
            "2026-12-05 03:13",
            "pkg",
            None,
            &[
                ("n", json!("openssl")),
                ("o", json!("3.5.9-1_deb13u1")),
                ("v", json!("3.5.10-1_deb13u1")),
            ],
        );
        put(
            &h,
            "2026-12-08 03:15",
            "pkg",
            None,
            &[
                ("n", json!("linux-image-6.12.121+deb13-amd64")),
                ("v", json!("6.12.121-1")),
            ],
        );
        put(
            &h,
            "2026-12-05 03:18",
            "run",
            Some("20261205T030001-2773562"),
            &[
                ("st", json!("reboot-pending")),
                ("d", json!(1138)),
                ("n", json!(5)),
            ],
        );
        put(&h, "2026-12-05 04:37", "pip", None, &[("st", json!("ok"))]);
        put(
            &h,
            "2026-12-05 11:34",
            "kern",
            None,
            &[("r", json!("unknown")), ("n", json!(20))],
        );
        put(
            &h,
            "2026-12-05 11:34",
            "cmd",
            None,
            &[("c", json!("borg-check")), ("u", json!("user1"))],
        );
        put(
            &h,
            "2026-12-05 11:39",
            "smart",
            None,
            &[
                ("dev", json!("EXAMPLE_SSD128-00000000000")),
                ("tc", json!(37)),
                ("rs", json!(0)),
                ("pc", json!(0)),
                ("h", json!(14130)),
            ],
        );
        put(
            &h,
            "2026-12-05 13:20",
            "bchk",
            None,
            &[
                ("r", json!("aio-borg")),
                ("st", json!("ok")),
                ("mode", json!("quick")),
                ("d", json!(5996)),
                ("sm", json!("ok")),
            ],
        );
        put(
            &h,
            "2026-12-05 13:26",
            "bchk",
            None,
            &[
                ("r", json!("manual-borg")),
                ("st", json!("ok")),
                ("mode", json!("quick")),
                ("d", json!(339)),
            ],
        );
        put(
            &h,
            "2026-12-06 01:30",
            "ip",
            None,
            &[("st", json!("changed")), ("h", json!("srv"))],
        );
        put(
            &h,
            "2026-12-06 03:00",
            "ver",
            None,
            &[("c", json!("445aa83")), ("v", json!("v1.8.0"))],
        );
        put(
            &h,
            "2026-12-06 03:14",
            "nc",
            None,
            &[("v", json!("35.0.3")), ("o", json!("35.0.3"))],
        );
        put(
            &h,
            "2026-12-06 03:14",
            "wt",
            None,
            &[
                ("scanned", json!(23)),
                ("upd", json!(0)),
                ("fail", json!(0)),
                ("removed", json!(0)),
            ],
        );
        put(
            &h,
            "2026-12-07 03:16",
            "wtc",
            Some("20261207T030001-3908954"),
            &[
                ("n", json!("searxng")),
                ("img", json!("searxng/searxng:latest")),
                ("v", json!("30bf0e630e84")),
            ],
        );
        put(
            &h,
            "2026-12-06 03:14",
            "mnt",
            None,
            &[
                ("p", json!("root")),
                ("u", json!(54_709_227_520_i64)),
                ("f", json!(63_795_687_424_i64)),
            ],
        );
        put(
            &h,
            "2026-12-09 03:24",
            "rbt",
            None,
            &[
                (
                    "why",
                    json!(
                        "services:_containerd.service_cron.service_dbus.service_docker.service_getty@tty1.service_mdmonitor.service_networking.service_nmbd.service_ntpsec.service_rsyslog.service_smartmontools.service_smbd.service_ssh.service_systemd-logind.service_systemd-udevd.service"
                    ),
                ),
                ("st", json!("ok")),
            ],
        );
        (dir, h)
    }

    #[test]
    fn lines_look_like_the_real_server_output() {
        let (_dir, history) = server_history();
        let expected = "\
2026-12-04 03:03  backup    ok after 233s
2026-12-04 03:03  step      backup exit 0 after 236s (run 20261204T030001-817556)
2026-12-05 03:13  apt       openssl 3.5.9-1_deb13u1 -> 3.5.10-1_deb13u1
2026-12-05 03:18  run       reboot-pending after 1138s, 5 steps (run 20261205T030001-2773562)
2026-12-05 04:37  pi-pull   ok
2026-12-05 11:34  kern r=unknown n=20
2026-12-05 11:34  command   borg-check by user1
2026-12-05 11:39  smart dev=EXAMPLE_SSD128-00000000000 tc=37 rs=0 pc=0 h=14130
2026-12-05 13:20  borgcheck aio-borg ok (quick) after 5996s, restore sample ok
2026-12-05 13:26  borgcheck manual-borg ok (quick) after 339s
2026-12-06 01:30  ip st=changed h=srv
2026-12-06 03:00  ver c=445aa83 v=v1.8.0
2026-12-06 03:14  nextcloud 35.0.3 (before: 35.0.3)
2026-12-06 03:14  wt scanned=23 upd=0 fail=0 removed=0
2026-12-06 03:14  mnt p=root u=54709227520 f=63795687424
2026-12-07 03:16  wtc run=20261207T030001-3908954 n=searxng img=searxng/searxng:latest v=30bf0e630e84
2026-12-08 03:15  apt       linux-image-6.12.121+deb13-amd64 new -> 6.12.121-1
2026-12-09 03:24  rbt why=services:_containerd.service_cron.service_dbus.service_docker.service_getty@tty1.service_mdmonitor.service_networking.service_nmbd.service_ntpsec.service_rsyslog.service_smartmontools.service_smbd.service_ssh.service_systemd-logind.service_systemd-udevd.service st=ok
";
        let shown = render(&history, &args(&["--days", "14"]));
        assert_eq!(shown, expected);
        // Every expected line really occurs in the recorded fixture.
        let fixture = crate::testing::fixture("axiom-history-show");
        for line in expected.lines() {
            assert!(fixture.contains(line), "not in the fixture: {line}");
        }
    }

    #[test]
    fn the_default_is_seven_days_and_months_and_days_combine() {
        let (_dir, history) = server_history();
        // NOW is 2026-12-10 03:04: the last 7 days start 2026-12-03 03:04.
        assert!(render(&history, &args(&[])).starts_with("2026-12-04 03:03"));
        let only_recent = render(&history, &args(&["--days", "0"]));
        assert_eq!(only_recent, "No matching events.\n");
        let december = render(&history, &args(&["--month", "2026-12"]));
        assert_eq!(december.lines().count(), 18);
        assert_eq!(
            render(&history, &args(&["--month", "2026-11"])),
            "No matching events.\n"
        );
        let both = render(&history, &args(&["--month", "2026-12", "--days", "4"]));
        assert_eq!(both.lines().count(), 6, "{both}");
    }

    #[test]
    fn several_kinds_and_the_word_updates_select_packages_and_containers() {
        let (_dir, history) = open();
        put(
            &history,
            "2026-12-09 03:10",
            "pkg",
            None,
            &[("n", json!("curl")), ("o", json!("1")), ("v", json!("2"))],
        );
        put(
            &history,
            "2026-12-09 03:20",
            "ctu",
            None,
            &[
                ("n", json!("web")),
                ("img", json!("nginx:1")),
                ("v", json!("sha256:aaaaaaaaaaaa")),
            ],
        );
        put(&history, "2026-12-09 03:30", "bkp", None, &[]);
        for kind in ["updates", "pkg,ctu"] {
            let shown = render(&history, &args(&["--kind", kind, "--days", "7"]));
            assert!(shown.contains("curl") && shown.contains("web"), "{shown}");
            assert_eq!(shown.lines().count(), 2, "{shown}");
        }
    }

    #[test]
    fn kind_and_grep_filter_the_stored_kind_and_the_shown_line() {
        let (_dir, history) = server_history();
        let backups = render(&history, &args(&["--kind", "bkp", "--days", "30"]));
        assert_eq!(backups, "2026-12-04 03:03  backup    ok after 233s\n");
        let grep = render(&history, &args(&["--grep", "borgcheck", "--days", "30"]));
        assert_eq!(grep.lines().count(), 2);
        let by_time = render(&history, &args(&["--grep", "12-06 03:", "--days", "30"]));
        assert_eq!(
            by_time.lines().count(),
            4,
            "the grep sees the date, too: {by_time}"
        );
        assert_eq!(
            render(&history, &args(&["--grep", "zzz"])),
            "No matching events.\n"
        );
    }

    #[test]
    fn missing_fields_are_question_marks_and_an_empty_archive_says_so() {
        let (_dir, history) = open();
        put(
            &history,
            "2026-12-09 03:00",
            "step",
            None,
            &[("s", json!("backup"))],
        );
        put(
            &history,
            "2026-12-09 03:01",
            "pkg",
            None,
            &[("n", json!("curl")), ("o", json!("")), ("v", json!(""))],
        );
        put(&history, "2026-12-09 03:02", "cmd", None, &[]);
        assert_eq!(
            render(&history, &ShowOptions::default()),
            "2026-12-09 03:00  step      backup exit ? after ?s (run ?)\n2026-12-09 03:01  apt       curl new -> ?\n2026-12-09 03:02  command   ? by ?\n"
        );
    }

    #[test]
    fn a_container_update_reads_as_a_sentence_with_the_version_change() {
        let (_dir, history) = open();
        put(
            &history,
            "2026-12-09 03:15",
            "ctu",
            None,
            &[
                ("n", json!("searxng")),
                ("img", json!("searxng/searxng:latest")),
                ("v", json!("30bf0e630e84")),
                ("ov", json!("1.0")),
                ("nv", json!("1.1")),
            ],
        );
        put(
            &history,
            "2026-12-09 03:16",
            "ctu",
            None,
            &[
                ("n", json!("authelia")),
                ("img", json!("authelia/authelia:latest")),
                ("v", json!("e097")),
            ],
        );
        assert_eq!(
            render(&history, &ShowOptions::default()),
            "2026-12-09 03:15  container searxng (searxng/searxng:latest, image 30bf0e630e84) 1.0 -> 1.1\n2026-12-09 03:16  container authelia (authelia/authelia:latest, image e097)\n"
        );
    }

    #[test]
    fn bad_options_are_usage_errors_with_the_bash_texts() {
        let bad = |words: &[&str]| ShowOptions::parse(words).unwrap_err();
        for (words, message) in [
            (
                &["--month", "2026-13"][..],
                "history show: --month needs YYYY-MM.",
            ),
            (&["--month"], "history show: --month needs YYYY-MM."),
            (
                &["--kind", "Step"],
                "history show: --kind needs a kind such as step, run, pkg (or several, separated by commas).",
            ),
            (&["--grep", ""], "history show: --grep needs a text."),
            (&["--days", "x"], "history show: --days needs a number."),
            (
                &["--days", "100000"],
                "history show: --days needs a number.",
            ),
            (&["--bogus"], "history show: unknown option --bogus."),
        ] {
            let error = bad(words);
            assert_eq!(error.message(), message, "{words:?}");
            assert_eq!(error.exit_code(), 2);
        }
        assert_eq!(args(&["--days", "0"]).days, Some(0));
        assert_eq!(args(&["--days", "99999"]).days, Some(99_999));
    }

    #[test]
    fn civil_dates_and_months_round_trip() {
        assert_eq!(utc_month_start(1970, 1), 0);
        assert_eq!(utc_month_start(2026, 12), 1_796_083_200);
        assert_eq!(previous_utc_month_start(1_796_868_241), 1_793_491_200);
        assert_eq!(previous_utc_month_start(1_767_225_600), 1_764_547_200); // 2026-01-01 -> 2025-12-01
        assert_eq!(month_range("2026-12"), (1_796_083_200, 1_798_761_600));
    }
}
