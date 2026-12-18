//! `axiom offsite-pi disk-check [--boot]`: hourly watch over the backup disk
//! (present, SMART, Btrfs counters) and the message after a restart.

use super::{EXIT_BUSY, EXIT_UNDELIVERED, Pi, span};
use crate::exec::tail_lines;
use std::time::Duration;

const STATE: &str = "var/lib/offsite-disk-check";
const REMIND_MISSING: i64 = 43_200;
const REBOOT_AFTER: i64 = 90 * 86_400;
const REBOOT_EVERY: i64 = 30 * 86_400;
const SMART_EVERY: i64 = 82_800;
const BOOT_WAIT: u64 = 180;
const DUMP_LINES: usize = 15;
const MISSING_LINES: usize = 8;
const BOOT_MAX_CHARS: usize = 1500;
const COUNTERS: [(&str, &str); 5] = [
    ("5", "reallocated sectors"),
    ("187", "reported uncorrectable errors"),
    ("197", "pending sectors"),
    ("198", "offline uncorrectable sectors"),
    ("199", "UDMA CRC errors (cable or adapter)"),
];

/// The SMART health word and the five counters of one reading.
pub type SmartFacts = (Option<String>, Vec<(String, u64)>);

/// Pulls the SMART health word and the five counters out of `smartctl -j`.
///
/// # Errors
///
/// A text with the reason, if the output is not smartctl JSON.
pub fn parse_smart(text: &str) -> Result<SmartFacts, String> {
    let report = crate::smartctl::parse(text)?;
    let health = report
        .passed
        .map(|passed| if passed { "PASSED" } else { "FAILED" }.to_owned());
    let counters = COUNTERS
        .iter()
        .filter_map(|(id, _)| {
            let raw = report.attributes.raw.get(&id.parse().ok()?)?;
            Some(((*id).to_owned(), u64::try_from(*raw).unwrap_or(0)))
        })
        .collect();
    Ok((health, counters))
}

