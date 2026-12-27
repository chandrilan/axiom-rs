//! The filtered balance after the monthly scrub (V-456): Btrfs takes space in
//! chunks and does not give half empty ones back by itself.

use super::{EXIT_BUSY, Pi};
use crate::btrfs::{Usage, device_usage_args, members};
use crate::exec::{Command, stopped_reason};
use std::time::Duration;

const LIMIT: u64 = 86_400;
/// Data chunks filled below this many percent are rewritten.
const TIGHT_USAGE: u8 = 75;
const QUARTERLY_USAGE: u8 = 50;
const QUARTERS: [&str; 4] = ["01", "04", "07", "10"];

impl Pi<'_> {
    /// The scrub and, after a clean one, the balance; the exit status of the
    /// scrub.
    #[must_use]
    pub fn scrub_and_balance(&self, args: &[&str]) -> i32 {
        let code = self.scrub(args);
        if code == 0 && self.balance(args == ["--dry-run"]) == EXIT_BUSY {
            (self.say)("offsite-scrub: another run is active; no balance now.");
        }
        code
    }

    fn usage(&self, mount: &str) -> Option<Usage> {
        self.text("btrfs", &device_usage_args(mount), 60)
            .map(|t| Usage::parse(&t))
    }

    /// Balances when unallocated space is short, and in the first month of a
    /// quarter in any case. A message goes out only if it stays short.
    fn balance(&self, dry: bool) -> i32 {
        let Ok(Some(_lock)) = self.lock("offsite-scrub") else {
            return EXIT_BUSY;
        };
        let mount = self.mount().display().to_string();
        let Some(before) = self.usage(&mount) else {
            (self.say)(&format!(
                "offsite-scrub: the unallocated space of {mount} cannot be read; no balance."
            ));
            return 0;
        };
        let month = crate::timefmt::format_epoch((self.clock)(), &self.zone, "%m");
        let usage = if before.tight() {
            TIGHT_USAGE
        } else if QUARTERS.contains(&month.as_str()) {
            QUARTERLY_USAGE
        } else {
            return 0;
        };
        let filter = format!("-dusage={usage}");
        if dry {
            (self.say)(&format!(
                "A real run would now balance: btrfs balance start {filter} {mount} (unallocated: {})",
                before.unallocated_text()
            ));
            return 0;
        }
        // A missing disk would get new chunks on one disk only.
        let whole = members(self.runner, &mount)
            .is_ok_and(|devices| devices.iter().all(|d| d.path.is_some()));
        // Status 0: no balance runs or waits.
        if !whole || !self.ok("btrfs", &["balance", "status", &mount], 60) {
            (self.say)(&format!(
                "offsite-scrub: no balance of {mount}: a disk is missing or a balance is there already."
            ));
            return 0;
        }
        self.step(&format!("balance of data chunks below {usage}% started"));
        let mut command = Command::new(
            "ionice",
            &["-c3", "btrfs", "balance", "start", &filter, &mount],
            Duration::from_secs(LIMIT),
        );
        command.kill_after = Duration::from_mins(1);
        let failure = match self.runner.run(&command) {
            Ok(out) if stopped_reason(Duration::from_secs(LIMIT), &out).is_some() => {
                // The kernel balances on without the command.
                let _ = self.run("btrfs", &["balance", "cancel", &mount], 600);
                Some(format!("it exceeded {LIMIT}s and was stopped"))
            }
            Ok(out) if out.success() => None,
            Ok(out) => Some(format!("it ended with status {}", out.status_number())),
            Err(_) => Some("it could not be started".to_owned()),
        };
        self.step(failure.as_deref().map_or("balance finished", |f| f));
        let Some(after) = self.usage(&mount).filter(Usage::tight) else {
            return 0;
        };
        let failed = failure.map_or_else(String::new, |f| format!("\nBalance: failed, {f}"));
        let message = format!(
            "⚠️ Btrfs space is short on {mount}, also after a balance\nUnallocated: {}{failed}\nNext: delete data or add space; \"no space left\" can come although df shows free space",
            after.unallocated_text()
        );
        if !(self.send)(&message) {
            (self.say)("offsite-scrub: the report could not be delivered.");
        }
        (self.say)(&message);
        0
    }
}
