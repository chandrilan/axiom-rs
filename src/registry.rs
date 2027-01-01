//! The one list of what AXIOM keeps on disk and which locks it takes (V-044):
//! file, directory, who writes it, what it holds and how long it lives.
//! `axiom check` warns about files in the state directory that are not
//! listed here, and a test makes sure no module uses a name that is missing.
//! `ARCHITECTURE.md` refers to this table instead of repeating it.

use crate::paths::Paths;
use std::path::PathBuf;

/// Where an entry lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// `/var/lib/axiom`: survives a reboot.
    State,
    /// `/run/axiom`: gone after a reboot.
    Run,
    /// `/var/log/axiom`.
    Log,
}

/// One kept file or directory. `name` ends with `*` for a family of files.
#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub name: &'static str,
    pub place: Place,
    /// The module that writes it.
    pub owner: &'static str,
    pub what: &'static str,
}

const fn item(name: &'static str, place: Place, owner: &'static str, what: &'static str) -> Item {
    Item {
        name,
        place,
        owner,
        what,
    }
}

use Place::{Log, Run, State};

/// Everything AXIOM keeps. Formats: files with `format=N` in the first line
/// carry their own number; the directory as a whole has `format` (V-030).
pub const ITEMS: &[Item] = &[
    item(
        crate::dailysnap::FOLDER,
        State,
        "storage",
        "the daily snapshots, where the state directory is a mount of its own (V-527, directory)",
    ),
    item(
        "job-result-*",
        State,
        "jobresult",
        "when and with which exit code a job started by the tick ended last (one file per job, V-116)",
    ),
    item(
        "expected-load",
        State,
        "monitor",
        "a wanted phase of high load until a time (`monitor expect-load`)",
    ),
    item(
        "last-offsite-session",
        State,
        "offsite",
        "result of the last offsite session served (ok or failed, how long)",
    ),
    item(
        "last-pi-result",
        State,
        "offsite",
        "how the last pull ended, as the Pi told it (V-189)",
    ),
    item(
        "last-pi-ports",
        State,
        "offsite",
        "which ports of the server the Pi found open (V-346)",
    ),
    item(
        "night-report",
        State,
        "nightly",
        "the nightly message that waits for the offsite pull, or that its result is still to be told (V-189)",
    ),
    item(
        "pi-disk",
        State,
        "monitor",
        "last SMART readings of the backup disk and the accepted values (`health accept`)",
    ),
    item(
        "last-successful-snapshot",
        State,
        "systemsnap",
        "name and time of the last system snapshot (read by the monitor and the night)",
    ),
    item(
        "btrfs-rejoin",
        State,
        "rejoin",
        "since when returned Btrfs devices are there, the tries of the last day, and whether a scrub is still to do (V-379)",
    ),
    item(
        "btrfs-rejoin-stopped",
        State,
        "rejoin",
        "containers a rejoin stopped beside the services, to start them again",
    ),
    item(
        "storage-warned",
        State,
        "nightly",
        "the \"1 case in 10\" already told per disk, so that it comes again only when closer (V-621)",
    ),
    item(
        "monthly",
        State,
        "monitor",
        "the month the monthly message was last sent in (V-544)",
    ),
    item(
        "finding-lines.json",
        State,
        "health",
        "the log lines behind the open kernel findings, for the cockpit (V-545)",
    ),
    item(
        "btrfs-accepted",
        State,
        "monitor",
        "accepted sum of the error counters of each Btrfs (`health accept`)",
    ),
    item(
        "versions-cache",
        State,
        "monitor",
        "newest versions of the watched software, fetched once a day (`versions.d`)",
    ),
    item(
        "versions-installed",
        State,
        "monitor",
        "last known installed version of each watched software and the day of the last record",
    ),
    item(
        "upstream-*",
        State,
        "monitor",
        "last release file and image of each `[[monitor.upstream]]` entry (V-093)",
    ),
    item(
        "last-channel",
        State,
        "monitor",
        "the last valid message channel with its token (0600), to report an invalid configuration (V-317)",
    ),
    item(
        "config-invalid",
        State,
        "monitor",
        "since when the configuration is invalid, and when that was reported (V-317)",
    ),
    item(
        "maintenance-page",
        State,
        "services",
        "what the proxy was told about the maintenance page, also the one set by hand (V-415)",
    ),
    item(
        "stopped-since",
        State,
        "monitor",
        "since when each stopped service has been seen stopped (V-469)",
    ),
    item(
        "stacks-stopped",
        State,
        "monitor",
        "stacks stopped on purpose with axiom stop NAME (V-325)",
    ),
    item(
        "monitor-muted.tsv",
        State,
        "monitor",
        "findings muted in the cockpit, until when and what they said (V-325)",
    ),
    item(
        "monitor-hold",
        State,
        "monitor",
        "monitor paused until a time (`monitor hold`)",
    ),
    item(
        "aio-core-down",
        State,
        "monitor",
        "time since an AIO core container is not running (alarm after 15 minutes)",
    ),
    item(
        "monitor-awaited",
        State,
        "monitor",
        "since when a new archive or the first look at the ports is waited for",
    ),
    item(
        "monitor-first-run",
        State,
        "monitor",
        "time of the first monitor run (grace for \"never ran yet\")",
    ),
    item(
        "monitor-maintenance-seen",
        State,
        "monitor",
        "AIO maintenance seen by the last run",
    ),
    item(
        "monitor-aio-quiet-since",
        State,
        "monitor",
        "since when AIO is quiet",
    ),
    item(
        "monitor-delivery-failed",
        State,
        "monitor",
        "a monitor message could not be delivered",
    ),
    item(
        "streaks",
        State,
        "streak",
        "nights in a row of self-resolving events (V-157)",
    ),
    item(
        "borg-full-check",
        Run,
        "repohold",
        "a full repository check is running (pid, start, expected end)",
    ),
    item(
        "borg-hold-end",
        State,
        "repohold",
        "when the last full repository check ended",
    ),
    item(
        "borg-foreign-hold",
        State,
        "repohold",
        "since when a process AXIOM did not start holds the repository",
    ),
    item(
        "run-progress",
        State,
        "monitor",
        "read counter of borg during a long run (V-165): alarm only when it stands still",
    ),
    item(
        "progress-*",
        State,
        "progress",
        "a long Borg or AIO call: its progress while it runs, and how long it took last time (V-171)",
    ),
    item(
        "took-*",
        State,
        "output",
        "how long a job took when it last ran through, said while it runs again (V-761)",
    ),
    item(
        "coverage-checked",
        State,
        "coverage",
        "time of the last clean coverage check (V-162, weekly)",
    ),
    item(
        "alert-damping",
        State,
        "notify",
        "alerts sent lately (V-157, V-231): the same alert is sent once a week, one about data once a day",
    ),
    item(
        "night-alerts",
        State,
        "nightly",
        "alerts of the running night, for its report (V-234)",
    ),
    item(
        "alert-suppressed",
        State,
        "notify",
        "alerts held back since the last nightly report, which names them (V-231)",
    ),
    item(
        "format",
        State,
        "stateformat",
        "format number of the state directory",
    ),
    item(
        "active-run",
        State,
        "state",
        "run marker of an unfinished run (TOML)",
    ),
    item(
        "boot-state",
        State,
        "recovery",
        "boot recovery: last classified boot",
    ),
    item(
        "backup-services",
        State,
        "backup",
        "services stopped for the backup (restore plan)",
    ),
    item(
        "last-successful-backup",
        State,
        "backup",
        "freshness marker of the local backup",
    ),
    item(
        "last-backup-archives",
        State,
        "backup",
        "when each configured archive was last saved",
    ),
    item(
        "last-successful-aio-backup",
        State,
        "aio",
        "freshness marker of the AIO backup",
    ),
    item(
        "aio-kept-snapshots",
        State,
        "aio",
        "snapshots of AIO that wait for their next archive",
    ),
    item(
        "apps-last-success",
        State,
        "apps",
        "day of the last Nextcloud app update that ended well (V-213)",
    ),
    item(
        "backup-unconfirmed",
        State,
        "backup",
        "there while the last backup is not confirmed: no image is pulled, no day of snapshots expires (V-741)",
    ),
    item(
        "image-pending.tsv",
        State,
        "updates",
        "images recorded by the pull of the container updates, read by the restart",
    ),
    item(
        crate::defrag::RECORD,
        State,
        "storage",
        "folders done by an unfinished defragmentation (V-485)",
    ),
    item(
        crate::tidy::SKIPPED,
        State,
        "storage",
        "folders the last defragmentation left out (V-654)",
    ),
    item(
        crate::tidy::REPORT,
        State,
        "storage",
        "what the weekly tidy found, for the nightly message (V-654)",
    ),
    item(
        "image-rollback.tsv",
        State,
        "updates",
        "old images kept by the last updates",
    ),
    item(
        "aio-record",
        State,
        "updates",
        "Nextcloud version and AIO container images seen by the last run",
    ),
    item(
        "wordpress-versions",
        State,
        "updates",
        "WordPress versions of the last run",
    ),
    item(
        "planned-reboot",
        State,
        "reboot",
        "marker of a planned reboot",
    ),
    item(
        "last-nightly",
        State,
        "nightly",
        "result of the last night (format=1)",
    ),
    item(
        "history.db*",
        State,
        "history",
        "SQLite archive of events (PRAGMA user_version)",
    ),
    item(
        "health-state.tsv",
        State,
        "health",
        "open findings of the health checks",
    ),
    item(
        "smart-baseline.tsv",
        State,
        "health",
        "accepted SMART counters",
    ),
    item(
        "health-kernel-cursor",
        State,
        "health",
        "epoch up to which the kernel log is triaged",
    ),
    item(
        "health-nextcloud-checked",
        State,
        "health",
        "epoch of the last look at the owners of the Nextcloud data",
    ),
    item(
        "monitor-state.tsv",
        State,
        "monitor",
        "failure counters of the monitor",
    ),
    item(
        "monitor-recovered",
        State,
        "monitor",
        "recoveries that the next nightly report names (V-209)",
    ),
    item(
        "monitor-last-run",
        State,
        "monitor",
        "time of the last monitor run",
    ),
    item(
        "schedule-state",
        State,
        "tick",
        "per job: last slot, start, result",
    ),
    item(
        "schedule-once",
        State,
        "tick",
        "runs moved by `schedule JOB once`",
    ),
    item(
        "script-state-*",
        State,
        "scripts",
        "result and failure count of an own script (one file per script, V-268)",
    ),
    item(
        "last-pi-pull",
        State,
        "offsite",
        "result and end of the last pull of this Pi (read by status and monitor)",
    ),
    item(
        "last-pi-scrub",
        State,
        "offsite",
        "result and end of the last scrub of this Pi",
    ),
    item(
        "pi-version",
        State,
        "offsite",
        "the AXIOM version the Pi reported at its last pull",
    ),
    item(
        "last-offsite-pull",
        State,
        "offsite",
        "when the Pi last pulled",
    ),
    item(
        "undelivered",
        State,
        "notify",
        "messages that could not be delivered",
    ),
    item(
        "matrix-later",
        State,
        "notify",
        "messages sent without Matrix, handed on to it when it is back",
    ),
    item(
        "evidence",
        State,
        "record",
        "evidence files of incidents (directory)",
    ),
    item("incident-*", State, "record", "one file per incident"),
    item(
        "history",
        State,
        "history",
        "the Bash archive (directory); nothing reads it any more, it may be deleted",
    ),
    item(
        "borg-check-*",
        State,
        "borgcheck",
        "result of the last check of one Borg repository",
    ),
    item(
        "web",
        State,
        "web",
        "the web cockpit: page and data for the reverse proxy (directory, readable by all)",
    ),
    item(
        "web-gate.json",
        State,
        "web",
        "secret of the codes for the web cockpit (axiom web enroll)",
    ),
    item(
        "web-live.json",
        State,
        "web",
        "which access log belongs to which project, and the own networks (for axiom web feed)",
    ),
    item(
        "web-search",
        State,
        "web",
        "one packed file of requests per day, for the search of the web cockpit (directory)",
    ),
    item(
        "system-layout.json",
        State,
        "backup",
        "layout of the system disk, saved with the archive (V-398)",
    ),
    item(
        ".axiom-snapshot",
        State,
        "backup",
        "where the snapshot of /var/lib/axiom lies while Borg reads it (directory)",
    ),
    item(
        "web-countries.bin",
        State,
        "web",
        "which addresses belong to which country, fetched monthly",
    ),
    item(
        "web-socket",
        State,
        "web",
        "socket over which the reverse proxy asks the second lock (directory)",
    ),
    item(
        "seconds",
        State,
        "web",
        "a value every five seconds for about a day, for the time before a crash (directory)",
    ),
    item(
        "web-start",
        State,
        "web",
        "the start page of the web cockpit, chosen for all browsers",
    ),
    item(
        "web-safety-again",
        State,
        "web",
        "a block was lifted: the cockpit reads the lists anew",
    ),
    item(
        "web.db*",
        State,
        "web",
        "measurements and access logs for the web cockpit, kept for good (db.copy: copy for the backup)",
    ),
    item(
        "diagnostics",
        State,
        "diagnose",
        "stored diagnostic exports (newest 5)",
    ),
    item(
        "live",
        Run,
        "web",
        "what happens right now, for the web cockpit (directory, V-343)",
    ),
    item(
        "output",
        Run,
        "output",
        "what the newest run of every job says (directory, V-354)",
    ),
    item("tick-status", Run, "tick", "state of the last tick"),
    item(
        "schedule-state.unsaved",
        Run,
        "tick",
        "schedule state the disk did not take",
    ),
    item(
        "unanswered-*",
        Run,
        "tick",
        "a start no job has answered yet",
    ),
    item(
        "tick-busy",
        Run,
        "tick",
        "ticks that found the tick lock taken",
    ),
    item(
        "tick-heal",
        Run,
        "tick",
        "last time the tick started the monitor",
    ),
    item(
        "tick-boot",
        Run,
        "tick",
        "this boot is known; the boot recovery was started",
    ),
    item(
        "monitor-heartbeat",
        Run,
        "monitor",
        "start of the last monitor run",
    ),
    item(
        "used.*",
        Run,
        "web",
        "processor time the runs of a one-shot unit used, for the cockpit",
    ),
    item(
        "defer-*",
        State,
        "defer",
        "a job that was put off or cut off waits for the tick to start it again",
    ),
    item(
        "recovery-attempts-*",
        Run,
        "recovery",
        "boot recovery attempts of this boot",
    ),
    item(
        "night-reported",
        Run,
        "recovery",
        "the night this recovery archived had reported its failure itself (V-185)",
    ),
    item("locks", Run, "lock", "lock files (directory)"),
    item(
        ".axiom.*",
        Run,
        "nightly",
        "facts file of the running night",
    ),
    item(
        "axiom.log*",
        Log,
        "log",
        "main log and its gzip generations",
    ),
    item(
        "cron.log*",
        Log,
        "tick",
        "output of started jobs and its generations",
    ),
    item(".rotate.lock", Log, "logrotate", "lock of the log rotation"),
];

