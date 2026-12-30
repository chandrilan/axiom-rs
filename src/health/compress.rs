//! V-657: the Btrfs of the system shall be mounted with `compress=zstd`.
//! Compressed data lies in pieces of at most 128 KiB, so a block overwritten
//! in part cannot hold much. Reads only.

use super::{Run, Severity};
use crate::exec::Command;
use std::time::Duration;

const KEY: &str = "fs:compress";

/// Any level counts, also `compress-force`.
fn zstd(options: &str) -> bool {
    options.split(',').any(|option| {
        ["compress=zstd", "compress-force=zstd"]
            .iter()
            .any(|wanted| {
                option
                    .strip_prefix(wanted)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
            })
    })
}

pub(super) fn run(run: &mut Run) {
    let args = ["-n", "-o", "FSTYPE,OPTIONS", "-M", "/"];
    let command = Command::new("findmnt", &args, Duration::from_secs(15));
    let Ok(output) = run.env.runner.run(&command) else {
        return;
    };
    let mut words = output.stdout.split_whitespace();
    let (Some(kind), Some(options)) = (words.next(), words.next()) else {
        return;
    };
    if !output.success() {
        return;
    }
    run.domain_ran("fs");
    if kind == "btrfs" && !zstd(options) {
        run.report(
            KEY,
            Severity::Warning,
            "The system is on Btrfs without compression. Add compress=zstd:1 to the options of / and its other subvolumes in /etc/fstab, then: sudo mount -o remount,compress=zstd:1 /",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::zstd;

    #[test]
    fn every_level_of_zstd_counts_and_nothing_else() {
        assert!(zstd("rw,noatime,compress=zstd:1,subvol=/@"));
        assert!(zstd("rw,compress-force=zstd"));
        assert!(!zstd("rw,compress=lzo"));
        assert!(!zstd("rw,relatime"));
    }
}
