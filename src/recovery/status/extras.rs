//! The parts of `axiom status` for the second copy and for what runs now
//! (V-088, V-118). Everything is read from files and locks; a missing piece
//! is shown as missing, never as an error.

use crate::lock::Locks;
use crate::paths::Paths;
use std::fs;
use std::io::Write;

/// A lock that is held and the words for it.
const SERVER_LOCKS: &[(&str, &str)] = &[
    ("nightly", "nightly run"),
    (
        "maintenance",
        "a changing run (backup, updates, reboot or setup)",
    ),
    (
        "aio-borg",
        "Borg repository in use (backup, AIO backup, updates or check)",
    ),
    (
        "offsite-session",
        "offsite session (the Pi fetches the backup)",
    ),
    ("monitor", "monitor run"),
];

/// The locks of the jobs on the Pi (`/run`).
const PI_LOCKS: &[(&str, &str)] = &[
    ("offsite-pull", "pull of the backup"),
    ("offsite-scrub", "Btrfs scrub"),
    ("offsite-disk-check", "check of the backup disk"),
];

fn is_held_in(dir: &std::path::Path, name: &str) -> bool {
    Locks::open(dir.to_path_buf()).is_ok_and(|locks| locks.is_held(name))
}

/// The words for a held lock with how long it has been running, if known.
fn with_age(dir: &std::path::Path, name: &str, what: &str, now: i64) -> String {
    let locks = Locks::open(dir.to_path_buf()).ok();
    // V-501: the command itself, where the holder noted it.
    let what = match locks.as_ref().and_then(|l| l.noted(name, "job")) {
        Some(job) => format!("\"{job}\": {what}"),
        None => what.to_owned(),
    };
    let started = locks.and_then(|locks| locks.started(name));
    match started {
        Some(at) => format!(
            "{what} (running for {})",
            crate::timefmt::duration(now - at)
        ),
        None => what,
    }
}

/// "running now: …" on this machine; "nothing" if no lock is held.
pub fn running(paths: &Paths, now: i64, out: &mut dyn Write) {
    let mut found: Vec<String> = Vec::new();
    let dir = paths.lock_dir();
    for (name, what) in SERVER_LOCKS {
        if is_held_in(&dir, name) {
            found.push(with_age(&dir, name, what, now));
        }
    }
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut jobs: Vec<String> = entries
            .filter_map(std::result::Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".lock")
                    .filter(|n| n.starts_with("job-"))
                    .map(str::to_owned)
            })
            .filter(|n| is_held_in(&dir, n))
            .collect();
        jobs.sort();
        found.extend(
            jobs.iter()
                .map(|n| with_age(&dir, n, &format!("job {}", &n["job-".len()..]), now)),
        );
    }
    let run = paths.root().join("run");
    for (name, what) in PI_LOCKS {
        if is_held_in(&run, name) {
            found.push(with_age(&run, name, what, now));
        }
    }
    if found.is_empty() {
        let _ = writeln!(out, "running now: nothing");
    } else {
        let _ = writeln!(out, "running now: {}", found.join("; "));
    }
}

