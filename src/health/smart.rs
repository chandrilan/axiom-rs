//! SMART of the physical disks: failing status, counters that must not
//! grow, temperature and SSD wear. One archive event `smart` per disk.

use super::{Run, Severity};
use crate::exec::{Command, Output, Status};
use crate::fsutil;
use crate::smartctl::{self, Attributes, Verdict};
use regex::Regex;
use serde_json::Value;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

const LSBLK_TIMEOUT: Duration = Duration::from_secs(30);
const SMARTCTL_TIMEOUT: Duration = Duration::from_secs(90);
const TEMP_HDD: (i64, i64) = (55, 60);
const TEMP_SSD: (i64, i64) = (70, 80);
const WEAR_WARN: i64 = 20;
const WEAR_CRIT: i64 = 10;
/// How many characters of the serial number belong to the identity of a disk.
const SERIAL_TAIL: usize = 4;

/// Baseline id of the `NVMe` media error counter (no ATA attribute has it).
const NVME_MEDIA_ERRORS: u32 = 1000;

/// Counters that must not grow, with the finding they raise.
const COUNTERS: [u32; 7] = [5, 196, 187, 184, 199, 197, 198];

static DISK_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(sd[a-z]+|nvme[0-9]+n[0-9]+|vd[a-z]+)$").expect("valid pattern")
});
static MODEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]+$").expect("valid pattern"));

/// Exit status and standard output of a `smartctl` call, like the shell:
/// a time limit is 124, a missing program 127, a signal 128 + number. The
/// standard error is not part of the JSON and is left out.
fn smartctl(run: &Run, args: &[&str]) -> (i32, String) {
    let command = Command::new("smartctl", args, SMARTCTL_TIMEOUT);
    match run.env.runner.run(&command) {
        Ok(Output { status, stdout, .. }) => {
            let code = match status {
                Status::Exited(code) => code,
                Status::TimedOut => 124,
                Status::Yielded => 75,
                Status::Signaled(signal) => 128 + signal,
            };
            (code, stdout)
        }
        Err(_) => (127, String::new()),
    }
}

/// The model name of the disk `kernel_name` (the by-id link without bus
/// prefix and serial number) and its identity: the model plus the last
/// characters of the serial number, so that two disks of one model (a RAID
/// pair) have their own baseline and findings (V-056).
pub(crate) fn model_from_by_id(dir: &Path, kernel_name: &str) -> Option<(String, String)> {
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
        let (model, serial) = stripped
            .rsplit_once('_')
            .map_or((stripped, ""), |(model, serial)| (model, serial));
        let tail: Vec<char> = serial.chars().filter(char::is_ascii_alphanumeric).collect();
        let tail: String = tail[tail.len().saturating_sub(SERIAL_TAIL)..]
            .iter()
            .collect();
        let identity = if tail.is_empty() {
            model.to_owned()
        } else {
            format!("{model}-{tail}")
        };
        return Some((model.to_owned(), identity));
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
    /// `temperature.current`; used when the disk has no attribute 194
    temperature: Option<i64>,
}

