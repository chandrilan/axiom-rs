//! Every Btrfs of this machine (V-378): a member that dropped out, error
//! counters that rose, chunks that are no longer mirrored. It replaces the
//! daily look at the counters of the backup disk.

use super::Ctx;
use crate::btrfs::{self, FileSystem};
use crate::exec::{Command, Output};
use crate::monitor::CheckResult;
use crate::monitor::state::state_file;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

/// The accepted sum of the error counters per file system; `health accept`
/// removes it, and the next run takes what it then finds.
pub(crate) const ACCEPTED: &str = "btrfs-accepted";

fn read_accepted(ctx: &Ctx) -> BTreeMap<String, u64> {
    std::fs::read_to_string(state_file(&ctx.paths, ACCEPTED))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter_map(|(uuid, sum)| Some((uuid.to_owned(), sum.parse().ok()?)))
        .collect()
}

pub(super) fn btrfs(ctx: &Ctx) -> Vec<CheckResult> {
    let list = btrfs::file_systems(ctx.runner.as_ref(), ctx.options.btrfs_mounts.as_deref());
    let list = match list {
        Ok(list) => list,
        Err(reason) => {
            return vec![CheckResult::fail(
                "btrfs:list",
                &format!("the Btrfs file systems are NOT checked: {reason}"),
            )];
        }
    };
    let mut out = vec![CheckResult::ok("btrfs:list")];
    let mut accepted = read_accepted(ctx);
    let before = accepted.clone();
    for fs in &list {
        check(ctx, fs, &mut accepted, &mut out);
    }
    if accepted != before {
        let mut text = String::new();
        for (uuid, sum) in &accepted {
            let _ = writeln!(text, "{uuid}={sum}");
        }
        let _ =
            crate::fsutil::write_atomic(&state_file(&ctx.paths, ACCEPTED), text.as_bytes(), 0o600);
    }
    out
}

fn check(
    ctx: &Ctx,
    fs: &FileSystem,
    accepted: &mut BTreeMap<String, u64>,
    out: &mut Vec<CheckResult>,
) {
    let mount = &fs.mount;
    let key = |what: &str| format!("btrfs:{mount}:{what}");
    let devices = match btrfs::members(ctx.runner.as_ref(), mount) {
        Ok(devices) => devices,
        Err(reason) => {
            out.push(CheckResult::fail(
                &key("stats"),
                &format!("the devices of the Btrfs at {mount} are NOT checked: {reason}"),
            ));
            return;
        }
    };
    out.push(CheckResult::ok(&key("stats")));

    let gone = btrfs::gone(&ctx.paths, &fs.uuid, &devices);
    let returned = if gone.is_empty() {
        Vec::new()
    } else {
        btrfs::returned(ctx.runner.as_ref(), &ctx.paths, &fs.uuid, &devices)
    };
    out.push(if gone.is_empty() {
        CheckResult::ok(&key("device"))
    } else {
        let ids: Vec<String> = gone.iter().map(ToString::to_string).collect();
        let back = if returned.is_empty() {
            "check the disk, its cable and power".to_owned()
        } else {
            format!(
                "it is back as {}, but Btrfs does not take it up while mounted: unmount and mount again, or restart",
                returned.join(", ")
            )
        };
        CheckResult::fail_now(
            &key("device"),
            &format!(
                "the Btrfs at {mount} lost device {} of {}; {back}",
                ids.join(", "),
                devices.len()
            ),
        )
    });

    let raw = btrfs::raw_members(&ctx.paths, &devices);
    out.push(if raw.is_empty() {
        CheckResult::ok(&key("multipath"))
    } else {
        CheckResult::fail(
            &key("multipath"),
            &format!(
                "the Btrfs at {mount} uses {} directly and not through dm-multipath, although /etc/multipath.conf is there: a short dropout would not be bridged (see \"multipath -ll\"; a mount after the mappings exist corrects it)",
                raw.join(", ")
            ),
        )
    });

    out.push(match crate::superblocks::found(&ctx.paths, &fs.uuid) {
        None => CheckResult::ok(&key("superblocks")),
        Some(finding) => CheckResult::fail_now(
            &key("superblocks"),
            &format!(
                "before the Btrfs at {mount} was mounted, {finding}: files saved just before the last power cut or crash may be missing or old; check them, or get them from the backup"
            ),
        ),
    });

    out.extend(space(ctx, mount, &key("space")));

    let sum: u64 = devices.iter().map(|d| d.errors).sum();
    let known = accepted.get(&fs.uuid).copied();
    // Counters that were reset lower the accepted value, too.
    if known.is_none_or(|known| sum < known) {
        accepted.insert(fs.uuid.clone(), sum);
    }
    out.push(match known {
        Some(known) if sum > known => CheckResult::fail_now(
            &key("errors"),
            &format!(
                "the error counters of the Btrfs at {mount} rose from {known} to {sum} (see \"btrfs device stats {mount}\"; accept the new value with \"axiom health accept\")"
            ),
        ),
        _ => CheckResult::ok(&key("errors")),
    });

    // One device has no second copy to lose.
    let mut single = Vec::new();
    if devices.len() > 1 {
        for kind in ["data", "metadata", "system"] {
            for profile in btrfs::profiles(&ctx.paths, &fs.uuid, kind) {
                if !btrfs::mirrored(&profile) {
                    single.push(format!("{kind} {profile}"));
                }
            }
        }
    }
    out.push(if single.is_empty() {
        CheckResult::ok(&key("profile"))
    } else {
        CheckResult::fail_now(
            &key("profile"),
            &format!(
                "parts of the Btrfs at {mount} are not mirrored ({}); once all devices are back: btrfs balance start -dconvert=raid1,soft -mconvert=raid1,soft {mount}",
                single.join(", ")
            ),
        )
    });
}

/// The monthly scrub balances a tight file system and reports what stays
/// tight; only what outlasts that is an alert here (V-456). One that can make
/// no new chunk is an alert at once (V-467).
const SPACE_QUIET: i64 = 32 * 86_400;

/// `None` while `btrfs` does not tell; the check `stats` covers a broken one.
fn space(ctx: &Ctx, mount: &str, key: &str) -> Option<CheckResult> {
    let command = Command::new(
        "btrfs",
        &btrfs::device_usage_args(mount),
        Duration::from_mins(1),
    );
    let out = ctx.runner.run(&command).ok().filter(Output::success)?;
    let usage = btrfs::Usage::parse(&out.stdout);
    Some(if usage.exhausted() {
        CheckResult::fail_now(
            key,
            &format!(
                "the Btrfs at {mount} can make no new chunk ({}), writes can fail; AXIOM balances it within ten minutes (by hand: axiom storage balance); if it stays, delete data or add space",
                usage.unallocated_text()
            ),
        )
    } else if usage.tight() {
        CheckResult::fail(
            key,
            &format!(
                "the Btrfs at {mount} has little unallocated space ({}); the monthly scrub balances it, by hand: btrfs balance start -dusage=75 {mount}; if it stays, delete data or add space",
                usage.unallocated_text()
            ),
        )
        .quiet_for(SPACE_QUIET)
    } else {
        CheckResult::ok(key)
    })
}
