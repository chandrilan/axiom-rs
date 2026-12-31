//! `axiom storage rejoin [--dry-run]` (V-379): a member of a Btrfs that
//! dropped out and is back under another name is taken up again. Btrfs does
//! not do that while the file system is mounted, so everything that uses it
//! is stopped, it is unmounted and mounted again, and started again.
//!
//! Only with `BTRFS_REJOIN = true`. Only when every member is back and stayed
//! for a minute, nothing else runs; after a failed try the next one comes an
//! hour later at the earliest, three in a day at most (V-499, V-500). Never a lazy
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
use crate::exec::{Command, Output};
use crate::job::{Env, RunFailure};
use crate::lock::{Locks, MaintenanceLock, Mode};
use crate::notify::{Level, Why};
use crate::services::Managed;
use crate::state::RunState;
use std::fmt::Write as _;
use std::time::Duration;

const FILE: &str = "btrfs-rejoin";
/// Containers outside the service list that a rejoin stopped, one per line,
/// until they run again.
const STOPPED: &str = "btrfs-rejoin-stopped";
/// So long the returned devices must be there without change.
pub const SETTLE: i64 = 60;
/// Between two tries, and how many there are in a [`PAUSE`] (V-500).
const RETRY: i64 = 3600;
const TRIES: usize = 3;
const PAUSE: i64 = 86_400;
const HINT: Why = Why::ActionNeeded("axiom storage rejoin --dry-run");
/// The pause between two tries to mount.
const BETWEEN: Duration = Duration::from_secs(10);

/// `BTRFS_DEGRADED_AFTER_SECONDS` (V-484): so long a late disk has to appear
/// before the file system is mounted `degraded`; read like [`enabled`].
fn degraded_after(paths: &crate::paths::Paths) -> Duration {
    let set = setting(paths, "BTRFS_DEGRADED_AFTER_SECONDS").and_then(|v| v.as_integer());
    let seconds = set.and_then(|v| u64::try_from(v).ok()).unwrap_or(60);
    Duration::from_secs(seconds.clamp(10, 600))
}

fn setting(paths: &crate::paths::Paths, key: &str) -> Option<toml::Value> {
    std::fs::read_to_string(paths.config_dir().join("config.toml"))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|mut table| table.remove(key))
}

/// How a mount came about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mounted {
    Whole,
    /// With `-o degraded`: not every device is there.
    Degraded,
    Not,
}

/// Mounts the `/etc/fstab` entry of `target`, through its mount unit (V-439):
/// systemd does one mount at a time, so none ends up on top of another.
fn mount_fstab(env: &Env<'_>, target: &str, wait: Duration, sleep: &dyn Fn(Duration)) -> Mounted {
    let succeeds = |program: &str, args: &[&str]| {
        env.runner
            .run(&Command::new(program, args, Duration::from_mins(5)))
            .is_ok_and(|out| out.success())
    };
    let there = || succeeds("mountpoint", &["-q", "--", target]);
    // At least one try: it is the one that shows btrfs the mappings.
    for _ in 0..wait.as_secs().div_ceil(BETWEEN.as_secs()).max(1) {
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
                return Mounted::Whole;
            }
            sleep(Duration::from_secs(1));
        }
    }
    // Where udev never calls the devices ready, systemd does not mount at all.
    if there() || succeeds("mount", &["--", target]) {
        Mounted::Whole
    } else if succeeds("mount", &["-o", "degraded", "--", target]) {
        Mounted::Degraded
    } else {
        Mounted::Not
    }
}

