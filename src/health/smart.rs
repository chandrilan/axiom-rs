//! SMART of the physical disks: failing status, counters that must not
//! grow, temperature and SSD wear. One archive event `smart` per disk.

use super::{Run, Severity};
use crate::exec::{Command, Output, Status};
use crate::fsutil;
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

const LSBLK_TIMEOUT: Duration = Duration::from_secs(30);
const SMARTCTL_TIMEOUT: Duration = Duration::from_secs(90);
const TEMP_HDD: (i64, i64) = (55, 60);
const TEMP_SSD: (i64, i64) = (70, 80);
const WEAR_WARN: i64 = 20;
const WEAR_CRIT: i64 = 10;
/// Counters that must not grow, with the finding they raise.
const COUNTERS: [u32; 7] = [5, 196, 187, 184, 199, 197, 198];

static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ *[0-9]+ [A-Za-z0-9_-]+ +0x[0-9a-fA-F]+ ").expect("valid pattern")
});
static DISK_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(sd[a-z]+|nvme[0-9]+n[0-9]+|vd[a-z]+)$").expect("valid pattern")
});
static MODEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]+$").expect("valid pattern"));

/// The attributes of one `smartctl -A` table.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Attributes {
    /// id → raw value (the leading digits of the raw column)
    pub raw: HashMap<u32, i64>,
    /// id → normalized value
    pub normalized: HashMap<u32, i64>,
}

impl Attributes {
    fn is_empty(&self) -> bool {
        self.raw.is_empty()
    }
}

fn leading_number(text: &str) -> i64 {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

/// Reads the attribute table of a `smartctl -H -A` output.
pub(super) fn parse_attributes(output: &str) -> Attributes {
    let mut attributes = Attributes::default();
    for line in output.lines().filter(|line| ATTRIBUTE.is_match(line)) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(id), Some(normalized), Some(raw)) = (
            fields.first().and_then(|f| f.parse::<u32>().ok()),
            fields.get(3),
            fields.get(9),
        ) else {
            continue;
        };
        attributes.normalized.insert(id, leading_number(normalized));
        attributes.raw.insert(id, leading_number(raw));
    }
    attributes
}

/// Exit status and combined output of a `smartctl` call, like the shell:
/// a time limit is 124, a missing program 127, a signal 128 + number.
fn smartctl(run: &Run, args: &[&str]) -> (i32, String) {
    let command = Command::new("smartctl", args, SMARTCTL_TIMEOUT);
    match run.env.runner.run(&command) {
        Ok(Output {
            status,
            stdout,
            stderr,
            ..
        }) => {
            let code = match status {
                Status::Exited(code) => code,
                Status::TimedOut => 124,
                Status::Signaled(signal) => 128 + signal,
            };
            (code, format!("{stdout}{stderr}"))
        }
        Err(_) => (127, String::new()),
    }
}

/// The model name of the disk `kernel_name`: the by-id link without bus
/// prefix and serial number.
fn model_from_by_id(dir: &Path, kernel_name: &str) -> Option<String> {
    let mut names: Vec<(usize, String)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let order = ["ata-", "nvme-", "usb-"]
                .iter()
                .position(|prefix| name.starts_with(prefix))?;
            Some((order, name))
        })
        .collect();
    names.sort();
    for (_, name) in names {
        let Ok(target) = std::fs::read_link(dir.join(&name)) else {
            continue;
        };
        if target.file_name().is_none_or(|t| t != kernel_name) {
            continue;
        }
        let stripped = ["ata-", "nvme-", "usb-"]
            .iter()
            .fold(name.as_str(), |text, prefix| {
                text.strip_prefix(prefix).unwrap_or(text)
            });
        let model = stripped
            .rsplit_once('_')
            .map_or(stripped, |(model, _)| model);
        return Some(model.to_owned());
    }
    None
}

/// The accepted counter values (`smart-baseline.tsv`: model⇥attribute⇥value).
struct Baseline<'a>(&'a Path);