fn ago(now: i64, then: i64) -> String {
    let seconds = (now - then).max(0);
    match seconds {
        0..=119 => format!("{seconds} s ago"),
        120..=7199 => format!("{} min ago", seconds / 60),
        7200..=172_799 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}

fn epoch(value: Option<String>) -> Option<i64> {
    value.and_then(|v| v.parse().ok())
}

/// The second copy as the server sees it: the last pull it served.
pub fn offsite_server(paths: &Paths, now: i64, overdue: Option<i64>, out: &mut dyn Write) {
    match epoch(crate::kv::value(&paths.offsite_pull_file(), "served_at")) {
        Some(at) => {
            let late = overdue.is_some_and(|limit| now - at > limit);
            let _ = writeln!(
                out,
                "offsite: last pull served {}{}",
                ago(now, at),
                if late { " (OVERDUE)" } else { "" }
            );
        }
        None => {
            let _ = writeln!(out, "offsite: no pull served yet");
        }
    }
}

/// The result of the last offsite session (V-118), one line.
pub fn offsite_session(paths: &Paths, now: i64, out: &mut dyn Write) {
    let file = paths.state_dir().join("last-offsite-session");
    let (Some(status), Some(at)) = (
        crate::kv::value(&file, "status"),
        epoch(crate::kv::value(&file, "finished_at")),
    ) else {
        return;
    };
    let took = epoch(crate::kv::value(&file, "seconds")).map_or(String::new(), |s| {
        format!(", took {}", crate::timefmt::duration(s))
    });
    let note = crate::kv::value(&file, "note")
        .filter(|n| !n.is_empty())
        .map_or(String::new(), |n| format!(" ({n})"));
    let _ = writeln!(
        out,
        "offsite-session: {status}, {}{took}{note}",
        ago(now, at)
    );
}

/// The version of the Pi next to this server's, with a hint if they differ.
pub fn pi_version(paths: &Paths, now: i64, out: &mut dyn Write) {
    match crate::offsite::pi_version(paths) {
        Some((version, seen)) => {
            let _ = writeln!(out, "pi-version: {version}, reported {}", ago(now, seen));
            if let Some(note) = crate::offsite::pi_version_note(paths) {
                let _ = writeln!(out, "  {note}");
            }
        }
        None => {
            let _ = writeln!(out, "pi-version: not reported yet");
        }
    }
}

/// What a due restart needs (V-778). The kernel and the USB disks stay on
/// during a soft one. `/run` stays too, so the marker has to go by hand.
fn restart(paths: &Paths) -> &'static str {
    const WAIT: &str = "can wait until someone is on site";
    let packages =
        fs::read_to_string(paths.root().join("run/reboot-required.pkgs")).unwrap_or_default();
    let mut packages = packages.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(first) = packages.next() else {
        return WAIT;
    };
    let below = |name: &str| {
        [
            "linux-",
            "raspi-firmware",
            "raspberrypi-",
            "rpi-",
            "firmware-",
        ]
        .iter()
        .any(|start| name.starts_with(start))
            || name.ends_with("-microcode")
    };
    if below(first) || packages.any(below) {
        return "a full one for a new kernel or firmware; can wait until someone is on site";
    }
    // systemd 254 or newer.
    if !["usr/lib", "lib"].iter().any(|lib| {
        paths
            .root()
            .join(lib)
            .join("systemd/system/soft-reboot.target")
            .exists()
    }) {
        return WAIT;
    }
    "no new kernel; while no job runs, this starts all programs anew and leaves the disks on:\n  \
     sudo rm -f /run/reboot-required /run/reboot-required.pkgs && sudo systemctl soft-reboot"
}

/// What the Pi tells about its own work: pull, scrub, disk, snapshots.
pub fn pi(paths: &Paths, mount: &str, now: i64, out: &mut dyn Write) {
    for (kind, label) in [("pull", "last pull"), ("scrub", "last scrub")] {
        let file = paths.state_dir().join(format!("last-pi-{kind}"));
        let status = crate::kv::value(&file, "status");
        let finished = epoch(crate::kv::value(&file, "finished_at"));
        match (status, finished) {
            (Some(status), Some(at)) => {
                let _ = writeln!(out, "{label}: {status}, {}", ago(now, at));
            }
            _ => {
                let _ = writeln!(out, "{label}: no result yet");
            }
        }
    }
    // V-263: only here, for whoever is on site; no message asks for it.
    if paths.root().join("run/reboot-required").exists() {
        let _ = writeln!(out, "restart: due, {}", restart(paths));
    }
    let dump = paths.root().join("var/lib/offsite-disk-check/last-dump");
    match (
        crate::kv::value(&dump, "disk"),
        epoch(crate::kv::value(&dump, "dumped_at")),
    ) {
        (Some(disk), Some(at)) => {
            let _ = writeln!(out, "backup disk: {disk} (checked {})", ago(now, at));
        }
        _ => {
            let _ = writeln!(out, "backup disk: no check recorded yet");
        }
    }
    let snapshots = paths
        .root()
        .join(mount.trim_start_matches('/'))
        .join("@snapshots");
    let mut names: Vec<String> = fs::read_dir(&snapshots)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    match names.last() {
        Some(newest) => {
            let _ = writeln!(out, "snapshots: {}, newest {newest}", names.len());
        }
        None => {
            let _ = writeln!(out, "snapshots: none found in {}", snapshots.display());
        }
    }
}

/// Notes the end of a Pi job for `status` (not for dry runs or a busy lock).
pub fn record_pi_run(paths: &Paths, kind: &str, code: i32, now: i64) {
    let body = format!(
        "status={}\nfinished_at={now}\n",
        if code == 0 { "ok" } else { "failed" }
    );
    let dir = paths.state_dir();
    let _ = crate::fsutil::create_private_dir(&dir);
    let _ =
        crate::fsutil::write_atomic(&dir.join(format!("last-pi-{kind}")), body.as_bytes(), 0o600);
}
