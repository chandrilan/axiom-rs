//! Kernel log triage: the messages since the last check are sorted into
//! rules; one archive event per rule with the count (never the text).

use super::{Run, Severity};
use crate::exec::{Command, Output, Status};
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
        r"usb [0-9.-]+: (USB disconnect|reset )|uas_eh_|usb-storage|ata[0-9.]+: (hard resetting|failed command|exception)|md/raid|md: .*degraded",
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
            "raid",
            Severity::Critical,
            rule(r"(md/raid.*(Disk failure|Operation continuing)|md:.*degraded)"),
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

fn text_of(output: &Output) -> &str {
    match output.status {
        Status::TimedOut => "",
        _ => &output.stdout,
    }
}

/// The kernel messages since `since`: warning and worse, plus the disk
/// related info lines, without firewall noise; sorted, unique, the last
/// [`MAX_LINES`]. `None` if the journal cannot be run at all.
fn journal(run: &Run, since: i64) -> Option<Vec<String>> {
    let since = format!("@{since}");
    let base = |priority: &str| {
        Command::new(
            "journalctl",
            &[
                "-k",
                "-p",
                priority,
                "--since",
                &since,
                "--no-pager",
                "-o",
                "short-iso",
            ],
            JOURNAL_TIMEOUT,
        )
    };
    let warnings = run.env.runner.run(&base("warning")).ok()?;
    let mut lines: Vec<String> = text_of(&warnings).lines().map(str::to_owned).collect();
    if let Ok(info) = run.env.runner.run(&base("info")) {
        lines.extend(
            text_of(&info)
                .lines()
                .filter(|line| DISK_INFO.is_match(line))
                .map(str::to_owned),
        );
    }
    lines.retain(|line| !line.contains("[UFW BLOCK]"));
    lines.sort_unstable();
    lines.dedup();
    let start = lines.len().saturating_sub(MAX_LINES);
    Some(lines.split_off(start))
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
    let since = read_cursor(run);
    let Some(lines) = journal(run, since) else {
        // Not readable: the cursor stays, the finding stays open until a
        // night where the log could be read.
        run.report(
            "kernel:unchecked",
            Severity::Notice,
            "The kernel log could not be read: it is NOT confirmed free of disk errors.",
        );
        return;
    };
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
            }
        }
    }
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
    run.domain_ran("kernel");
    super::write_private(&run.env.paths.health_kernel_cursor(), &format!("{now}\n"));
}