fn report_exit_bits(run: &mut Run, disk: &Disk, status: i32) {
    let (model, device) = (disk.model, disk.device);
    let (key, severity, text) = match smartctl::verdict(status) {
        None => return,
        Some(Verdict::Failing) => (
            "status",
            Severity::Critical,
            format!("SMART reports that {model} ({device}) is failing."),
        ),
        Some(Verdict::Prefail) => (
            "status",
            Severity::Critical,
            format!("A prefailure attribute of {model} ({device}) is at or below its threshold."),
        ),
        Some(Verdict::SelfTest) => (
            "selftest",
            Severity::Warning,
            format!("The self-test log of {model} ({device}) has errors."),
        ),
        Some(Verdict::ErrorLog) => (
            "errorlog",
            Severity::Notice,
            format!("The SMART error log of {model} ({device}) has entries."),
        ),
    };
    run.report(&format!("smart:{model}:{key}"), severity, &text);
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

/// The health log of an `NVMe` disk: the warnings of the disk itself, the spare
/// area and the life used up; media errors are a counter like the others
/// (baseline = first sight, `axiom health accept` takes today's value).
fn check_nvme(run: &mut Run, disk: &Disk, log: &smartctl::Nvme) {
    let (model, device) = (disk.model, disk.device);
    if log.critical_warning != 0 {
        run.report(
            &format!("smart:{model}:status"),
            Severity::Critical,
            &format!(
                "{model} ({device}) reports a critical warning (0x{:02x}).",
                log.critical_warning
            ),
        );
    }
    if log.available_spare < log.available_spare_threshold {
        run.report(
            &format!("smart:{model}:spare"),
            Severity::Critical,
            &format!(
                "{model} ({device}) has only {} % spare area left.",
                log.available_spare
            ),
        );
    }
    let left = 100 - log.percentage_used;
    let severity = if left < WEAR_CRIT {
        Some(Severity::Critical)
    } else if left < WEAR_WARN {
        Some(Severity::Warning)
    } else {
        None
    };
    if let Some(severity) = severity {
        run.report(
            &format!("smart:{model}:wear"),
            severity,
            &format!("{model} has {left} % of its life left."),
        );
    }
    let baseline_path = run.env.paths.smart_baseline();
    let baseline = Baseline(&baseline_path);
    let base = baseline.get(model, NVME_MEDIA_ERRORS).unwrap_or_else(|| {
        baseline.set(model, NVME_MEDIA_ERRORS, log.media_errors);
        log.media_errors
    });
    if log.media_errors > base {
        run.report(
            &format!("smart:{model}:media-errors"),
            Severity::Warning,
            &format!(
                "{model} ({device}) counts {} media errors (was {base}).",
                log.media_errors
            ),
        );
    }
}

/// Temperature: attribute 194 (the first number of the raw value), else
/// `temperature.current` (`NVMe`, `SCSI`).
fn check_temperature(run: &mut Run, disk: &Disk) {
    let Some(temp) = disk.attributes.raw.get(&194).copied().or(disk.temperature) else {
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

/// What the disk said, after the plain call and, if that gave no table, the
/// SAT pass-through (USB bridges).
enum Reading {
    Table(smartctl::Report, i32),
    /// No table: the exit status and what the program said about it.
    Unreadable(i32, Option<String>),
    /// The output is not smartctl JSON of format version 1.
    UnknownFormat(i32, String),
}

fn read_disk(run: &Run, device: &str) -> Reading {
    let mut last = Reading::Unreadable(127, None);
    let mut unknown: Option<(i32, String)> = None;
    for extra in [&[][..], &["-d", "sat"][..]] {
        let mut args = vec!["-j", "-H", "-A"];
        args.extend_from_slice(extra);
        args.push(device);
        let (status, stdout) = smartctl(run, &args);
        last = if stdout.trim().is_empty() {
            Reading::Unreadable(status, None)
        } else {
            match smartctl::parse(&stdout) {
                Ok(report) if !report.attributes.is_empty() || report.nvme.is_some() => {
                    return Reading::Table(report, status);
                }
                Ok(report) => Reading::Unreadable(status, report.message),
                Err(reason) => {
                    unknown.get_or_insert((status, reason.clone()));
                    Reading::UnknownFormat(status, reason)
                }
            }
        };
    }
    // A format error is the more important finding than "no answer".
    unknown.map_or(last, |(status, reason)| {
        Reading::UnknownFormat(status, reason)
    })
}

fn check_disk(run: &mut Run, name: &str, rotational: bool) {
    let (legacy, model) = model_from_by_id(&run.env.paths.disk_by_id_dir(), name)
        .filter(|(legacy, identity)| MODEL.is_match(legacy) && MODEL.is_match(identity))
        .unwrap_or_else(|| (name.to_owned(), name.to_owned()));
    let device = format!("/dev/{name}");
    let (report, status) = match read_disk(run, &device) {
        Reading::Table(report, status) => (report, status),
        Reading::Unreadable(status, detail) => {
            let detail = detail.map_or_else(String::new, |text| format!(": {text}"));
            // The exit bits of the program count even without a table.
            let empty = Attributes::default();
            let disk = Disk {
                model: &model,
                device: &device,
                rotational,
                attributes: &empty,
                temperature: None,
            };
            report_exit_bits(run, &disk, status);
            run.report(
                &format!("smart:{model}:unchecked"),
                Severity::Notice,
                &format!(
                    "SMART of {device} could not be read (smartctl status {status}{detail}); the disk is NOT confirmed healthy."
                ),
            );
            return;
        }
        Reading::UnknownFormat(status, reason) => {
            run.report(
                &format!("smart:{model}:format"),
                Severity::Warning,
                &format!(
                    "The smartctl output for {device} has an unknown format ({reason}; status {status}): update AXIOM or smartmontools; the disk is NOT confirmed healthy."
                ),
            );
            return;
        }
    };
    let attributes = report.attributes;
    let (current, log) = (report.temperature, report.nvme);
    run.domain_ran(&format!("smart:{model}"));
    // Findings under the old key (the model alone) end with the switch.
    if legacy != model {
        run.domain_ran(&format!("smart:{legacy}"));
    }
    let disk = Disk {
        model: &model,
        device: &device,
        rotational,
        attributes: &attributes,
        temperature: current,
    };
    report_exit_bits(run, &disk, status);
    if let Some(log) = &log {
        check_nvme(run, &disk, log);
    }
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

/// `lsblk` writes `rota` as a boolean, a number or a string by version.
fn is_rotational(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text == "1",
        Some(Value::Number(number)) => number.as_u64() == Some(1),
        _ => false,
    }
}

/// The physical disks (name, rotational) from `lsblk -J`. A failed or
/// partial run, empty output or output of another shape is an error, never
/// "no disk".
fn list_disks(run: &Run) -> Result<Vec<(String, bool)>, String> {
    let out = run
        .env
        .runner
        .run(&Command::new(
            "lsblk",
            &["-J", "-d", "-o", "NAME,TYPE,ROTA"],
            LSBLK_TIMEOUT,
        ))
        .map_err(|error| format!("lsblk could not be run: {error}"))?;
    if out.status != Status::Exited(0) {
        return Err("lsblk did not end successfully".to_owned());
    }
    if out.stdout.trim().is_empty() {
        return Err("lsblk printed nothing".to_owned());
    }
    let root: Value =
        serde_json::from_str(&out.stdout).map_err(|error| format!("not JSON: {error}"))?;
    let devices = root
        .get("blockdevices")
        .and_then(Value::as_array)
        .ok_or_else(|| "no blockdevices list".to_owned())?;
    let mut disks = Vec::new();
    for device in devices {
        let (Some(name), Some(kind)) = (
            device.get("name").and_then(Value::as_str),
            device.get("type").and_then(Value::as_str),
        ) else {
            return Err("a device lacks name or type".to_owned());
        };
        if kind == "disk" && DISK_NAME.is_match(name) {
            disks.push((name.to_owned(), is_rotational(device.get("rota"))));
        }
    }
    Ok(disks)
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
    let disks = match list_disks(run) {
        Ok(disks) => disks,
        Err(reason) => {
            run.report(
                "smart:all:unchecked",
                Severity::Warning,
                &format!("The lsblk output is unusable or has an unknown format ({reason}): no disk is checked."),
            );
            run.domain_ran("smart:all");
            return;
        }
    };
    let found = !disks.is_empty();
    for (name, rotational) in disks {
        check_disk(run, &name, rotational);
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

#[cfg(test)]
mod identity_tests {
    use super::model_from_by_id;

    fn dir_with(links: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, target) in links {
            std::os::unix::fs::symlink(target, dir.path().join(name)).unwrap();
        }
        dir
    }

    #[test]
    fn two_disks_of_one_model_have_their_own_identity() {
        let dir = dir_with(&[
            ("ata-ST4000DM004-2U9104_ZDH1AAAA", "../../sda"),
            ("ata-ST4000DM004-2U9104_ZDH1BBBB", "../../sdb"),
            ("ata-NOSERIAL", "../../sdc"),
        ]);
        let a = model_from_by_id(dir.path(), "sda").unwrap();
        let b = model_from_by_id(dir.path(), "sdb").unwrap();
        assert_eq!(a.0, b.0, "the model is the same");
        assert_eq!(a.1, "ST4000DM004-2U9104-AAAA");
        assert_eq!(b.1, "ST4000DM004-2U9104-BBBB");
        assert_eq!(model_from_by_id(dir.path(), "sdc").unwrap().1, "NOSERIAL");
        assert!(model_from_by_id(dir.path(), "sdz").is_none());
    }
}
