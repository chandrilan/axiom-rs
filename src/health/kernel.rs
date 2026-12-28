//! Kernel log triage: the messages since the last check are sorted into
//! rules; one archive event per rule with the count (never the text).

use super::{Run, Severity};
use crate::exec::{CUT_MARK, Command, Output, Status};
use crate::timefmt::format_epoch;
use regex::{Regex, RegexBuilder};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Duration;

const MAX_LINES: usize = 2000;
const JOURNAL_TIMEOUT: Duration = Duration::from_mins(1);
const FIRST_LINE_CHARS: usize = 160;
/// Without a usable cursor the last 26 hours are read.
const DEFAULT_LOOKBACK: i64 = 26 * 3600;
/// The furthest back the journal is read, however old the cursor is: an ever
/// growing period would never fit the output limit again (V-261).
const MAX_LOOKBACK: i64 = 3 * 24 * 3600;

fn rule(pattern: &str) -> Regex {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .expect("valid pattern")
}

/// The info-level lines that matter for disks (the kernel logs USB resets
/// only as "info").
static DISK_INFO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"usb [0-9.-]+: (USB disconnect|reset |new .*USB device number)|uas_eh_|usb-storage|ata[0-9.]+: (hard resetting|failed command|exception)",
    )
    .expect("valid pattern")
});

/// What a line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Rule(&'static str, Severity),
    Noise,
    Unknown,
}

static RULES: LazyLock<Vec<(&'static str, Severity, Regex)>> = LazyLock::new(|| {
    vec![
        (
            "io-error",
            Severity::Critical,
            rule(r"(I/O error|Buffer I/O|Medium Error|blk_update_request)"),
        ),
        (
            "fs-error",
            Severity::Critical,
            rule(
                r"(EXT4-fs error|Remounting filesystem read-only|Aborting journal|EXT4-fs.* remount.*read-only)",
            ),
        ),
        (
            "hardware",
            Severity::Critical,
            rule(r"(mce:|Machine check|Hardware Error)"),
        ),
        (
            "kernel-bug",
            Severity::Critical,
            rule(r"(BUG:|Oops:|Call Trace:|kernel panic)"),
        ),
        (
            "ata-reset",
            Severity::Warning,
            rule(r"(ata[0-9.]+:.*(hard resetting link|failed command|exception Emask|SError))"),
        ),
        (
            "usb-reset",
            Severity::Warning,
            rule(
                r"(usb [0-9.-]+:.*(USB disconnect|device descriptor read.*error|device not accepting address)|uas_eh_.*reset|usb-storage.*reset|reset (low|full|high)-speed USB device|reset SuperSpeed( Plus)? USB device)",
            ),
        ),
        (
            "overheat",
            Severity::Warning,
            rule(r"(temperature above threshold|critical temperature|thermal throttl)"),
        ),
        (
            "oom",
            Severity::Warning,
            rule(r"(Out of memory|oom-kill|Killed process)"),
        ),
        (
            "hung-task",
            Severity::Warning,
            rule(r"(blocked for more than [0-9]+ seconds)"),
        ),
    ]
});

/// A USB device that went away, and one that is there (again).
static GONE: LazyLock<Regex> = LazyLock::new(|| rule(r" usb ([0-9.-]+): USB disconnect"));
static BACK: LazyLock<Regex> = LazyLock::new(|| rule(r" usb ([0-9.-]+): new .*USB device number"));
/// So long after a disconnect its I/O errors still belong to it, if the
/// device does not come back before.
const AWAY: i64 = 15 * 60;

/// The times one USB port was without its device while I/O failed (V-535).
#[derive(Default)]
struct Dropout {
    /// When it went and, if seen, when it was back.
    times: Vec<(i64, Option<i64>)>,
    errors: u64,
    lines: Vec<String>,
}

/// So many log lines are kept behind a finding, the newest.
const SHOWN: usize = 20;
/// The log lines behind the open kernel findings, for the cockpit (V-545).
pub const LINES_FILE: &str = "finding-lines.json";

fn time_of(line: &str) -> Option<i64> {
    let stamp = line.split(' ').next()?;
    jiff::fmt::strtime::parse("%Y-%m-%dT%H:%M:%S%z", stamp)
        .ok()?
        .to_timestamp()
        .ok()
        .map(jiff::Timestamp::as_second)
}

