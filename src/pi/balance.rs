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
/// The steps when no new chunk can be made (V-474): empty chunks first, which
/// needs no free space, then ever fuller ones with the room that gave.
const STEPS: [u8; 4] = [0, 10, 25, 50];
/// A balance that could not help is tried again after this.
const RETRY_AFTER: i64 = 86_400;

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
    pub(super) fn balance(&self, dry: bool) -> i32 {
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
        if !self.may_balance(&mount) {
            return 0;
        }
        self.step(&format!("balance of data chunks below {usage}% started"));
        let failure = self.run_balance(&filter, &mount);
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

    /// A missing disk would get new chunks on one disk only; a second balance
    /// beside one that runs or waits is none.
    fn may_balance(&self, mount: &str) -> bool {
        let whole = members(self.runner, mount)
            .is_ok_and(|devices| devices.iter().all(|d| d.path.is_some()));
        // Status 0: no balance runs or waits.
        let may = whole && self.ok("btrfs", &["balance", "status", mount], 60);
        if !may {
            (self.say)(&format!(
                "offsite-scrub: no balance of {mount}: a disk is missing or a balance is there already."
            ));
        }
        may
    }

    /// One balance; why it failed, if it did. Block groups with an active swap
    /// file are passed over by the kernel.
    fn run_balance(&self, filter: &str, mount: &str) -> Option<String> {
        let mut command = Command::new(
            "ionice",
            &["-c3", "btrfs", "balance", "start", filter, mount],
            Duration::from_secs(LIMIT),
        );
        command.kill_after = Duration::from_mins(1);
        match self.runner.run(&command) {
            Ok(out) if stopped_reason(Duration::from_secs(LIMIT), &out).is_some() => {
                // The kernel balances on without the command.
                let _ = self.run("btrfs", &["balance", "cancel", mount], 600);
                Some(format!("it exceeded {LIMIT}s and was stopped"))
            }
            Ok(out) if out.success() => None,
            Ok(out) => Some(format!("it ended with status {}", out.status_number())),
            Err(_) => Some("it could not be started".to_owned()),
        }
    }

    /// Balances at once when Btrfs can make no new chunk (V-474), and says
    /// what that freed or that data has to go.
    pub fn balance_exhausted(&self, dry: bool) {
        let mount = self.mount().display().to_string();
        // What cannot be read is the monitor's to report.
        let Some(before) = self.usage(&mount) else {
            return;
        };
        let slug = mount.trim_matches('/').replace('/', "-");
        let tried = self
            .at("var/lib/offsite-scrub")
            .join(format!("balance-tried-{slug}"));
        if !before.exhausted() {
            let _ = std::fs::remove_file(&tried);
            return;
        }
        let now = (self.clock)();
        let last = std::fs::read_to_string(&tried)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok());
        if last.is_some_and(|t| t <= now && now - t < RETRY_AFTER) {
            return;
        }
        let Ok(Some(_lock)) = self.lock("offsite-scrub") else {
            return;
        };
        if dry {
            (self.say)(&format!(
                "A real run would now balance {mount} in steps (unallocated: {})",
                before.unallocated_text()
            ));
            return;
        }
        if !self.may_balance(&mount) {
            return;
        }
        let (mut after, mut failure) = (before.clone(), None);
        for usage in STEPS {
            self.step(&format!(
                "balance of data chunks below {usage}% of {mount} started"
            ));
            failure = self.run_balance(&format!("-dusage={usage}"), &mount);
            self.step(failure.as_deref().map_or("balance finished", |f| f));
            let Some(read) = self.usage(&mount) else {
                break;
            };
            after = read;
            if !after.tight() {
                break;
            }
        }
        let total = |u: &Usage| u.disks.iter().map(|d| d.unallocated).sum::<u64>();
        let freed = crate::pi::iec(total(&after).saturating_sub(total(&before)));
        let message = if after.exhausted() {
            let folder = tried.parent().map(std::fs::create_dir_all);
            if !matches!(folder, Some(Ok(())))
                || std::fs::write(&tried, format!("{now}\n")).is_err()
            {
                (self.say)("offsite-scrub: the try cannot be noted; it comes again soon.");
            }
            let failed = failure.map_or_else(String::new, |f| format!("\nBalance: failed, {f}"));
            format!(
                "⚠️ Btrfs can make no new chunk on {mount}, also after a balance\nFreed: {freed}\nUnallocated: {}{failed}\nNext: delete data or add space; writes can fail",
                after.unallocated_text()
            )
        } else {
            format!(
                "🟢 Btrfs balanced on {mount}: it can make new chunks again\nFreed: {freed}\nUnallocated: {}",
                after.unallocated_text()
            )
        };
        if !(self.send)(&message) {
            (self.say)("offsite-scrub: the report could not be delivered.");
        }
        (self.say)(&message);
    }
}
