//! `axiom storage rejoin [--dry-run]` (V-379): a member of a Btrfs that
//! dropped out and is back under another name is taken up again. Btrfs does
//! not do that while the file system is mounted, so everything that uses it
//! is stopped, it is unmounted and mounted again, and started again.
//!
//! Only with `BTRFS_REJOIN = true`. Only when every member is back and stayed
//! for ten minutes, nothing else runs, and at most once a day. Never a lazy
//! unmount, never a restart of the machine.
//!
//! With `dm-multipath` below the members (V-395) the device stays the same and
//! nothing has to be mounted again: only the scrub is left to do, once writes
//! did not reach the disk.
//!
//! Mounting is tried several times. If it still fails, the file system is
//! mounted with `-o degraded` from the devices that are there, because a
//! mirror shall keep the services running. `axiom storage mount` does the
//! same at boot, before Docker starts.

use crate::aio::control::{Control, Held};
use crate::btrfs::{self, FileSystem};
use crate::error::{Error, Result};
use crate::exec::Command;
use crate::job::{Env, RunFailure};
use crate::lock::{Locks, MaintenanceLock, Mode};
use crate::notify::{Level, Why};
use crate::services::Managed;
use crate::state::RunState;
use std::fmt::Write as _;
use std::time::Duration;

const FILE: &str = "btrfs-rejoin";
/// So long the returned devices must be there without change.
pub const SETTLE: i64 = 600;
const PAUSE: i64 = 86_400;
const HINT: Why = Why::ActionNeeded("axiom storage rejoin --dry-run");
/// So often mounting is tried before `degraded`, with this pause: a slow disk
/// (USB) has two minutes to appear.
const ATTEMPTS: u32 = 12;
const BETWEEN: Duration = Duration::from_secs(10);

/// How a mount came about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mounted {
    Whole,
    /// With `-o degraded`: not every device is there.
    Degraded,
    Not,
}

/// Takes away a second mount on top of the first: at boot systemd and AXIOM
/// can mount the same entry in the same moment, and since the new mount calls
/// of the kernel neither is refused.
fn unstack(env: &Env<'_>, target: &str) {
    let list = ["-r", "-n", "-o", "TARGET", "-M", target];
    let count = env
        .runner
        .run(&Command::new("findmnt", &list, Duration::from_mins(1)))
        .map_or(1, |out| out.stdout.lines().count());
    for _ in 1..count {
        let top = Command::new("umount", &["--", target], Duration::from_mins(1));
        if !env.runner.run(&top).is_ok_and(|out| out.success()) {
            env.logger
                .warn(&format!("{target} is mounted twice, one on the other."));
            return;
        }
    }
}

/// Mounts the `/etc/fstab` entry of `target`, through its mount unit (V-439):
/// systemd does one mount at a time, so none ends up on top of another.
fn mount_fstab(env: &Env<'_>, target: &str, sleep: &dyn Fn(Duration)) -> Mounted {
    let succeeds = |program: &str, args: &[&str]| {
        env.runner
            .run(&Command::new(program, args, Duration::from_mins(5)))
            .is_ok_and(|out| out.success())
    };
    let there = || succeeds("mountpoint", &["-q", "--", target]);
    for _ in 0..ATTEMPTS {
        let _ = succeeds("btrfs", &["device", "scan"]);
        // The last path wins, and the disk below a mapping is busy.
        for (name, filled) in btrfs::mappings(env.paths) {
            if filled {
                let mapping = format!("/dev/mapper/{name}");
                let _ = succeeds("btrfs", &["device", "scan", &mapping]);
            }
        }
        // Without blocking: a start that waits for its devices would wait much
        // longer than this. Asked again, systemd keeps the job it has.
        let _ = succeeds("systemctl", &["start", "--no-block", "--", target]);
        for _ in 0..BETWEEN.as_secs() {
            if there() {
                unstack(env, target);
                return Mounted::Whole;
            }
            sleep(Duration::from_secs(1));
        }
    }
    // Where udev never calls the devices ready, systemd does not mount at all.
    if there() || succeeds("mount", &["--", target]) {
        unstack(env, target);
        Mounted::Whole
    } else if succeeds("mount", &["-o", "degraded", "--", target]) {
        Mounted::Degraded
    } else {
        Mounted::Not
    }
}