/// A disconnect with I/O errors while the device was away is one event, not
/// two counts of kernel messages. Returns those events by port and takes
/// their lines out of `lines`.
fn dropouts(lines: &mut Vec<String>) -> BTreeMap<String, Dropout> {
    let port =
        |pattern: &Regex, line: &str| Some(pattern.captures(line)?.get(1)?.as_str().to_owned());
    let mut found: BTreeMap<String, Dropout> = BTreeMap::new();
    let mut taken = vec![false; lines.len()];
    for (at, line) in lines.iter().enumerate() {
        let (Some(gone), Some(from)) = (port(&GONE, line), time_of(line)) else {
            continue;
        };
        let back = lines[at + 1..]
            .iter()
            .find(|l| port(&BACK, l).as_ref() == Some(&gone))
            .and_then(|l| time_of(l))
            .filter(|back| back - from <= AWAY);
        let until = back.unwrap_or(from + AWAY);
        let mut errors = 0;
        let mut seen = vec![line.clone()];
        for (other, line) in lines.iter().enumerate().skip(at + 1) {
            if !taken[other]
                && matches!(classify(line), Kind::Rule("io-error", _))
                && time_of(line).is_some_and(|t| t <= until)
            {
                taken[other] = true;
                errors += 1;
                seen.push(line.clone());
            }
        }
        if errors > 0 {
            taken[at] = true;
            let dropout = found.entry(gone).or_default();
            dropout.times.push((from, back));
            dropout.errors += errors;
            dropout.lines.extend(seen);
        }
    }
    let mut taken = taken.into_iter();
    // A device that is there is no finding by itself.
    lines.retain(|line| !taken.next().unwrap_or(false) && !BACK.is_match(line));
    found
}

/// What the disk behind a USB port is called, as far as the system still
/// knows it: the name of the cockpit, else what the device says of itself.
fn device_name(run: &Run, port: &str) -> String {
    let root = run.env.paths.root();
    let inside = format!("/{port}/");
    let of_port = format!("/{port}:");
    let disk = std::fs::read_dir(root.join("sys/class/block"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let below = std::fs::canonicalize(e.path()).ok()?;
            let below = below.to_string_lossy();
            (below.contains(&inside) || below.contains(&of_port))
                .then(|| e.file_name().to_string_lossy().into_owned())
        })
        .find_map(|name| super::smart::model_from_by_id(&run.env.paths.disk_by_id_dir(), &name));
    if let Some((_, name)) = disk {
        return name;
    }
    let says = |file: &str| {
        std::fs::read_to_string(root.join("sys/bus/usb/devices").join(port).join(file))
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let own = format!("{} {}", says("manufacturer"), says("product"));
    match own.trim() {
        "" => format!("The USB device at port {port}"),
        own => format!("{own} (USB port {port})"),
    }
}

fn report_dropouts(run: &mut Run, found: &BTreeMap<String, Dropout>) {
    if found.is_empty() {
        return;
    }
    let zone = run.env.zone.clone();
    let when = |t: i64| format_epoch(t, &zone, "%d.%m. %H:%M");
    let mut parts = Vec::new();
    for (port, dropout) in found {
        let times: Vec<String> = dropout
            .times
            .iter()
            .map(|(from, back)| match back {
                Some(back) => format!("{} to {}", when(*from), when(*back)),
                None => format!("since {}", when(*from)),
            })
            .collect();
        parts.push(format!(
            "{} was away {} ({} I/O errors meanwhile)",
            device_name(run, port),
            times.join(", "),
            dropout.errors
        ));
    }
    let count: usize = found.values().map(|d| d.times.len()).sum();
    run.event(
        "kern",
        &[
            ("r", Value::from("usb-dropout")),
            ("n", Value::from(i64::try_from(count).unwrap_or(i64::MAX))),
        ],
    );
    run.report(
        "kernel:usb-dropout",
        Severity::Critical,
        &format!("{}. Check cable, hub and power supply.", parts.join("; ")),
    );
}

fn keep_lines(run: &Run, mut behind: BTreeMap<String, Vec<String>>) {
    for lines in behind.values_mut() {
        lines.drain(..lines.len().saturating_sub(SHOWN));
    }
    let file = run.env.paths.state_dir().join(LINES_FILE);
    if let Ok(text) = serde_json::to_vec(&behind)
        && crate::fsutil::write_atomic(&file, &text, 0o600).is_err()
    {
        run.env
            .logger
            .warn("The log lines behind the findings could not be kept.");
    }
}

static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    rule(
        r"(SATA link down|veth[0-9a-f]+|br-[0-9a-f]{12}|docker0|ACPI|DMAR|SGX|nf_conntrack|audit:|segfault at|thermal_sys|watchdog: (Enabling|Disabling|NMI))",
    )
});