impl Pi<'_> {
    fn state_path(&self, name: &str) -> std::path::PathBuf {
        self.at(STATE).join(name)
    }

    fn state(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.state_path(name)).ok()
    }

    fn set_state(&self, name: &str, text: &str) {
        let dir = self.at(STATE);
        let _ = crate::fsutil::create_private_dir(&dir);
        let _ = crate::fsutil::write_atomic(&self.state_path(name), text.as_bytes(), 0o600);
    }

    fn clear_state(&self, name: &str) {
        let _ = std::fs::remove_file(self.state_path(name));
    }

    fn kernel_lines(&self, count: usize, filtered: bool) -> String {
        let log = self.text("dmesg", &[], 30).unwrap_or_default();
        if !filtered {
            return tail_lines(&log, count);
        }
        let keep: Vec<&str> = log
            .lines()
            .filter(|l| {
                let l = l.to_lowercase();
                [
                    "usb",
                    "uas",
                    "btrfs",
                    "reset",
                    "disconnect",
                    "under-voltage",
                    "undervoltage",
                    "i/o error",
                ]
                .iter()
                .any(|k| l.contains(k))
                    || l.contains(" sd")
            })
            .collect();
        tail_lines(&keep.join("\n"), count)
    }

    fn write_dump(&self, mounted: bool) {
        let now = (self.clock)();
        let power = self
            .text("vcgencmd", &["get_throttled"], 15)
            .unwrap_or_default();
        let uptime = self.text("uptime", &["-p"], 15).unwrap_or_default();
        let body = format!(
            "dumped_at={now}\nuptime={}\ndisk={}\npower={}\n{}\n",
            uptime.trim(),
            if mounted { "mounted" } else { "missing" },
            power.trim(),
            self.kernel_lines(DUMP_LINES, false)
        );
        self.set_state("last-dump", &body);
    }

    fn boot_message(&self) -> String {
        let when = |t: i64| crate::timefmt::format_epoch(t, &self.zone, "%Y-%m-%d %H:%M");
        match self.state("last-dump") {
            Some(dump) => {
                let at = dump
                    .lines()
                    .find_map(|l| l.strip_prefix("dumped_at="))
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let text: String = dump.chars().take(BOOT_MAX_CHARS).collect();
                format!(
                    "ℹ️ The Pi started. Last state before the restart, dumped {}:\n{}",
                    when(at),
                    text.trim_end()
                )
            }
            None => "ℹ️ The Pi started. There is no dump from before the restart (first start after the installation, or the state directory was cleared).".to_owned(),
        }
    }

    fn pending_boot(&self) -> bool {
        let Some(text) = self.state("boot-pending") else {
            return true;
        };
        if (self.send)(&text) {
            self.clear_state("boot-pending");
            true
        } else {
            false
        }
    }

    fn disk_present(&self) -> Result<(), String> {
        let mount = self.mount_text();
        if !self.ensure_mounted() {
            return Err(format!(
                "{mount} is not mounted and mounting it failed (the disk is switched off, unplugged or has no power)."
            ));
        }
        if !self.is_btrfs() {
            return Err(format!(
                "{mount} is mounted but is not a Btrfs file system."
            ));
        }
        Ok(())
    }

    fn check_missing(&self, reason: &str, now: i64) -> bool {
        let lines = self.kernel_lines(MISSING_LINES, true);
        match self.state("disk-state") {
            None => {
                let message = format!(
                    "⚠️ Offsite disk missing: {reason} The next pull (04:30) will fail until the disk is back; nothing is written to the SD card. Last kernel lines:\n{lines}"
                );
                if (self.send)(&message) {
                    self.set_state("disk-state", &format!("down {now} {now}\n"));
                    true
                } else {
                    false
                }
            }
            Some(state) => {
                let parts: Vec<i64> = state
                    .split_whitespace()
                    .skip(1)
                    .filter_map(|p| p.parse().ok())
                    .collect();
                let (first, last) = (
                    parts.first().copied().unwrap_or(now),
                    parts.get(1).copied().unwrap_or(now),
                );
                if now - last < REMIND_MISSING {
                    return true;
                }
                let message = format!(
                    "⚠️ Offsite disk still missing for {}: {reason} Last kernel lines:\n{lines}",
                    span(now - first)
                );
                if (self.send)(&message) {
                    self.set_state("disk-state", &format!("down {first} {now}\n"));
                    true
                } else {
                    false
                }
            }
        }
    }

    fn disk_back(&self, now: i64) -> bool {
        let mount = self.mount_text();
        let Some(state) = self.state("disk-state") else {
            return true;
        };
        let first: i64 = state
            .split_whitespace()
            .nth(1)
            .and_then(|v| v.parse().ok())
            .unwrap_or(now);
        let message = format!(
            "✅ Offsite disk is back: {mount} is mounted again (missing for {}).",
            span(now - first)
        );
        if (self.send)(&message) {
            self.clear_state("disk-state");
            true
        } else {
            false
        }
    }

    /// Reports a changed health word and rising counters of a readable report.
    fn smart_report(&self, health: Option<&str>, counters: &[(String, u64)]) -> bool {
        let mut ok = true;
        self.clear_state("smart-unreadable");
        self.clear_state("smart-format");
        if let Some(word) = health {
            let changed = self
                .state("smart-health")
                .is_none_or(|old| old.trim() != word);
            if word != "PASSED" && word != "OK" && changed {
                let message = format!(
                    "⚠️ SMART health of the offsite disk is \"{word}\" (not PASSED). Plan a replacement; the data on the disk is the only offsite copy."
                );
                if (self.send)(&message) {
                    self.set_state("smart-health", &format!("{word}\n"));
                } else {
                    ok = false;
                }
            } else if word == "PASSED" || word == "OK" {
                self.set_state("smart-health", &format!("{word}\n"));
            }
        }
        let old = self.state("smart-counters").unwrap_or_default();
        let known = |id: &str| {
            old.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k == id).then(|| v.parse::<u64>().ok()).flatten()
            })
        };
        let rises: Vec<String> = counters
            .iter()
            .filter_map(|(id, now_value)| {
                let before = known(id)?;
                (*now_value > before).then(|| {
                    let name = COUNTERS
                        .iter()
                        .find(|(c, _)| c == id)
                        .map_or("", |(_, n)| *n);
                    format!("{name} {before} -> {now_value}")
                })
            })
            .collect();
        let saved = || {
            counters.iter().fold(String::new(), |mut acc, (id, v)| {
                let _ = std::fmt::Write::write_fmt(&mut acc, format_args!("{id}={v}\n"));
                acc
            })
        };
        if rises.is_empty() {
            self.set_state("smart-counters", &saved());
        } else {
            let message = format!(
                "⚠️ SMART counter of the offsite disk rose: {}, check the disk and its cable.",
                rises.join(", ")
            );
            if (self.send)(&message) {
                self.set_state("smart-counters", &saved());
            } else {
                ok = false;
            }
        }
        ok
    }

    fn smart_check(&self, now: i64) -> bool {
        if let Some(last) = self
            .state("smart-last")
            .and_then(|v| v.trim().parse::<i64>().ok())
            && now - last < SMART_EVERY
        {
            return true;
        }
        let mount = self.mount().display().to_string();
        let device = self
            .text("findmnt", &["-no", "SOURCE", "--", &mount], 30)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .and_then(|source| {
                self.text("lsblk", &["-no", "PKNAME", &source], 30)
                    .map(|p| format!("/dev/{}", p.trim()))
            });
        let report = device
            .as_deref()
            .and_then(|d| self.run("smartctl", &["-j", "-H", "-A", "-d", "sat", d], 60))
            .map(|o| o.stdout)
            .filter(|text| !text.trim().is_empty());
        let parsed = report.as_deref().map(parse_smart);
        let unknown = parsed.as_ref().and_then(|p| p.as_ref().err()).cloned();
        let (health, counters) = parsed.and_then(Result::ok).unwrap_or_default();
        let mut ok = true;
        if let Some(reason) = unknown {
            if self.state("smart-format").is_none() {
                let message = format!(
                    "⚠️ The smartctl output for the offsite disk has an unknown format ({reason}). The disk is NOT confirmed healthy; update AXIOM or smartmontools. Reported only once."
                );
                if (self.send)(&message) {
                    self.set_state("smart-format", "1\n");
                } else {
                    ok = false;
                }
            }
        } else if health.is_none() && counters.is_empty() {
            if self.state("smart-unreadable").is_none() {
                let message = "ℹ️ SMART of the offsite disk cannot be read (the USB adapter may not pass SMART commands). It is checked again daily and reported only once.";
                if (self.send)(message) {
                    self.set_state("smart-unreadable", "1\n");
                } else {
                    ok = false;
                }
            }
        } else {
            ok = self.smart_report(health.as_deref(), &counters);
        }
        if ok {
            self.set_state("smart-last", &format!("{now}\n"));
        }
        ok
    }

    fn btrfs_check(&self) -> bool {
        let mount = self.mount().display().to_string();
        // A failed command is as unchecked as an unreadable format: it is
        // reported (once), not taken for "no errors".
        let checked = self
            .text("btrfs", &super::scrub::device_stats_args(&mount), 60)
            .ok_or_else(|| "the command failed or printed nothing".to_owned())
            .and_then(|text| super::scrub::device_errors(&text));
        let sum = match checked {
            Ok(sum) => {
                self.clear_state("btrfs-format");
                sum
            }
            Err(reason) => {
                if self.state("btrfs-format").is_none() {
                    let message = format!(
                        "⚠️ The output of btrfs device stats has an unknown format ({reason}). The error counters of the offsite disk are NOT checked; update AXIOM or btrfs-progs. Reported only once."
                    );
                    if !(self.send)(&message) {
                        return false;
                    }
                    self.set_state("btrfs-format", "1\n");
                }
                return true;
            }
        };
        let before = self
            .state("btrfs-errors")
            .and_then(|v| v.trim().parse::<u64>().ok());
        match before {
            Some(old) if sum > old => {
                let message = format!(
                    "⚠️ The Btrfs error counters of the offsite disk rose from {old} to {sum} (btrfs device stats {mount})."
                );
                if (self.send)(&message) {
                    self.set_state("btrfs-errors", &format!("{sum}\n"));
                    true
                } else {
                    false
                }
            }
            _ => {
                self.set_state("btrfs-errors", &format!("{sum}\n"));
                true
            }
        }
    }

    fn reboot_notice(&self, now: i64) -> bool {
        let mount = self.mount_text();
        if !self.at("run/reboot-required").exists() {
            self.clear_state("reboot-first-seen");
            self.clear_state("reboot-notice");
            return true;
        }
        let first = self
            .state("reboot-first-seen")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or_else(|| {
                self.set_state("reboot-first-seen", &format!("{now}\n"));
                now
            });
        let last = self
            .state("reboot-notice")
            .and_then(|v| v.trim().parse::<i64>().ok());
        let due = match last {
            None => now - first >= REBOOT_AFTER,
            Some(t) => now - t >= REBOOT_EVERY,
        };
        if !due {
            return true;
        }
        let message = format!(
            "ℹ️ The Pi has waited {} for a reboot (new kernel or firmware installed). Reboot by hand during the day with a person at the disk, then check that {mount} is mounted again.",
            span(now - first)
        );
        if (self.send)(&message) {
            self.set_state("reboot-notice", &format!("{now}\n"));
            true
        } else {
            false
        }
    }

    /// The hourly check or the message after a start; the exit status.
    #[must_use]
    pub fn disk_check(&self, boot: bool) -> i32 {
        let _ = crate::fsutil::create_private_dir(&self.at(STATE));
        let mut lock = self.lock("offsite-disk-check").ok().flatten();
        if lock.is_none() && boot {
            let mut waited = 0;
            while lock.is_none() && waited < BOOT_WAIT {
                (self.sleep)(Duration::from_secs(5));
                waited += 5;
                lock = self.lock("offsite-disk-check").ok().flatten();
            }
        }
        if lock.is_none() {
            if boot {
                self.set_state("boot-pending", &self.boot_message());
            }
            (self.say)("offsite-disk-check: another run is still active; this start does nothing.");
            return EXIT_BUSY;
        }
        if boot {
            let message = self.boot_message();
            if (self.send)(&message) {
                self.clear_state("boot-pending");
                return 0;
            }
            self.set_state("boot-pending", &message);
            (self.say)("offsite-disk-check: the report could not be delivered.");
            return EXIT_UNDELIVERED;
        }
        let now = (self.clock)();
        let mut exit = 0;
        let mut undelivered = !self.pending_boot();
        let present = self.disk_present();
        self.step(&match &present {
            Ok(()) => "backup disk is present; SMART and Btrfs counters follow".to_owned(),
            Err(reason) => format!("backup disk is missing: {reason}"),
        });
        if let Err(reason) = &present {
            exit = 1;
            undelivered |= !self.check_missing(reason, now);
        } else {
            undelivered |= !self.disk_back(now);
            undelivered |= !self.smart_check(now);
            undelivered |= !self.btrfs_check();
        }
        self.step("checks done");
        self.write_dump(present.is_ok());
        undelivered |= !self.reboot_notice(now);
        if undelivered {
            (self.say)("offsite-disk-check: a report could not be delivered.");
            exit = EXIT_UNDELIVERED;
        }
        exit
    }
}

#[cfg(test)]
mod tests;