/// The Btrfs mount points of `/etc/fstab` and their options.
fn fstab_btrfs(env: &Env<'_>) -> Result<Vec<(String, String)>> {
    let args = ["-n", "--fstab", "-t", "btrfs", "-o", "TARGET,OPTIONS"];
    let out = env
        .runner
        .run(&Command::new("findmnt", &args, Duration::from_mins(1)))?;
    // Without a match findmnt ends with 1 and says nothing.
    Ok(out
        .stdout
        .lines()
        .filter_map(|line| {
            let (target, options) = line.trim().split_once(char::is_whitespace)?;
            Some((target.to_owned(), options.trim().to_owned()))
        })
        .collect())
}

/// `axiom storage mount`: every Btrfs of `/etc/fstab` that is not mounted,
/// because a device is missing or late, is mounted, if need be degraded.
/// Returns false if one of them is still not there.
///
/// # Errors
/// `/etc/fstab` cannot be read.
pub fn mount_missing(env: &Env<'_>, sleep: &dyn Fn(Duration)) -> Result<bool> {
    let (mut all, mut late) = (true, false);
    for (target, options) in fstab_btrfs(env)? {
        let listed = |name: &str| options.split(',').any(|o| o == name);
        if target == "/" || !target.starts_with('/') || listed("noauto") {
            continue;
        }
        if !listed("nofail") {
            env.logger.warn(&format!(
                "{target} has no \"nofail\" in /etc/fstab: with a disk missing the boot would stop before AXIOM can mount it."
            ));
        }
        let there = Command::new("mountpoint", &["-q", "--", &target], Duration::from_mins(1));
        if env.runner.run(&there).is_ok_and(|out| out.success()) {
            continue;
        }
        // systemd first: its mount waits until udev has the devices ready,
        // with dm-multipath the mappings. A mount beside it would take the
        // disks below mappings that are not there yet.
        let start = Command::new(
            "systemctl",
            &["start", "--", &target],
            Duration::from_mins(5),
        );
        if env.runner.run(&start).is_ok_and(|out| out.success()) {
            env.logger.info(&format!("{target} is mounted."));
            continue;
        }
        let mounted = mount_fstab(env, &target, sleep);
        late |= !matches!(mounted, Mounted::Not);
        match mounted {
            Mounted::Whole => env.logger.info(&format!("{target} is mounted.")),
            Mounted::Degraded => {
                // A later rejoin mirrors and scrubs what is written meanwhile.
                let systems = btrfs::file_systems(env.runner, None).map_err(Error::failure)?;
                for fs in systems.iter().filter(|fs| fs.mounts.contains(&target)) {
                    let mut memory = Memory::load(env, &fs.uuid);
                    memory.check = true;
                    memory.store(env, &fs.uuid)?;
                }
                env.notify.notify(
                    Level::Alert(Why::DataAtRisk),
                    "AXIOM Btrfs runs with a device missing",
                    &format!("{target} could only be mounted degraded. The services run, but nothing is mirrored until the device is back. Look at \"btrfs filesystem show\" and \"dmesg\"."),
                    None,
                );
            }
            Mounted::Not => {
                all = false;
                env.notify.notify(
                    Level::Alert(Why::ServiceDown),
                    "AXIOM Btrfs cannot be mounted",
                    &format!("{target} could not be mounted, not even degraded. Look at \"dmesg\" and \"btrfs filesystem show\"."),
                    None,
                );
            }
        }
    }
    if late {
        start_docker(env);
    }
    Ok(all)
}

/// V-416: where `docker.service` requires the mount, its start job of this boot
/// has failed with the one of the mount unit, before the file system was there.
fn start_docker(env: &Env<'_>) {
    let run = |args: &[&str]| {
        let command = Command::new("systemctl", args, Duration::from_mins(1));
        env.runner.run(&command).is_ok_and(|out| out.success())
    };
    // Without blocking: Docker is ordered behind the unit this runs in. A
    // Docker that runs or waits to start is not touched.
    if run(&["is-enabled", "--quiet", "docker.service"])
        && !run(&["start", "--no-block", "--", "docker.service"])
    {
        env.logger.warn("Docker could not be started.");
    }
}

