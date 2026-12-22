//! The backup disk of a storage node (V-085): SMART health and counters,
//! the Btrfs error counters, and the state dump the report after a restart
//! reads. What the hourly `disk-check` job did alone, the monitor does now
//! with its own threshold, reminder and recovery logic.

use super::Ctx;
use super::system::succeeded_text;
use crate::exec::Command;
use crate::monitor::CheckResult;
use crate::monitor::state::state_file;
use crate::smartctl::Verdict;
use std::fmt::Write as _;
use std::time::Duration;

/// SMART is read once a day (a little less, so the hourly run never skips it).
const SMART_EVERY: i64 = 82_800;
const DUMP_LINES: usize = 15;
const FILE: &str = "pi-disk";
const COUNTERS: [(&str, &str); 5] = [
    ("5", "reallocated sectors"),
    ("187", "reported uncorrectable errors"),
    ("197", "pending sectors"),
    ("198", "offline uncorrectable sectors"),
    ("199", "UDMA CRC errors (cable or adapter)"),
];

/// What the last SMART reading and the accepted values were.
#[derive(Default)]
struct Kept {
    checked_at: Option<i64>,
    health: Option<String>,
    /// Since when SMART gives no answer (V-238).
    unreadable: Option<i64>,
    format: Option<String>,
    /// Current readings: counter id, value.
    now: Vec<(String, u64)>,
    /// Accepted values: counter id (`btrfs` for the Btrfs sum), value.
    accepted: Vec<(String, u64)>,
    btrfs: Option<u64>,
    btrfs_format: Option<String>,
}

impl Kept {
    fn load(ctx: &Ctx) -> Self {
        let path = state_file(&ctx.paths, FILE);
        let mut kept = Self {
            checked_at: crate::kv::epoch(&path, "checked_at"),
            health: crate::kv::value(&path, "health").filter(|v| !v.is_empty()),
            // Before V-238 the file held only a "1".
            unreadable: crate::kv::epoch(&path, "unreadable")
                .map(|at| if at > 1 { at } else { ctx.now }),
            format: crate::kv::value(&path, "format").filter(|v| !v.is_empty()),
            btrfs: crate::kv::value(&path, "btrfs").and_then(|v| v.parse().ok()),
            btrfs_format: crate::kv::value(&path, "btrfs-format").filter(|v| !v.is_empty()),
            ..Self::default()
        };
        for (id, _) in COUNTERS {
            if let Some(v) = crate::kv::value(&path, &format!("c{id}")).and_then(|v| v.parse().ok())
            {
                kept.now.push((id.to_owned(), v));
            }
            if let Some(v) = crate::kv::value(&path, &format!("a{id}")).and_then(|v| v.parse().ok())
            {
                kept.accepted.push((id.to_owned(), v));
            }
        }
        if let Some(v) = crate::kv::value(&path, "abtrfs").and_then(|v| v.parse().ok()) {
            kept.accepted.push(("btrfs".to_owned(), v));
        }
        kept
    }

    fn store(&self, ctx: &Ctx) {
        let mut text = String::new();
        let mut put = |key: &str, value: &str| {
            let _ = writeln!(text, "{key}={value}");
        };
        if let Some(at) = self.checked_at {
            put("checked_at", &at.to_string());
        }
        if let Some(h) = &self.health {
            put("health", h);
        }
        if let Some(since) = self.unreadable {
            put("unreadable", &since.to_string());
        }
        if let Some(f) = &self.format {
            put("format", f);
        }
        if let Some(f) = &self.btrfs_format {
            put("btrfs-format", f);
        }
        if let Some(b) = self.btrfs {
            put("btrfs", &b.to_string());
        }
        for (id, v) in &self.now {
            put(&format!("c{id}"), &v.to_string());
        }
        for (id, v) in &self.accepted {
            put(&format!("a{id}"), &v.to_string());
        }
        let _ = crate::fsutil::write_atomic(&state_file(&ctx.paths, FILE), text.as_bytes(), 0o600);
    }

    fn accepted(&self, id: &str) -> Option<u64> {
        self.accepted.iter().find(|(k, _)| k == id).map(|(_, v)| *v)
    }