impl Baseline<'_> {
    fn lines(&self) -> Vec<String> {
        let regular = std::fs::symlink_metadata(self.0).is_ok_and(|m| m.is_file());
        if !regular {
            return Vec::new();
        }
        std::fs::read_to_string(self.0)
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn get(&self, model: &str, id: u32) -> Option<i64> {
        let prefix = format!("{model}\t{id}\t");
        self.lines()
            .iter()
            .find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
            .and_then(|value| value.trim().parse().ok())
    }

    fn set(&self, model: &str, id: u32, value: i64) {
        let prefix = format!("{model}\t{id}\t");
        let mut lines: Vec<String> = self
            .lines()
            .into_iter()
            .filter(|line| !line.starts_with(&prefix))
            .collect();
        lines.push(format!("{prefix}{value}"));
        let mut data = lines.join("\n");
        data.push('\n');
        let _ = fsutil::write_atomic(self.0, data.as_bytes(), 0o600);
    }
}

/// One disk under test.
struct Disk<'a> {
    model: &'a str,
    device: &'a str,
    rotational: bool,
    attributes: &'a Attributes,
}

fn report_exit_bits(run: &mut Run, disk: &Disk, status: i32) {
    let (model, device) = (disk.model, disk.device);
    if status & 8 != 0 {
        run.report(
            &format!("smart:{model}:status"),
            Severity::Critical,
            &format!("SMART reports that {model} ({device}) is failing."),
        );
    } else if status & 16 != 0 {
        run.report(
            &format!("smart:{model}:status"),
            Severity::Critical,
            &format!("A prefailure attribute of {model} ({device}) is at or below its threshold."),
        );
    } else if status & 128 != 0 {
        run.report(
            &format!("smart:{model}:selftest"),
            Severity::Warning,
            &format!("The self-test log of {model} ({device}) has errors."),
        );
    } else if status & 64 != 0 {
        run.report(
            &format!("smart:{model}:errorlog"),
            Severity::Notice,
            &format!("The SMART error log of {model} ({device}) has entries."),
        );
    }
}

/// Counters that must not grow. Baseline: the first sight (the disk may
/// carry old reallocations); pending and uncorrectable sectors always start
/// at zero. `axiom health accept` takes today's values.
fn check_counters(run: &mut Run, disk: &Disk) {
    let (model, device) = (disk.model, disk.device);
    let baseline_path = run.env.paths.smart_baseline();
    let baseline = Baseline(&baseline_path);
    for id in COUNTERS {
        let Some(&value) = disk.attributes.raw.get(&id) else {
            continue;
        };
        let base = baseline.get(model, id).unwrap_or_else(|| {
            let base = if matches!(id, 197 | 198) && !run.accepting {
                0
            } else {
                value
            };
            baseline.set(model, id, base);
            base
        });
        if value <= base {
            continue;
        }
        let (key, severity) = match id {
            197 => ("pending", Severity::Critical),
            198 => ("uncorrectable", Severity::Critical),
            5 | 196 => ("reallocated", Severity::Warning),
            187 => ("reported-uncorrect", Severity::Warning),
            184 => ("end-to-end", Severity::Warning),
            _ => ("crc", Severity::Warning),
        };
        run.report(
            &format!("smart:{model}:{key}"),
            severity,
            &format!("Attribute {id} of {model} ({device}) rose from {base} to {value}."),
        );
    }
}

/// Temperature: attribute 194 (the first number of the raw value).
fn check_temperature(run: &mut Run, disk: &Disk) {
    let Some(&temp) = disk.attributes.raw.get(&194) else {
        return;
    };
    let (warn, crit) = if disk.rotational { TEMP_HDD } else { TEMP_SSD };
    let severity = if temp >= crit {
        Severity::Critical
    } else if temp >= warn {
        Severity::Warning
    } else {
        return;
    };
    run.report(
        &format!("smart:{}:temperature", disk.model),
        severity,
        &format!("{} ({}) is at {temp} °C.", disk.model, disk.device),
    );
}