/// `BTRFS_REJOIN = true`, read without any check, like the roles: the tick
/// must know which jobs there are.
#[must_use]
pub fn enabled(paths: &crate::paths::Paths) -> bool {
    std::fs::read_to_string(paths.config_dir().join("config.toml"))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get("BTRFS_REJOIN")?.as_bool())
        == Some(true)
}

/// What is remembered between the runs, per file system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Memory {
    /// The returned devices and since when exactly these are there.
    devices: String,
    since: Option<i64>,
    tried: Option<i64>,
    /// Whole again; balance and scrub are still to do.
    check: bool,
    /// The last clean check: lost writes start one a day at most.
    checked: Option<i64>,
}

impl Memory {
    fn load(env: &Env<'_>, uuid: &str) -> Self {
        let path = env.paths.state_dir().join(FILE);
        let value = |key: &str| crate::kv::value(&path, &format!("{uuid}.{key}"));
        Self {
            devices: value("devices").unwrap_or_default(),
            since: value("since").and_then(|v| v.parse().ok()),
            tried: value("tried").and_then(|v| v.parse().ok()),
            check: value("check").is_some_and(|v| v == "yes"),
            checked: value("checked").and_then(|v| v.parse().ok()),
        }
    }

    fn store(&self, env: &Env<'_>, uuid: &str) -> Result<()> {
        let path = env.paths.state_dir().join(FILE);
        let prefix = format!("{uuid}.");
        let mut text: String = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.starts_with(&prefix))
            .fold(String::new(), |mut out, line| {
                out.push_str(line);
                out.push('\n');
                out
            });
        if !self.devices.is_empty() {
            let _ = writeln!(text, "{prefix}devices={}", self.devices);
        }
        if let Some(since) = self.since {
            let _ = writeln!(text, "{prefix}since={since}");
        }
        if let Some(tried) = self.tried {
            let _ = writeln!(text, "{prefix}tried={tried}");
        }
        if self.check {
            let _ = writeln!(text, "{prefix}check=yes");
        }
        if let Some(checked) = self.checked {
            let _ = writeln!(text, "{prefix}checked={checked}");
        }
        crate::fsutil::write_atomic(&path, text.as_bytes(), 0o600)
    }
}

/// What a run has to do with one file system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Why nothing happens yet.
    Wait(String),
    /// Unmount and mount again; the devices that came back.
    Rejoin(Vec<String>),
    /// Balance and scrub after an earlier rejoin.
    Check,
}

/// Looks at one file system and remembers since when the devices are back.
fn decide(env: &Env<'_>, fs: &FileSystem, memory: &mut Memory) -> Result<Step> {
    let devices = btrfs::members(env.runner, &fs.mount).map_err(Error::failure)?;
    let gone = btrfs::gone(env.paths, &fs.uuid, &devices);
    if gone.is_empty() {
        memory.devices.clear();
        memory.since = None;
        // Behind a mapping a disk comes back by itself, without what was
        // written meanwhile.
        let stale = devices
            .iter()
            .any(|d| d.lost_writes > 0 && btrfs::mapping(env.paths, d).is_some());
        if stale && memory.checked.is_none_or(|at| env.now - at >= PAUSE) {
            memory.check = true;
        }
        return Ok(if memory.check {
            Step::Check
        } else {
            Step::Nothing
        });
    }
    let returned = btrfs::returned(env.runner, env.paths, &fs.uuid, &devices);
    if returned.len() < gone.len() {
        memory.devices.clear();
        memory.since = None;
        return Ok(Step::Wait(format!(
            "{} device(s) are gone and {} are back",
            gone.len(),
            returned.len()
        )));
    }
    let list = returned.join(",");
    if list != memory.devices || memory.since.is_none_or(|at| at > env.now) {
        memory.devices = list;
        memory.since = Some(env.now);
    }
    if memory.since.is_some_and(|at| env.now - at < SETTLE) {
        return Ok(Step::Wait(format!(
            "{} is back; waiting until it stayed for ten minutes",
            returned.join(", ")
        )));
    }
    if memory.tried.is_some_and(|at| env.now - at < PAUSE) {
        return Ok(Step::Wait("one try in a day was made already".to_owned()));
    }
    if fs.mounts.iter().any(|m| m == "/") {
        return Ok(Step::Wait(
            "it holds the system, which cannot be unmounted; restart the machine".to_owned(),
        ));
    }
    Ok(Step::Rejoin(returned))
}

