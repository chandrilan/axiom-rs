//! Checks of mounts and free space before a job writes to a disk.
//!
//! Every failure is a plain message (the Bash `die` text); the caller
//! decides what the failure means for its job.

use crate::exec::{Command, Runner};
use std::path::Path;
use std::time::Duration;

/// Time limit of every probe (`STORAGE_PROBE_SECONDS`).
pub const PROBE_LIMIT: Duration = Duration::from_secs(30);

/// The fill level in percent at which the monitor alerts, and which the
/// forecast announces ahead (V-580), by the name of the disk in the history.
#[must_use]
pub fn fill_limit(name: &str) -> u8 {
    match name {
        "root" | "raid" => 90,
        _ => 92,
    }
}

/// `df -P` use of a disk in percent; `None` if it cannot be read.
#[must_use]
pub fn disk_use(runner: &dyn Runner, mount: &Path) -> Option<u32> {
    let command = Command::new(
        "df",
        &["-P", "--", &mount.display().to_string()],
        Duration::from_secs(30),
    );
    let out = runner.run(&command).ok()?;
    if !out.success() {
        return None;
    }
    let field = out.stdout.lines().nth(1)?.split_whitespace().nth(4)?;
    let digits = field.trim_end_matches('%');
    if digits.is_empty() || digits.len() > 3 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Whether the disk is too full (or unreadable) for a new archive, and why.
/// The use is `None` when it could not be read (fail closed).
#[must_use]
pub fn disk_full(runner: &dyn Runner, mount: &Path, limit: u32) -> Option<(Option<u32>, String)> {
    let shown = mount.display();
    match disk_use(runner, mount) {
        None => Some((None, format!("the use of {shown} cannot be read"))),
        Some(used) if used >= limit => Some((
            Some(used),
            format!("{shown} is {used}% full (limit {limit}%)"),
        )),
        Some(_) => None,
    }
}

/// `path` must be a mount point that answers in time.
///
/// # Errors
/// The message to log if it is not mounted, does not answer, or the
/// `mountpoint` program is missing.
pub fn require_mountpoint(runner: &dyn Runner, path: &Path) -> Result<(), String> {
    let shown = path.display().to_string();
    let command = Command::new("mountpoint", &["-q", "--", &shown], PROBE_LIMIT);
    match runner.run(&command) {
        Ok(out) if out.success() => Ok(()),
        _ => Err(format!(
            "Required filesystem is not mounted or does not respond within {}s: {shown}.",
            PROBE_LIMIT.as_secs()
        )),
    }
}

/// The filesystem of `path` must have at least `minimum_kib` KiB and (where
/// it counts inodes at all) `minimum_inodes` inodes free.
///
/// # Errors
/// The message to log if the numbers cannot be read or are too small.
pub fn require_available_space(
    runner: &dyn Runner,
    path: &Path,
    minimum_kib: u64,
    minimum_inodes: u64,
) -> Result<(), String> {
    let shown = path.display().to_string();
    let seconds = PROBE_LIMIT.as_secs();
    let column = |flag: &str, index: usize| -> Option<Option<String>> {
        let command = Command::new("df", &[flag, "--", &shown], PROBE_LIMIT);
        let out = runner
            .run(&command)
            .ok()
            .filter(super::exec::Output::success)?;
        Some(
            out.stdout
                .lines()
                .nth(1)
                .and_then(|line| line.split_whitespace().nth(index))
                .map(str::to_owned),
        )
    };
    let Some(available) = column("-Pk", 3) else {
        return Err(format!(
            "Cannot inspect free space for {shown} (no answer within {seconds}s or an error)."
        ));
    };
    let Some(total_inodes) = column("-Pi", 1) else {
        return Err(format!(
            "Cannot inspect inodes for {shown} (no answer within {seconds}s or an error)."
        ));
    };
    let Some(free_inodes) = column("-Pi", 3) else {
        return Err(format!(
            "Cannot inspect free inodes for {shown} (no answer within {seconds}s or an error)."
        ));
    };
    let number = |text: &Option<String>| text.as_deref().and_then(|t| t.parse::<u64>().ok());
    let Some(available) = number(&available) else {
        return Err(format!("Cannot determine free space for {shown}."));
    };
    if available < minimum_kib {
        return Err(format!(
            "Insufficient free space on {shown} (need at least {minimum_kib} KiB; have {available} KiB)."
        ));
    }
    // File systems without a fixed inode table (Btrfs) report 0 inodes in
    // total: there is nothing to run out of.
    if total_inodes.as_deref() == Some("0") {
        return Ok(());
    }
    let Some(free) = number(&free_inodes) else {
        return Err(format!("Cannot determine free inodes for {shown}."));
    };
    if free < minimum_inodes {
        return Err(format!(
            "Insufficient free inodes on {shown} (need at least {minimum_inodes}; have {free})."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::{Output, RoutedRunner};
    use crate::testing::fixture;

    const MOUNT: &str = "/mnt/data-backup";

    /// What `df` prints for the backup disk alone: the header and the
    /// row of `MOUNT` from the recorded multi-path output.
    fn single(name: &str, scale: u64) -> String {
        let text = fixture(name);
        let mut lines = text.lines();
        let header = lines.next().unwrap_or_default().to_owned();
        let row = lines.find(|l| l.ends_with(MOUNT)).unwrap();
        let mut cells: Vec<String> = row.split_whitespace().map(str::to_owned).collect();
        for cell in &mut cells[1..4] {
            *cell = (cell.parse::<u64>().unwrap() / scale).to_string();
        }
        format!("{header}\n{}\n", cells.join(" "))
    }

    fn runner() -> RoutedRunner {
        let r = RoutedRunner::new();
        r.route(
            &format!("df -Pk -- {MOUNT}"),
            Output::exited(0, &single("df", 1024), ""),
        );
        r.route(
            &format!("df -Pi -- {MOUNT}"),
            Output::exited(0, &single("dfi", 1), ""),
        );
        r
    }

    #[test]
    fn a_mounted_path_passes_and_others_fail_with_the_documented_text() {
        let r = RoutedRunner::new();
        r.route(
            &format!("mountpoint -q -- {MOUNT}"),
            Output::exited(0, "", ""),
        );
        assert_eq!(require_mountpoint(&r, Path::new(MOUNT)), Ok(()));
        r.route(
            &format!("mountpoint -q -- {MOUNT}"),
            Output::exited(32, "", ""),
        );
        assert_eq!(
            require_mountpoint(&r, Path::new(MOUNT)).unwrap_err(),
            format!("Required filesystem is not mounted or does not respond within 30s: {MOUNT}.")
        );
        assert!(require_mountpoint(&RoutedRunner::new(), Path::new(MOUNT)).is_err());
    }

    #[test]
    fn free_space_and_inodes_are_compared_with_the_minimum() {
        let r = runner();
        // the fixture has 64024907776 B = ... the backup disk has 2704203804672 B free
        let free_kib = 2_704_203_804_672 / 1024;
        assert_eq!(
            require_available_space(&r, Path::new(MOUNT), free_kib, 244_099_027),
            Ok(())
        );
        assert_eq!(
            require_available_space(&r, Path::new(MOUNT), free_kib + 1, 1).unwrap_err(),
            format!(
                "Insufficient free space on {MOUNT} (need at least {} KiB; have {free_kib} KiB).",
                free_kib + 1
            )
        );
        assert_eq!(
            require_available_space(&r, Path::new(MOUNT), 1, 244_099_028).unwrap_err(),
            format!(
                "Insufficient free inodes on {MOUNT} (need at least 244099028; have 244099027)."
            )
        );
    }

    #[test]
    fn broken_probes_are_reported_as_such() {
        let r = RoutedRunner::new();
        assert_eq!(
            require_available_space(&r, Path::new(MOUNT), 1, 1).unwrap_err(),
            format!("Cannot inspect free space for {MOUNT} (no answer within 30s or an error).")
        );
        let r = RoutedRunner::new();
        r.route(
            &format!("df -Pk -- {MOUNT}"),
            Output::exited(
                0,
                "Filesystem 1K-blocks Used Available\n/dev/x 1 1 many /m\n",
                "",
            ),
        );
        r.route(
            &format!("df -Pi -- {MOUNT}"),
            Output::exited(0, "h\nx 1 1 1\n", ""),
        );
        assert_eq!(
            require_available_space(&r, Path::new(MOUNT), 1, 1).unwrap_err(),
            format!("Cannot determine free space for {MOUNT}.")
        );
    }

    #[test]
    fn a_filesystem_without_inode_accounting_skips_the_inode_check() {
        let r = RoutedRunner::new();
        r.route(
            &format!("df -Pk -- {MOUNT}"),
            Output::exited(0, "h\n/dev/x 100 1 99 1% /m\n", ""),
        );
        r.route(
            &format!("df -Pi -- {MOUNT}"),
            Output::exited(0, "h\n/dev/x 0 0 0 - /m\n", ""),
        );
        assert_eq!(
            require_available_space(&r, Path::new(MOUNT), 99, 1_000_000),
            Ok(())
        );
    }
}
