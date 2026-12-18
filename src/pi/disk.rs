//! `axiom offsite-pi disk-check [--boot]`: hourly watch over the backup disk
//! (present, SMART, Btrfs counters) and the message after a restart.

use super::{EXIT_BUSY, EXIT_UNDELIVERED, Pi};
use std::time::Duration;

const STATE: &str = "var/lib/offsite-disk-check";
const BOOT_WAIT: u64 = 180;
const BOOT_TRIES: u32 = 10;
const BOOT_TRY_PAUSE: u64 = 60;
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

    /// The message after a start (the hourly watch lives in the monitor, V-085).
    /// A network that is not up yet is waited for a few minutes.
    #[must_use]
    pub fn disk_check(&self, boot: bool) -> i32 {
        if !boot {
            (self.say)(
                "offsite-disk-check: the watch over the backup disk runs inside the monitor now (axiom monitor run).",
            );
            return 2;
        }
        let _ = crate::fsutil::create_private_dir(&self.at(STATE));
        let mut lock = self.lock("offsite-disk-check").ok().flatten();
        let mut waited = 0;
        while lock.is_none() && waited < BOOT_WAIT {
            (self.sleep)(Duration::from_secs(5));
            waited += 5;
            lock = self.lock("offsite-disk-check").ok().flatten();
        }
        if lock.is_none() {
            (self.say)("offsite-disk-check: another run is still active; this start does nothing.");
            return EXIT_BUSY;
        }
        let message = self.boot_message();
        for attempt in 0..BOOT_TRIES {
            if attempt > 0 {
                (self.sleep)(Duration::from_secs(BOOT_TRY_PAUSE));
            }
            if (self.send)(&message) {
                return 0;
            }
        }
        (self.say)("offsite-disk-check: the report could not be delivered.");
        EXIT_UNDELIVERED
    }
}

#[cfg(test)]
mod tests;