/// Classifies one kernel log line; the first matching rule counts.
pub(super) fn classify(line: &str) -> Kind {
    for (name, severity, pattern) in RULES.iter() {
        if pattern.is_match(line) {
            return Kind::Rule(name, *severity);
        }
    }
    if NOISE.is_match(line) {
        Kind::Noise
    } else {
        Kind::Unknown
    }
}

/// The output of a journal run, or why it cannot be trusted: a timeout or a
/// failed run is "unreadable", never "no messages".
fn text_of(output: &Output) -> Option<&str> {
    match output.status {
        Status::Exited(0) => Some(&output.stdout),
        _ => None,
    }
}

/// The readable parts of an output: everything, or, if it was longer than the
/// runner keeps, the beginning and the end without the two lines that the cut
/// broke (V-261). `true`: a part is missing.
fn parts_of(output: &Output) -> Option<(Vec<&str>, bool)> {
    let text = text_of(output)?;
    let Some((head, rest)) = text.split_once(&format!("\n{CUT_MARK} ")) else {
        return Some((vec![text], false));
    };
    let head = head.rsplit_once('\n').map_or("", |(whole, _)| whole);
    // The rest of the mark, then the line that lost its beginning.
    let tail = rest.splitn(3, '\n').nth(2).unwrap_or("");
    Some((vec![head, tail], true))
}

/// One report line per journal entry of `journalctl -o json`, in the form
/// `<time> <host> <identifier>: <message>`.
fn entry_lines(text: &str, zone: &jiff::tz::TimeZone) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let number = index + 1;
        let entry: Value =
            serde_json::from_str(raw).map_err(|error| format!("line {number}: {error}"))?;
        let message = match entry.get("MESSAGE") {
            Some(Value::String(text)) => text.clone(),
            // A field over the size limit is `null` without `--all`.
            Some(Value::Null) => "(message too long for the journal output)".to_owned(),
            // The journal gives a message with non-text bytes as a number list.
            Some(Value::Array(bytes)) => {
                let bytes: Option<Vec<u8>> = bytes
                    .iter()
                    .map(|b| b.as_u64().and_then(|n| u8::try_from(n).ok()))
                    .collect();
                String::from_utf8_lossy(
                    &bytes.ok_or_else(|| format!("line {number}: bad MESSAGE"))?,
                )
                .into_owned()
            }
            _ => return Err(format!("line {number} lacks MESSAGE")),
        };
        let micros: i64 = entry
            .get("__REALTIME_TIMESTAMP")
            .and_then(Value::as_str)
            .and_then(|t| t.parse().ok())
            .ok_or_else(|| format!("line {number} lacks __REALTIME_TIMESTAMP"))?;
        let field = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or("-");
        lines.push(format!(
            "{} {} {}: {}",
            format_epoch(micros / 1_000_000, zone, "%Y-%m-%dT%H:%M:%S%z"),
            field("_HOSTNAME"),
            field("SYSLOG_IDENTIFIER"),
            message.replace('\n', " ")
        ));
    }
    Ok(lines)
}