    /// The first reading is accepted as it is.
    fn accept_new(&mut self) {
        for (id, v) in self.now.clone() {
            if self.accepted(&id).is_none() {
                self.accepted.push((id, v));
            }
        }
        if let Some(b) = self.btrfs
            && self.accepted("btrfs").is_none()
        {
            self.accepted.push(("btrfs".to_owned(), b));
        }
    }
}

pub(super) fn disk(ctx: &Ctx) -> Vec<CheckResult> {
    let mount = ctx.paths.root().join(
        ctx.options
            .storage_mount
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new(crate::pi::MOUNT))
            .to_string_lossy()
            .trim_start_matches('/'),
    );
    let arg = mount.to_string_lossy().into_owned();
    let mounted = succeeded_text(ctx, "mountpoint", &["-q", &arg], 10).is_some();
    write_dump(ctx, mounted);
    if !mounted {
        // The mount check of the storage job reports the missing disk.
        return Vec::new();
    }
    let mut kept = Kept::load(ctx);
    if kept
        .checked_at
        .is_none_or(|at| ctx.now - at >= SMART_EVERY || at > ctx.now)
    {
        read_smart(ctx, &arg, &mut kept);
        read_btrfs(ctx, &arg, &mut kept);
        kept.checked_at = Some(ctx.now);
        kept.accept_new();
        kept.store(ctx);
    }
    results(&kept)
}

fn read_smart(ctx: &Ctx, mount: &str, kept: &mut Kept) {
    let device = succeeded_text(ctx, "findmnt", &["-no", "SOURCE", "--", mount], 30)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .and_then(|source| {
            succeeded_text(ctx, "lsblk", &["-no", "PKNAME", &source], 30)
                .map(|p| format!("/dev/{}", p.trim()))
        });
    // The exit status is a verdict on the disk, not on the call (V-238).
    let answer = device.as_deref().and_then(|d| {
        let command = Command::new(
            "smartctl",
            &["-j", "-H", "-A", "-d", "sat", d],
            Duration::from_mins(1),
        );
        let out = ctx.runner.run(&command).ok()?;
        out.code().map(|code| (code, out.stdout))
    });
    let verdict = answer
        .as_ref()
        .and_then(|(code, _)| crate::smartctl::verdict(*code));
    let failing = match verdict {
        Some(Verdict::Failing) => Some("FAILED"),
        Some(Verdict::Prefail) => Some("PREFAIL (an attribute is at or below its threshold)"),
        _ => None,
    };
    let since = kept.unreadable.unwrap_or(ctx.now);
    kept.format = None;
    kept.unreadable = None;
    let text = answer
        .map(|(_, text)| text)
        .filter(|text| !text.trim().is_empty());
    match text.as_deref().map(crate::pi::disk::parse_smart) {
        None => kept.unreadable = Some(since),
        Some(Err(reason)) => kept.format = Some(reason),
        Some(Ok((None, counters))) if counters.is_empty() => kept.unreadable = Some(since),
        Some(Ok((health, counters))) => {
            kept.health = health;
            kept.now = counters;
        }
    }
    if let Some(word) = failing {
        kept.health = Some(word.to_owned());
    }
}

fn read_btrfs(ctx: &Ctx, mount: &str, kept: &mut Kept) {
    let checked = succeeded_text(
        ctx,
        "btrfs",
        &crate::pi::scrub::device_stats_args(mount),
        60,
    )
    .ok_or_else(|| "the command failed or printed nothing".to_owned())
    .and_then(|text| crate::pi::scrub::device_errors(&text));
    match checked {
        Ok(sum) => {
            kept.btrfs = Some(sum);
            kept.btrfs_format = None;
        }
        Err(reason) => kept.btrfs_format = Some(reason),
    }
}