/// Wear of an SSD: the normalized value counts down from 100.
fn check_wear(run: &mut Run, disk: &Disk) {
    if disk.rotational {
        return;
    }
    let Some(&wear) = [233, 177, 231]
        .iter()
        .find_map(|id| disk.attributes.normalized.get(id))
    else {
        return;
    };
    let severity = if wear < WEAR_CRIT {
        Severity::Critical
    } else if wear < WEAR_WARN {
        Severity::Warning
    } else {
        return;
    };
    run.report(
        &format!("smart:{}:wear", disk.model),
        severity,
        &format!("{} has {wear} % of its life left.", disk.model),
    );
}

fn check_disk(run: &mut Run, name: &str, rotational: bool) {
    let model = model_from_by_id(&run.env.paths.disk_by_id_dir(), name)
        .filter(|model| MODEL.is_match(model))
        .unwrap_or_else(|| name.to_owned());
    let device = format!("/dev/{name}");
    let (mut status, output) = smartctl(run, &["-H", "-A", &device]);
    let mut attributes = parse_attributes(&output);
    if attributes.is_empty() {
        // Behind a USB bridge the plain request often does not get through;
        // the SAT pass-through does.
        let (sat_status, sat_output) = smartctl(run, &["-H", "-A", "-d", "sat", &device]);
        status = sat_status;
        attributes = parse_attributes(&sat_output);
    }
    if attributes.is_empty() {
        run.report(
            &format!("smart:{model}:unchecked"),
            Severity::Notice,
            &format!(
                "SMART of {device} could not be read (smartctl status {status}); the disk is NOT confirmed healthy."
            ),
        );
        return;
    }
    run.domain_ran(&format!("smart:{model}"));
    let disk = Disk {
        model: &model,
        device: &device,
        rotational,
        attributes: &attributes,
    };
    report_exit_bits(run, &disk, status);
    check_counters(run, &disk);
    check_temperature(run, &disk);
    check_wear(run, &disk);

    let raw = |id: u32| attributes.raw.get(&id).copied().unwrap_or(0);
    run.event(
        "smart",
        &[
            ("dev", Value::from(model.as_str())),
            ("tc", Value::from(raw(194))),
            ("rs", Value::from(raw(5))),
            ("pc", Value::from(raw(197))),
            ("h", Value::from(raw(9))),
        ],
    );
}

/// Every physical disk; a missing `smartctl` or `lsblk` is "not
/// checkable", not "healthy".
pub(super) fn run(run: &mut Run) {
    // Without the program nothing can be asked; `smartctl --version` tells
    // whether it exists at all.
    let probe = Command::new("smartctl", &["--version"], Duration::from_secs(10));
    if run.env.runner.run(&probe).is_err() {
        run.report(
            "smart:all:unchecked",
            Severity::Notice,
            "smartctl is not installed: no disk is checked.",
        );
        run.domain_ran("smart:all");
        return;
    }
    let listing = run
        .env
        .runner
        .run(&Command::new(
            "lsblk",
            &["-dn", "-o", "NAME,TYPE,ROTA"],
            LSBLK_TIMEOUT,
        ))
        .ok()
        .filter(|out| out.status == Status::Exited(0) || !out.stdout.is_empty())
        .map(|out| out.stdout)
        .unwrap_or_default();
    let mut found = false;
    for line in listing.lines() {
        let mut fields = line.split_whitespace();
        let (Some(name), Some(kind)) = (fields.next(), fields.next()) else {
            continue;
        };
        if kind != "disk" || !DISK_NAME.is_match(name) {
            continue;
        }
        found = true;
        check_disk(run, name, fields.next() == Some("1"));
    }
    if !found {
        run.report(
            "smart:all:unchecked",
            Severity::Notice,
            "No physical disk was found: nothing is checked.",
        );
    }
    run.domain_ran("smart:all");
}