/// The locks, in the order of their rank: who takes which, and why.
pub const LOCKS: &[(&str, &str)] = &[
    (
        "maintenance",
        "one changing run at a time (backup, updates, reboot, setup, migrate)",
    ),
    ("nightly", "one night at a time; children inherit it"),
    ("tick", "one tick at a time"),
    ("web", "one update of the web cockpit at a time"),
    ("web-space", "one measurement of the space at a time"),
    (
        "job-<name>",
        "a scheduled job is running; inherited by the job",
    ),
    (
        "aio-borg",
        "exclusive: the Borg repository (backup, borg check, updates, reboot, AIO backup, apps)",
    ),
    ("monitor", "one monitor run at a time"),
    ("script-<name>", "one run of an own script at a time"),
    (
        "offsite-session",
        "the offsite session of the server: who holds it, serves the Pi",
    ),
    (
        "night-report",
        "the nightly message that waits for the offsite pull is sent once",
    ),
    ("offsite-pull", "Pi: one pull at a time"),
    ("offsite-scrub", "Pi: one scrub at a time"),
    ("offsite-disk-check", "Pi: one disk check at a time"),
    (
        "storage-snapshot",
        "one run of the daily snapshots at a time (V-457)",
    ),
    ("storage-defrag", "one defragment run at a time (V-462)"),
];