fn results(kept: &Kept) -> Vec<CheckResult> {
    let mut out = Vec::new();
    out.push(match kept.health.as_deref() {
        Some(word) if word != "PASSED" && word != "OK" => CheckResult::fail_now(
            "pi:smart",
            &format!(
                "SMART health of the backup disk is \"{word}\"; plan a replacement, the disk holds the only offsite copy"
            ),
        ),
        _ => CheckResult::ok("pi:smart"),
    });
    // One reading that fails is no news; the second, a day later, is.
    out.push(match (kept.unreadable, kept.checked_at) {
        (Some(since), Some(at)) if at - since >= SMART_EVERY => CheckResult::fail(
            "pi:smart-read",
            "SMART of the backup disk cannot be read since a day or longer; the disk is NOT confirmed healthy (try 'smartctl -H -A -d sat' on it)",
        ),
        _ => CheckResult::ok("pi:smart-read"),
    });
    out.push(if let Some(reason) = &kept.format {
        CheckResult::fail(
            "pi:smart-format",
            &format!(
                "the smartctl output has an unknown format ({reason}); the disk is NOT confirmed healthy, update AXIOM or smartmontools"
            ),
        )
    } else {
        CheckResult::ok("pi:smart-format")
    });
    let rises: Vec<String> = kept
        .now
        .iter()
        .filter_map(|(id, value)| {
            let before = kept.accepted(id)?;
            let name = COUNTERS
                .iter()
                .find(|(c, _)| c == id)
                .map_or("", |(_, n)| *n);
            (*value > before).then(|| format!("{name} {before} -> {value}"))
        })
        .collect();
    out.push(if rises.is_empty() {
        CheckResult::ok("pi:smart-counters")
    } else {
        CheckResult::fail_now(
            "pi:smart-counters",
            &format!(
                "SMART counters of the backup disk rose: {}; check the disk and its cable (accept the new values with \"axiom storage accept\")",
                rises.join(", ")
            ),
        )
    });
    out.push(match (kept.btrfs, kept.accepted("btrfs"), &kept.btrfs_format) {
        (_, _, Some(reason)) => CheckResult::fail(
            "pi:btrfs",
            &format!(
                "the output of btrfs device stats has an unknown format ({reason}); the error counters are NOT checked, update AXIOM or btrfs-progs"
            ),
        ),
        (Some(sum), Some(before), None) if sum > before => CheckResult::fail_now(
            "pi:btrfs",
            &format!(
                "the Btrfs error counters of the backup disk rose from {before} to {sum} (accept the new value with \"axiom storage accept\")"
            ),
        ),
        _ => CheckResult::ok("pi:btrfs"),
    });
    out
}

/// The state before a restart, for the report after it: uptime, power, disk,
/// and the last kernel lines.
fn write_dump(ctx: &Ctx, mounted: bool) {
    let power = succeeded_text(ctx, "vcgencmd", &["get_throttled"], 15).unwrap_or_default();
    let uptime = succeeded_text(ctx, "uptime", &["-p"], 15).unwrap_or_default();
    let log = succeeded_text(ctx, "dmesg", &[], 30).unwrap_or_default();
    let body = format!(
        "dumped_at={}\nuptime={}\ndisk={}\npower={}\n{}\n",
        ctx.now,
        uptime.trim(),
        if mounted { "mounted" } else { "missing" },
        power.trim(),
        crate::exec::tail_lines(&log, DUMP_LINES)
    );
    let dir = ctx.paths.root().join("var/lib/offsite-disk-check");
    let _ = crate::fsutil::create_private_dir(&dir);
    let _ = crate::fsutil::write_atomic(&dir.join("last-dump"), body.as_bytes(), 0o600);
}

/// `axiom storage accept`: the readings of today are the accepted values.
pub(crate) fn accept(paths: &crate::paths::Paths) {
    let path = state_file(paths, FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let mut out = String::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.starts_with('a')
            && key != "abtrfs"
            && key.len() > 1
            && key[1..].bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        if key == "abtrfs" {
            continue;
        }
        let _ = writeln!(out, "{key}={value}");
        if let Some(id) = key
            .strip_prefix('c')
            .filter(|i| i.bytes().all(|b| b.is_ascii_digit()))
        {
            let _ = writeln!(out, "a{id}={value}");
        }
        if key == "btrfs" {
            let _ = writeln!(out, "abtrfs={value}");
        }
    }
    let _ = crate::fsutil::write_atomic(&path, out.as_bytes(), 0o600);
}