/// The Btrfs mount points of `/etc/fstab` and their options.
/// Target, options and source of each.
fn fstab_btrfs(env: &Env<'_>) -> Result<Vec<(String, String, String)>> {
    let args = [
        "-n",
        "--fstab",
        "-t",
        "btrfs",
        "-o",
        "TARGET,OPTIONS,SOURCE",
    ];
    let out = env
        .runner
        .run(&Command::new("findmnt", &args, Duration::from_mins(1)))?;
    // Without a match findmnt ends with 1 and says nothing.
    Ok(out
        .stdout
        .lines()
        .filter_map(|line| {
            let mut part = line.split_whitespace();
            let (target, options) = (part.next()?, part.next()?);
            let source = part.next().unwrap_or_default();
            Some((target.to_owned(), options.to_owned(), source.to_owned()))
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
    let found = fstab_btrfs(env)?;
    // A subvolume of the system's own Btrfs is there whenever `/` is (V-718).
    let system = found.iter().find(|f| f.0 == "/").map(|f| f.2.clone());
    for (target, options, source) in found {
        let listed = |name: &str| options.split(',').any(|o| o == name);
        if target == "/" || !target.starts_with('/') || listed("noauto") {
            continue;
        }
        if !listed("nofail") && system.as_ref() != Some(&source) {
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
        let wait = degraded_after(env.paths);
        let start = Command::new("systemctl", &["start", "--", &target], wait);
        let started = env.runner.run(&start);
        if started.as_ref().is_ok_and(Output::success) {
            env.logger.info(&format!("{target} is mounted."));
            continue;
        }
        // What systemd has waited already counts.
        let spent = started.map_or(Duration::ZERO, |out| out.elapsed);
        let mounted = mount_fstab(env, &target, wait.saturating_sub(spent), sleep);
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
    setting(paths, "BTRFS_REJOIN").and_then(|v| v.as_bool()) == Some(true)
}

/// What is remembered between the runs, per file system.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Memory {
    /// The returned devices and since when exactly these are there.
    devices: String,
    since: Option<i64>,
    /// When the last tries were, within a day.
    tried: Vec<i64>,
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
            tried: value("tried")
                .map(|v| v.split(',').filter_map(|t| t.parse().ok()).collect())
                .unwrap_or_default(),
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
        if !self.tried.is_empty() {
            let tried: Vec<String> = self.tried.iter().map(i64::to_string).collect();
            let _ = writeln!(text, "{prefix}tried={}", tried.join(","));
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

/// V-505: one run at a time works on a file system, from the rejoin to the
/// end of its scrub. `None`: another one does.
///
/// # Errors
/// Fails if the lock file cannot be opened.
pub fn claim(locks: &Locks, uuid: &str) -> Result<Option<crate::lock::Lock>> {
    let short: String = uuid
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    locks.acquire(
        &format!("btrfs-rejoin-{short}"),
        Mode::Exclusive,
        Duration::ZERO,
    )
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
    if memory
        .since
        .is_some_and(|at| crate::timefmt::within(at, env.now, SETTLE))
    {
        return Ok(Step::Wait(format!(
            "{} is back; waiting until it stayed for a minute",
            returned.join(", ")
        )));
    }
    let tries: Vec<i64> = memory
        .tried
        .iter()
        .copied()
        .filter(|at| crate::timefmt::within(*at, env.now, PAUSE))
        .collect();
    if tries.len() >= TRIES {
        return Ok(Step::Wait(
            "three tries in a day were made already".to_owned(),
        ));
    }
    if tries
        .iter()
        .any(|at| crate::timefmt::within(*at, env.now, RETRY))
    {
        return Ok(Step::Wait(
            "the last try was less than an hour ago".to_owned(),
        ));
    }
    if fs.mounts.iter().any(|m| m == "/") {
        return Ok(Step::Wait(
            "it holds the system, which cannot be unmounted; restart the machine".to_owned(),
        ));
    }
    Ok(Step::Rejoin(returned))
}

/// A running container with a mount from one of these file systems.
struct Holder {
    name: String,
    /// Its Compose project, empty without one.
    project: String,
}

/// The running containers with a mount below one of `mounts` (V-498). The
/// mastercontainer of AIO is left out: AIO is stopped and started through it.
fn containers_on(env_runner: &dyn crate::exec::Runner, mounts: &[&str]) -> Option<Vec<Holder>> {
    let docker = |args: &[&str]| {
        env_runner
            .run(&Command::new("docker", args, Duration::from_mins(2)))
            .ok()
            .filter(Output::success)
            .map(|out| out.stdout)
    };
    let ids = docker(&["ps", "-q"])?;
    let ids: Vec<&str> = ids.split_whitespace().collect();
    if ids.is_empty() {
        return Some(Vec::new());
    }
    let mut args = vec![
        "inspect",
        "--format",
        "{{.Name}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{range .Mounts}}{{.Source}};{{end}}",
    ];
    args.extend(ids);
    let text = docker(&args)?;
    Some(
        text.lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, '|');
                let name = fields.next()?.trim_start_matches('/');
                let (project, sources) = (fields.next()?, fields.next()?);
                let on = sources.split(';').any(|source| {
                    // A path through a link leads there all the same.
                    let real = std::fs::canonicalize(source);
                    let real = real.as_deref().unwrap_or(std::path::Path::new(source));
                    mounts.iter().any(|m| real.starts_with(m))
                });
                (on && name != crate::aio::control::MASTER).then(|| Holder {
                    name: name.to_owned(),
                    project: project.to_owned(),
                })
            })
            .collect(),
    )
}

/// `axiom check`: a container on a mirror that no list names (V-498). A rejoin
/// stops it all the same, but nothing else of AXIOM looks after it.
#[must_use]
pub fn unlisted_warnings(
    runner: &dyn crate::exec::Runner,
    chosen: Option<&str>,
    compose: &[String],
) -> Vec<String> {
    let mirrors: Vec<FileSystem> = btrfs::file_systems(runner, chosen)
        .unwrap_or_default()
        .into_iter()
        .filter(|fs| !fs.mounts.iter().any(|m| m == "/"))
        .filter(|fs| btrfs::members(runner, &fs.mount).is_ok_and(|d| d.len() > 1))
        .collect();
    let mounts: Vec<&str> = mirrors
        .iter()
        .flat_map(|fs| fs.mounts.iter().map(String::as_str))
        .collect();
    if mounts.is_empty() {
        return Vec::new();
    }
    let listed: Vec<String> = compose
        .iter()
        .map(|file| crate::services::project_name(file))
        .collect();
    let mut unlisted: Vec<String> = containers_on(runner, &mounts)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| !listed.contains(&c.project) && !c.name.starts_with("nextcloud-aio-"))
        .map(|c| {
            if c.project.is_empty() {
                c.name
            } else {
                c.project
            }
        })
        .collect();
    unlisted.sort();
    unlisted.dedup();
    unlisted
        .iter()
        .map(|name| {
            format!("\"{name}\" has a mount from a Btrfs mirror but is not in the service list: the backup and the nightly run do not stop it.")
        })
        .collect()
}

/// The processes that have one of `devices` mounted, also in a mount namespace
/// of their own.
fn holders(paths: &crate::paths::Paths, devices: &[String]) -> String {
    let mut names = std::collections::BTreeSet::new();
    let proc = paths.root().join("proc");
    for entry in std::fs::read_dir(proc).into_iter().flatten().flatten() {
        let pid = entry.file_name().to_string_lossy().into_owned();
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let read =
            |name: &str| std::fs::read_to_string(entry.path().join(name)).unwrap_or_default();
        let holds = read("mountinfo").lines().any(|line| {
            line.split_once(" - ").is_some_and(|(_, after)| {
                let mut words = after.split_whitespace();
                words.next() == Some("btrfs")
                    && words.next().is_some_and(|s| devices.iter().any(|d| d == s))
            })
        });
        if holds {
            names.insert(format!("{} ({pid})", read("comm").trim()));
        }
    }
    if names.is_empty() {
        "nothing that /proc shows".to_owned()
    } else {
        names.into_iter().take(5).collect::<Vec<_>>().join(", ")
    }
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

    fn stopped_file(&self) -> std::path::PathBuf {
        self.env.paths.state_dir().join(STOPPED)
    }

    /// Stops what the service list does not name but uses the file system.
    fn stop_others(&self, fs: &FileSystem) -> std::result::Result<(), String> {
        let mounts: Vec<&str> = fs.mounts.iter().map(String::as_str).collect();
        let others = containers_on(self.env.runner, &mounts)
            .ok_or_else(|| "the running containers could not be listed".to_owned())?;
        if others.is_empty() {
            return Ok(());
        }
        let names: Vec<&str> = others.iter().map(|c| c.name.as_str()).collect();
        // Noted first: a run that dies must not leave them stopped for good.
        crate::fsutil::write_atomic(&self.stopped_file(), names.join("\n").as_bytes(), 0o600)
            .map_err(|e| e.message().to_owned())?;
        self.env.logger.info(&format!(
            "Stopping containers outside the service list that use the file system: {}.",
            names.join(", ")
        ));
        let mut args = vec!["stop", "--timeout", "300"];
        args.extend(names.iter().copied());
        if self.run_program("docker", &args, Duration::from_mins(20)) {
            Ok(())
        } else {
            Err(format!("{} could not be stopped", names.join(", ")))
        }
    }

    /// Starts what [`Self::stop_others`] stopped, also after a run that died.
    /// The caller holds the maintenance lock. Nothing while a mount is missing:
    /// they would write into an empty folder.
    #[must_use]
    pub fn resume_stopped(&self) -> bool {
        let Ok(names) = std::fs::read_to_string(self.stopped_file()) else {
            return true;
        };
        let mounted = fstab_btrfs(self.env).is_ok_and(|all| {
            all.iter()
                .filter(|(t, o, _)| t.starts_with('/') && !o.split(',').any(|o| o == "noauto"))
                .all(|(t, _, _)| {
                    t == "/"
                        || self.run_program("mountpoint", &["-q", "--", t], Duration::from_mins(1))
                })
        });
        if !mounted {
            return false;
        }
        let mut args = vec!["start"];
        args.extend(names.split_whitespace());
        let started = self.run_program("docker", &args, Duration::from_mins(10));
        if started {
            let _ = std::fs::remove_file(self.stopped_file());
        }
        started
    }

    /// Whether the kernel let the file system go: an unmount that succeeds
    /// does not say so while another mount namespace still has it.
    fn released(&self, uuid: &str) -> bool {
        let dir = self.env.paths.root().join("sys/fs/btrfs").join(uuid);
        (0..30).any(|_| {
            let gone = !dir.exists();
            if !gone {
                (self.sleep)(Duration::from_secs(1));
            }
            gone
        })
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
        memory
            .tried
            .retain(|at| crate::timefmt::within(*at, self.env.now, PAUSE));
        memory.tried.push(self.env.now);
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
        let boot = crate::reboot::boot_id(self.env.paths).unwrap_or_else(|| "unknown".to_owned());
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
        // V-546: AIO and the services stop side by side. What else uses the
        // file system is looked for only afterwards: before, their
        // containers would be among it.
        let stopped = held()
            .map_err(|e| e.message().to_owned())
            .and_then(|held| control.ready_to_stop().map(|()| held))
            .and_then(|held| {
                let (services, aio) = managed
                    .stop_beside(|| control.stop(held))
                    .map_err(|e| e.message().to_owned())?;
                aio?;
                if services {
                    Ok(())
                } else {
                    Err("a service could not be stopped".to_owned())
                }
            })
            .and_then(|()| self.stop_others(fs));
        let mut failure = stopped.err();
        let mut unmounted: Vec<&str> = Vec::new();
        let devices: Vec<String> = btrfs::members(self.env.runner, &fs.mount)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|d| d.path)
            .collect();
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
        if failure.is_none() && !self.released(&fs.uuid) {
            failure = Some(format!(
                "the file system is unmounted, but the kernel still holds it: {}",
                holders(self.env.paths, &devices)
            ));
        }
        phase("rejoin-mount");
        // Also after a failure: what was unmounted has to be there again.
        let mut missing = Vec::new();
        for mount in unmounted.iter().rev() {
            match mount_fstab(self.env, mount, degraded_after(self.env.paths), self.sleep) {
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
        // First: a listed service may need one of them.
        let others = self.resume_stopped();
        let restored = control.restore_all(&mut managed, &mut aio_stopped, held().ok()) && others;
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
                    "{reason}. The services run again; the next try is in an hour at the earliest, three a day at most."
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
        match scrub(mount) {
            0 => {}
            // V-505: another scrub runs. Not a failure; the check stays due.
            crate::pi::EXIT_BUSY => return true,
            _ => return false,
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
        memory.tried.clear();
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