/// Everything one run needs.
pub struct Rejoin<'a> {
    pub env: &'a Env<'a>,
    pub state: &'a RunState,
    pub locks: &'a Locks,
    pub compose: &'a [String],
    pub clock: &'a dyn Fn() -> i64,
    pub sleep: &'a dyn Fn(Duration),
}

impl Rejoin<'_> {
    fn run_program(&self, program: &str, args: &[&str], limit: Duration) -> bool {
        self.env
            .runner
            .run(&Command::new(program, args, limit))
            .is_ok_and(|out| out.success())
    }

    fn tell(&self, level: Level, subject: &str, text: &str) {
        self.env.notify.notify(level, subject, text, None);
    }

    /// What would happen; changes nothing.
    ///
    /// # Errors
    /// The file systems or their devices cannot be read.
    pub fn plan(&self, chosen: Option<&str>) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        for fs in btrfs::file_systems(self.env.runner, chosen).map_err(Error::failure)? {
            let mut memory = Memory::load(self.env, &fs.uuid);
            lines.push(match decide(self.env, &fs, &mut memory)? {
                Step::Nothing => format!("{}: all devices are there.", fs.mount),
                Step::Wait(why) => format!("{}: nothing yet, {why}.", fs.mount),
                Step::Check => format!("{}: balance and scrub are still to do.", fs.mount),
                Step::Rejoin(devices) => format!(
                    "{}: would stop all services, unmount and mount {} again (back: {}), start the services, balance and scrub.",
                    fs.mount,
                    fs.mounts.join(", "),
                    devices.join(", ")
                ),
            });
        }
        Ok(lines)
    }

    /// The steps of this run, after it remembered what it saw.
    ///
    /// # Errors
    /// The file systems, their devices or the memory cannot be used.
    pub fn look(&self, chosen: Option<&str>) -> Result<Vec<(FileSystem, Step)>> {
        let mut out = Vec::new();
        for fs in btrfs::file_systems(self.env.runner, chosen).map_err(Error::failure)? {
            let mut memory = Memory::load(self.env, &fs.uuid);
            let before = memory.clone();
            let step = decide(self.env, &fs, &mut memory)?;
            if memory != before {
                memory.store(self.env, &fs.uuid)?;
            }
            out.push((fs, step));
        }
        Ok(out)
    }

    /// Stops, mounts again, starts. The caller holds the maintenance lock.
    ///
    /// # Errors
    /// The reason; the services run again, unless the mount is gone, when
    /// starting them would write into an empty folder.
    #[allow(clippy::too_many_lines)]
    pub fn rejoin(
        &self,
        proof: &MaintenanceLock,
        fs: &FileSystem,
    ) -> std::result::Result<(), RunFailure> {
        let early = |error: Error| RunFailure { error, safe: true };
        let logger = self.env.logger;
        for mount in &fs.mounts {
            let known = ["-n", "--fstab", "-o", "TARGET", "-M", mount.as_str()];
            if !self.run_program("findmnt", &known, Duration::from_mins(1)) {
                return Err(early(Error::failure(format!(
                    "{mount} is not in /etc/fstab, so it could not be mounted again."
                ))));
            }
        }
        let Some(repository) = self
            .locks
            .repository("aio-borg", Mode::Exclusive)
            .map_err(early)?
        else {
            logger.info("The Borg repository is busy; the rejoin waits.");
            return Ok(());
        };
        let held = || Held::new(proof, &repository);
        let mut memory = Memory::load(self.env, &fs.uuid);
        memory.tried = Some(self.env.now);
        memory.store(self.env, &fs.uuid).map_err(early)?;
        self.tell(
            Level::Info,
            "AXIOM takes up a Btrfs device again",
            &format!(
                "{} is back at {}. The services stop for a moment so that {} can be mounted again.",
                memory.devices, fs.mount, fs.mount
            ),
        );
        let run = self.env.logger.run_id().as_str();
        let boot = crate::reboot::read_boot_id(self.env).unwrap_or_else(|| "unknown".to_owned());
        if let Some(warning) = self
            .state
            .begin(proof, run, &boot, std::process::id(), self.env.now)
            .map_err(early)?
        {
            logger.warn(&warning);
        }
        let phase = |name: &str| {
            if let Err(error) = self.state.set_phase(run, name) {
                logger.warn(&format!(
                    "Cannot record the phase {name}: {}",
                    error.message()
                ));
            }
        };
        let control = Control::new(self.env, "", self.sleep, self.clock);
        let mut managed = Managed::new(self.env, self.state, self.compose, self.clock, self.sleep);
        let mut aio_stopped = self.env.aio;

        phase("rejoin-stop");
        let stopped = held()
            .map_err(|e| e.message().to_owned())
            .and_then(|held| control.stop(held))
            .and_then(|_| match managed.stop() {
                Ok(true) => Ok(()),
                _ => Err("a service could not be stopped".to_owned()),
            });
        let mut failure = stopped.err();
        let mut unmounted: Vec<&str> = Vec::new();
        if failure.is_none() {
            phase("rejoin-umount");
            for mount in fs.mounts.iter().rev() {
                if !self.run_program("umount", &["--", mount], Duration::from_mins(5)) {
                    failure = Some(format!(
                        "{mount} could not be unmounted; something still uses it (\"fuser -vm {mount}\")"
                    ));
                    break;
                }
                unmounted.push(mount);
            }
        }
        phase("rejoin-mount");
        // Also after a failure: what was unmounted has to be there again.
        let mut missing = Vec::new();
        for mount in unmounted.iter().rev() {
            match mount_fstab(self.env, mount, self.sleep) {
                Mounted::Whole => {}
                Mounted::Degraded => {
                    failure.get_or_insert_with(|| {
                        format!("{mount} could only be mounted degraded, a device is missing")
                    });
                }
                Mounted::Not => missing.push(*mount),
            }
        }
        if !missing.is_empty() {
            let text = format!(
                "{} could not be mounted again. The services stay stopped, so that nothing writes into the empty folder. Look at \"dmesg\" and \"btrfs filesystem show\", mount by hand, then \"axiom boot recover\".",
                missing.join(", ")
            );
            self.tell(
                Level::Alert(Why::DataAtRisk),
                "AXIOM Btrfs rejoin failed",
                &text,
            );
            return Err(RunFailure {
                error: Error::failure(text),
                safe: false,
            });
        }
        phase("rejoin-start");
        let restored = control.restore_all(&mut managed, &mut aio_stopped, held().ok());
        if failure.is_none() {
            let whole = btrfs::members(self.env.runner, &fs.mount)
                .is_ok_and(|d| btrfs::gone(self.env.paths, &fs.uuid, &d).is_empty());
            if !whole {
                failure = Some("a device is still missing after mounting again".to_owned());
            }
        }
        if !restored {
            let text = "Not all services came back; see \"axiom status\".".to_owned();
            self.tell(Level::Alert(HINT), "AXIOM Btrfs rejoin failed", &text);
            return Err(RunFailure {
                error: Error::failure(text),
                safe: false,
            });
        }
        self.state.finish(run).map_err(early)?;
        if let Some(reason) = failure {
            self.tell(
                Level::Alert(HINT),
                "AXIOM Btrfs rejoin failed",
                &format!(
                    "{reason}. The services run again; the next try is in a day at the earliest."
                ),
            );
            return Err(early(Error::failure(reason)));
        }
        memory = Memory::load(self.env, &fs.uuid);
        memory.devices.clear();
        memory.since = None;
        memory.check = true;
        memory.store(self.env, &fs.uuid).map_err(early)?;
        self.tell(
            Level::Info,
            "AXIOM mounted the Btrfs again",
            &format!(
                "{} has all its devices and the services run. Balance and scrub follow.",
                fs.mount
            ),
        );
        Ok(())
    }

    /// Mirrors what was written meanwhile, then scrubs; only a clean scrub
    /// resets the error counters. No lock of the maintenance: it takes hours.
    pub fn check(&self, fs: &FileSystem, scrub: &dyn Fn(&str) -> i32) -> bool {
        let mount = fs.mount.as_str();
        let single = ["data", "metadata", "system"].iter().any(|kind| {
            btrfs::profiles(self.env.paths, &fs.uuid, kind)
                .iter()
                .any(|p| !btrfs::mirrored(p))
        });
        let balance = [
            "balance",
            "start",
            "-dconvert=raid1,soft",
            "-mconvert=raid1,soft",
            mount,
        ];
        if single && !self.run_program("btrfs", &balance, Duration::from_hours(24)) {
            self.tell(
                Level::Alert(HINT),
                "AXIOM Btrfs balance failed",
                &format!("Parts of {mount} are still not mirrored (btrfs balance)."),
            );
            return false;
        }
        // A scrub skips what is not committed yet: a file synced just before
        // the disk was back would stay on one disk, and nobody would know.
        if !self.run_program(
            "btrfs",
            &["filesystem", "sync", mount],
            Duration::from_mins(10),
        ) {
            self.env.logger.warn(&format!(
                "btrfs filesystem sync {mount} failed; the scrub waits."
            ));
            return false;
        }
        // The scrub sends its own report.
        if scrub(mount) != 0 {
            return false;
        }
        if self.run_program(
            "btrfs",
            &["device", "stats", "-z", mount],
            Duration::from_mins(2),
        ) {
            let _ = std::fs::remove_file(self.env.paths.state_dir().join("btrfs-accepted"));
        }
        let mut memory = Memory::load(self.env, &fs.uuid);
        memory.check = false;
        memory.tried = None;
        memory.checked = Some(self.env.now);
        if memory.store(self.env, &fs.uuid).is_err() {
            return false;
        }
        let root = self.env.paths.root().join(mount.trim_start_matches('/'));
        let unchecked = unchecked_note(&unchecked_files(&root, &has_no_checksum));
        self.tell(
            Level::Info,
            "AXIOM Btrfs is whole again",
            &format!(
                "{mount}: all devices, mirrored, scrub without errors; the counters start again.{unchecked}"
            ),
        );
        true
    }
}