/// State files of features that are gone: nothing reads them any more, so
/// `axiom check` names the command that removes them (V-294).
const LEFTOVERS: &[&str] = &[
    // V-720: the dry run of the tick keeps no record of its own.
    "schedule-state.dry-run",
    "system-copy",
    "versions",
    // Copies `timeshift setup` made (V-389).
    "timeshift.json.*",
    "timeshift-hourly.*",
    "timeshift-boot.*",
];

fn matches(pattern: &str, name: &str) -> bool {
    pattern
        .strip_suffix('*')
        .map_or(pattern == name, |prefix| name.starts_with(prefix))
}

/// Whether `name` is a known entry of `place`.
#[must_use]
pub fn known(place: Place, name: &str) -> bool {
    ITEMS
        .iter()
        .any(|item| item.place == place && matches(item.name, name))
}

/// Names in the state directory that no entry describes: files that AXIOM
/// never wrote, and leftovers of removed features.
#[must_use]
pub fn unknown_in_state_dir(paths: &Paths) -> (Vec<String>, Vec<String>) {
    let dir: PathBuf = paths.state_dir();
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !known(State, name) && !name.starts_with(".axiom."))
        .collect();
    found.sort();
    found
        .into_iter()
        .partition(|name| !LEFTOVERS.iter().any(|p| matches(p, name)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_real_state_directory_holds_nothing_unknown() {
        // `axiom check` on the server, 2026-12-27: two files of AXIOM itself
        // and copies of the removed Timeshift setup counted as unknown.
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        fs::create_dir_all(paths.state_dir()).unwrap();
        for name in [
            ".axiom-snapshot",
            "system-layout.json",
            "timeshift-hourly.20261129T010419",
            "timeshift.json.20261129T010419",
        ] {
            fs::write(paths.state_dir().join(name), "").unwrap();
        }
        let (strange, leftovers) = unknown_in_state_dir(&paths);
        assert!(strange.is_empty(), "{strange:?}");
        assert_eq!(leftovers.len(), 2, "{leftovers:?}");
    }

    /// The files `axiom check` reported on a real server (V-626).
    #[test]
    fn files_once_reported_as_unknown_are_listed() {
        for name in ["finding-lines.json", "monthly", "btrfs-rejoin-stopped"] {
            assert!(known(Place::State, name), "not in the registry: {name}");
        }
    }

    /// Every literal name given to the helpers that build a state or run
    /// path appears in the table: a new file must be described here.
    /// The scenarios with real programs run rarely; a file that no longer
    /// exists must not wait for them to be noticed (V-377).
    #[test]
    fn every_state_file_the_scenarios_name_is_listed() {
        let script = include_str!("../scripts/real-tests.sh");
        let names: Vec<&str> = script
            .split("/var/lib/axiom/")
            .skip(1)
            .map(|rest| {
                let end = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && !"-_.".contains(c))
                    .unwrap_or(rest.len());
                &rest[..end]
            })
            .filter(|name| !name.is_empty())
            .collect();
        assert!(names.len() > 3, "{names:?}");
        for name in names {
            assert!(known(Place::State, name), "not in the registry: {name}");
        }
    }

    #[test]
    fn every_state_and_run_name_in_the_code_is_listed() {
        let mut missing = Vec::new();
        let state = regex::Regex::new(
            r#"(?:state_dir\(\)\s*\.join|state_file\([^,()]+,)\s*\(?&?(?:format!\()?"([a-z][a-z0-9._-]*)["{]"#,
        )
        .unwrap();
        let run = regex::Regex::new(r#"run_file\("([a-z][a-z0-9._-]*)"\)"#).unwrap();
        // A name given as a constant of the same file, or of the one in front.
        let constant = regex::Regex::new(r#"const ([A-Z_]+): &str = "([^"]+)";"#).unwrap();
        let by_constant = regex::Regex::new(
            r"(?:state_dir\(\)\s*\.join\(|state_file\([^,()]+,)\s*&?(?:[a-z_]+::)*([A-Z][A-Z_]+)\b",
        )
        .unwrap();
        let mut files = vec![std::path::PathBuf::from("src")];
        while let Some(path) = files.pop() {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                files.extend(fs::read_dir(&path).unwrap().flatten().map(|e| e.path()));
                continue;
            }
            let name = path.to_string_lossy().into_owned();
            if path.extension().is_none_or(|e| e != "rs")
                || name.contains("tests")
                || name.ends_with("registry.rs")
            {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let text = text.split("#[cfg(test)]").next().unwrap_or("");
            for caps in state.captures_iter(text) {
                // `format!("last-pi-{kind}")`: its names may be listed one by one.
                let listed = caps[1].ends_with('-')
                    && ITEMS
                        .iter()
                        .any(|i| i.place == State && i.name.starts_with(&caps[1]));
                if !listed && !known(State, &caps[1]) {
                    missing.push(format!("{name}: state {}", &caps[1]));
                }
            }
            for caps in by_constant.captures_iter(text) {
                let value = constant.captures_iter(text).find(|c| c[1] == caps[1]);
                if let Some(value) = value
                    && !known(State, &value[2])
                {
                    missing.push(format!("{name}: state {}", &value[2]));
                }
            }
            for caps in run.captures_iter(text) {
                if !known(Run, &caps[1]) {
                    missing.push(format!("{name}: run {}", &caps[1]));
                }
            }
        }
        assert!(missing.is_empty(), "not in registry::ITEMS: {missing:?}");
    }

    /// Every lock a module takes by a literal name is described in `LOCKS`
    /// (V-154): the table was missing six of them.
    #[test]
    fn every_lock_name_in_the_code_is_listed() {
        let take =
            regex::Regex::new(r#"(?:\.acquire|\.lock|\.is_held|\.started)\(\s*"([a-z][a-z-]*)""#)
                .unwrap();
        let mut missing = Vec::new();
        let mut files = vec![std::path::PathBuf::from("src")];
        while let Some(path) = files.pop() {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                files.extend(fs::read_dir(&path).unwrap().flatten().map(|e| e.path()));
                continue;
            }
            let name = path.to_string_lossy().into_owned();
            if path.extension().is_none_or(|e| e != "rs")
                || name.contains("tests")
                || name.ends_with("registry.rs")
                || name.ends_with("lock.rs")
            {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let text = text.split("#[cfg(test)]").next().unwrap_or("");
            for caps in take.captures_iter(text) {
                if !LOCKS.iter().any(|(lock, _)| *lock == &caps[1]) {
                    missing.push(format!("{name}: {}", &caps[1]));
                }
            }
        }
        assert!(missing.is_empty(), "not in registry::LOCKS: {missing:?}");
    }

    #[test]
    fn no_leftover_is_a_file_that_is_still_kept() {
        for name in LEFTOVERS {
            assert!(!known(State, name), "{name}");
        }
    }

    #[test]
    fn families_and_unknown_files_are_told_apart() {
        assert!(known(State, "incident-20261210T020401-x.txt"));
        assert!(known(State, "defer-previews"));
        assert!(!known(Run, "history.db"));
        assert!(known(State, "history.db-wal"));
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(dir.path());
        fs::create_dir_all(paths.state_dir()).unwrap();
        fs::write(paths.state_dir().join("history.db"), "").unwrap();
        fs::write(paths.state_dir().join("mystery"), "").unwrap();
        for name in ["versions", "upstream-immich"] {
            fs::write(paths.state_dir().join(name), "").unwrap();
        }
        let (strange, leftovers) = unknown_in_state_dir(&paths);
        assert_eq!(strange, ["mystery"]);
        assert_eq!(leftovers, ["versions"]);
    }
}