/// The kernel messages since `since`: warning and worse, plus the disk
/// related info lines, without firewall noise; sorted, unique, the last
/// [`MAX_LINES`]. An `Err` carries the sentence for the finding if the
/// journal cannot be run or read.
fn journal(run: &Run, since: i64) -> Result<(Vec<String>, bool), String> {
    let since = format!("@{since}");
    let base = |priority: &str| {
        Command::new(
            "journalctl",
            &[
                "-k",
                // All boots (V-058): the boot before a crash or the nightly
                // reboot is where disk errors show up.
                "-b",
                "all",
                "-p",
                priority,
                "--since",
                &since,
                "--no-pager",
                "-o",
                "json",
            ],
            JOURNAL_TIMEOUT,
        )
    };
    let unreadable =
        || "The kernel log could not be read: it is NOT confirmed free of disk errors.".to_owned();
    let unknown = |reason: String| {
        format!(
            "The kernel log has an unknown format ({reason}): it is NOT confirmed free of disk errors; update AXIOM or systemd."
        )
    };
    let mut lines = Vec::new();
    let mut cut = false;
    for priority in ["warning", "info"] {
        let output = run
            .env
            .runner
            .run(&base(priority))
            .map_err(|_| unreadable())?;
        let (parts, missing) = parts_of(&output).ok_or_else(unreadable)?;
        cut |= missing;
        for part in parts {
            let found = entry_lines(part, &run.env.zone).map_err(unknown)?;
            lines.extend(
                found
                    .into_iter()
                    .filter(|line| priority == "warning" || DISK_INFO.is_match(line)),
            );
        }
    }
    lines.retain(|line| !line.contains("[UFW BLOCK]"));
    lines.sort_unstable();
    lines.dedup();
    let start = lines.len().saturating_sub(MAX_LINES);
    Ok((lines.split_off(start), cut))
}

fn read_cursor(run: &Run) -> i64 {
    let now = run.env.now;
    let path = run.env.paths.health_kernel_cursor();
    let from_file = std::fs::symlink_metadata(&path)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .and_then(|_| std::fs::read_to_string(&path).ok())
        .and_then(|text| text.lines().next().map(str::to_owned))
        .filter(|text| (9..=12).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|text| text.parse::<i64>().ok())
        .filter(|since| *since <= now);
    from_file.unwrap_or(now - DEFAULT_LOOKBACK)
}

pub(super) fn run(run: &mut Run) {
    let now = run.env.now;
    let since = read_cursor(run).max(now - MAX_LOOKBACK);
    let (mut lines, cut) = match journal(run, since) {
        Ok(found) => found,
        Err(sentence) => {
            // Not readable: the cursor stays, the finding stays open until a
            // night where the log could be read.
            run.report("kernel:unchecked", Severity::Notice, &sentence);
            return;
        }
    };
    let away = dropouts(&mut lines);
    report_dropouts(run, &away);
    let mut behind: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if !away.is_empty() {
        behind.insert(
            "kernel:usb-dropout".to_owned(),
            away.values().flat_map(|d| d.lines.clone()).collect(),
        );
    }
    let mut counts: BTreeMap<&'static str, (u64, Severity, String)> = BTreeMap::new();
    for line in lines.iter().filter(|line| !line.is_empty()) {
        match classify(line) {
            Kind::Noise => {}
            Kind::Unknown => {
                counts
                    .entry("unknown")
                    .or_insert_with(|| (0, Severity::Notice, String::new()))
                    .0 += 1;
            }
            Kind::Rule(name, severity) => {
                let entry = counts.entry(name).or_insert_with(|| {
                    let text = line.split_once(' ').map_or("", |(_, rest)| rest);
                    (0, severity, text.chars().take(FIRST_LINE_CHARS).collect())
                });
                entry.0 += 1;
                behind
                    .entry(format!("kernel:{name}"))
                    .or_default()
                    .push(line.clone());
            }
        }
    }
    keep_lines(run, behind);
    let since_text = format_epoch(since, &run.env.zone, "%F %H:%M");
    for (name, (count, severity, first)) in counts {
        run.event(
            "kern",
            &[
                ("r", Value::from(name)),
                ("n", Value::from(i64::try_from(count).unwrap_or(i64::MAX))),
            ],
        );
        if name != "unknown" {
            run.report(
                &format!("kernel:{name}"),
                severity,
                &format!(
                    "{count} kernel message(s) of the kind {name} since {since_text}; first: {first}"
                ),
            );
        }
    }
    if cut {
        run.report(
            "kernel:truncated",
            Severity::Notice,
            &format!(
                "The kernel log since {since_text} is too long to read completely: only its beginning and end were checked for disk errors. Look with 'journalctl -k -b all --since \"{since_text}\"'."
            ),
        );
    }
    run.domain_ran("kernel");
    super::write_private(&run.env.paths.health_kernel_cursor(), &format!("{now}\n"));
}