/// Files without copy-on-write (`chattr +C`) have no checksum: a scrub
/// neither finds nor repairs an old copy on a returned disk (V-391).
#[derive(Debug, Default, PartialEq, Eq)]
struct Unchecked {
    count: u64,
    /// The first few, to name.
    named: Vec<String>,
}

fn has_no_checksum(file: &std::path::Path) -> bool {
    std::fs::File::open(file)
        .ok()
        .and_then(|open| rustix::fs::ioctl_getflags(&open).ok())
        .is_some_and(|flags| flags.contains(rustix::fs::IFlags::NOCOW))
}

fn unchecked_files(root: &std::path::Path, test: &dyn Fn(&std::path::Path) -> bool) -> Unchecked {
    let mut found = Unchecked::default();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            // Of the entry itself: no link is followed, and only a plain
            // file is opened.
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                folders.push(entry.path());
            } else if meta.is_file() && meta.len() > 0 && test(&entry.path()) {
                found.count += 1;
                if found.named.len() < 5 {
                    let path = entry.path();
                    let below = path.strip_prefix(root).unwrap_or(&path);
                    found.named.push(below.display().to_string());
                }
            }
        }
    }
    found
}

fn unchecked_note(found: &Unchecked) -> String {
    if found.count == 0 {
        return String::new();
    }
    format!(
        " But {} file(s) have no checksum (chattr +C): the returned disk may still hold an old copy of them, for example {}.",
        found.count,
        found.named.join(", ")
    )
}

#[cfg(test)]
mod tests;
