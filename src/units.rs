//! The systemd units of AXIOM (V-017, V-020, V-021): the tick and the
//! monitor, each a `oneshot` service started by a timer. `axiom setup`
//! writes the files; `axiom setup --enable-timers` also loads and starts
//! them. Cron and the timers must not run side by side.

use crate::error::Result;
use crate::exec::{Command, LogOptions, Runner, run_logged};
use crate::fsutil;
use crate::log::Logger;
use crate::paths::Paths;
use crate::roles::{Role, Roles};
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

/// The program the units start; `self-update` installs it there.
pub const EXE: &str = "/usr/local/bin/axiom";

/// The timers a machine with `roles` has, in the order they are enabled.
/// Every role has the tick and the monitor; the role selects the checks of
/// the monitor (V-085). `web`: the web cockpit is on (V-324).
#[must_use]
pub fn timers(roles: Roles, web: bool) -> Vec<&'static str> {
    let mut timers = vec!["axiom-tick.timer", "axiom-monitor.timer"];
    if mounts(roles) {
        timers.push(MOUNT_UNIT);
    }
    if web {
        timers.extend([
            "axiom-gate.socket",
            "axiom-feed.service",
            "axiom-look.path",
            "axiom-count.service",
        ]);
    }
    timers
}

/// Every unit of the cockpit, in the order they are stopped.
const COCKPIT: [&str; 6] = [
    "axiom-look.path",
    "axiom-look.service",
    "axiom-gate.socket",
    "axiom-gate.service",
    "axiom-feed.service",
    "axiom-count.service",
];

const MOUNT_UNIT: &str = "axiom-mount.service";

/// Whether a machine with `roles` can have a Btrfs mirror (V-529): the Pi has
/// one backup disk, which is off after a restart until a person switches it on.
fn mounts(roles: Roles) -> bool {
    roles.has(Role::Service)
}

/// A mirror with a disk missing is mounted degraded before the containers
/// start, so that they find their data.
const MOUNT: &str = "[Unit]
Description=AXIOM mounts a Btrfs whose disk is missing
After=local-fs.target
Before=docker.service
ConditionPathExists=/etc/axiom/config.toml

[Service]
Type=oneshot
ExecStart=/usr/local/bin/axiom storage mount
TimeoutStartSec=15min

[Install]
WantedBy=multi-user.target
";

/// What happens right now (V-343, V-354): reads as root, writes only to
/// `/run/axiom`, and nobody can talk to it. The rights are for the access
/// logs of other users and the counters of their processes. While somebody
/// looks at the logs of a container it runs `docker logs` (V-384).
const FEED: &str = "[Unit]
Description=AXIOM web cockpit, what happens right now

[Service]
Type=exec
ExecStart=/usr/local/bin/axiom web feed
Restart=on-failure
RestartSec=10
Nice=5
RuntimeDirectory=axiom/live axiom/output
RuntimeDirectoryMode=0755
RuntimeDirectoryPreserve=yes
StateDirectory=axiom/seconds
StateDirectoryMode=0700
ReadWritePaths=/run/axiom
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX
CapabilityBoundingSet=CAP_DAC_READ_SEARCH CAP_SYS_PTRACE
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=read-only
PrivateTmp=yes
PrivateDevices=yes
ProtectClock=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
ProtectControlGroups=yes
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
MemoryMax=256M
TasksMax=64
# Large buffers go back to the system when freed; by default the allocator
# keeps them, and container logs left the service at its limit.
Environment=MALLOC_ARENA_MAX=2 MALLOC_MMAP_THRESHOLD_=131072

[Install]
WantedBy=multi-user.target
";

/// Reads the counting table of the firewall for the live feed (V-728). Its one
/// right is the network administration that needs, and nobody can talk to it.
const COUNT: &str = "[Unit]
Description=AXIOM web cockpit, counts internet and home network

[Service]
Type=exec
ExecStart=/usr/local/bin/axiom web count
Restart=on-failure
RestartSec=10
Nice=5
RuntimeDirectory=axiom/count
RuntimeDirectoryMode=0755
RuntimeDirectoryPreserve=yes
RestrictAddressFamilies=AF_UNIX AF_NETLINK
CapabilityBoundingSet=CAP_NET_ADMIN
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectClock=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
MemoryMax=64M
TasksMax=16

[Install]
WantedBy=multi-user.target
";

/// The second lock (V-328). It has no rights, no network and sees nothing
/// of the system but what root wrote for the page; the socket is its
/// standard input.
const GATE: &str = "[Unit]
Description=AXIOM web cockpit, second lock
Wants=axiom-feed.service
After=axiom-feed.service

[Service]
ExecStart=/usr/local/bin/axiom web gate
StandardInput=socket
StandardOutput=journal
StandardError=journal
DynamicUser=yes
StateDirectory=axiom-gate
StateDirectoryMode=0700
RuntimeDirectory=axiom-gate
RuntimeDirectoryMode=0700
UMask=0077
LoadCredential=gate:/var/lib/axiom/web-gate.json
BindReadOnlyPaths=-/run/axiom/live:/run/axiom-web/live -/run/axiom/output:/run/axiom-web/output -/var/lib/axiom/web-search:/run/axiom-web/search
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX
CapabilityBoundingSet=
ProtectSystem=strict
ProtectHome=yes
ProtectProc=invisible
ProtectClock=yes
ProtectKernelLogs=yes
ProtectKernelModules=yes
ProtectKernelTunables=yes
ProtectControlGroups=yes
PrivateDevices=yes
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
MemoryMax=384M
TasksMax=80
# Large buffers go back to the system when freed; by default the allocator
# keeps them, and container logs left the service at its limit.
Environment=MALLOC_ARENA_MAX=2 MALLOC_MMAP_THRESHOLD_=131072
";

/// V-536: somebody opened the cockpit after a pause; the second lock notes it.
const LOOK_PATH: &str = "[Unit]
Description=AXIOM web cockpit, somebody opened it

[Path]
PathChanged=/run/axiom-gate/wake

[Install]
WantedBy=paths.target
";

const GATE_SOCKET: &str = "[Unit]
Description=AXIOM web cockpit, second lock (socket for the reverse proxy)

[Socket]
ListenStream=/var/lib/axiom/web-socket/gate.sock
SocketMode=0600
DirectoryMode=0755

[Install]
WantedBy=sockets.target
";

fn service(description: &str, command: &str, timeout: u32, quiet: bool) -> String {
    let mut text = format!(
        "[Unit]\nDescription={description}\n\n[Service]\nType=oneshot\nExecStart={EXE} {command}\nTimeoutStartSec={timeout}\n"
    );
    if quiet {
        // The tick starts jobs with 'setsid -f'; they must survive the end
        // of the tick, and the journal should not say "Starting/Finished"
        // every minute.
        text.push_str("KillMode=process\nLogLevelMax=notice\n");
    }
    text
}

fn timer(description: &str, boot: bool, calendar: &str) -> String {
    let mut text = format!("[Unit]\nDescription={description}\n\n[Timer]\n");
    if boot {
        // One run soon after the boot: the tick sees the new boot and
        // starts the boot recovery at once (V-020).
        text.push_str("OnBootSec=10s\n");
    }
    let _ = write!(
        text,
        "OnCalendar={calendar}\nAccuracySec=1s\n\n[Install]\nWantedBy=timers.target\n"
    );
    text
}

/// The unit files of a machine with `roles`: name and text.
#[must_use]
pub fn files(roles: Roles, web: bool) -> Vec<(&'static str, String)> {
    let mut files = vec![
        (
            "axiom-tick.service",
            service(
                "AXIOM tick (starts the scheduled jobs that are due)",
                "tick",
                120,
                true,
            ),
        ),
        (
            "axiom-tick.timer",
            timer("AXIOM tick every minute", true, "minutely"),
        ),
    ];
    {
        files.push((
            "axiom-monitor.service",
            service(
                "AXIOM monitor (read-only checks)",
                "monitor run",
                300,
                false,
            ),
        ));
        files.push((
            "axiom-monitor.timer",
            timer("AXIOM monitor every 10 minutes", false, "*:0/10"),
        ));
    }
    if mounts(roles) {
        files.push((MOUNT_UNIT, MOUNT.to_owned()));
    }
    if web {
        files.push(("axiom-feed.service", FEED.to_owned()));
        files.push(("axiom-gate.service", GATE.to_owned()));
        files.push(("axiom-gate.socket", GATE_SOCKET.to_owned()));
        files.push((
            "axiom-look.service",
            service(
                "AXIOM web cockpit, the page for who just opened it",
                "web update",
                120,
                true,
            ),
        ));
        files.push(("axiom-look.path", LOOK_PATH.to_owned()));
        files.push(("axiom-count.service", COUNT.to_owned()));
    }
    files
}

/// Units of an older version: the cockpit is a job of the schedule now (V-332).
const OLD: [&str; 2] = ["axiom-web.timer", "axiom-web.service"];

fn directory(paths: &Paths) -> std::path::PathBuf {
    paths.root().join("etc/systemd/system")
}

/// Writes the unit files that are missing or differ; returns whether
/// anything changed.
///
/// # Errors
/// A file cannot be written.
pub fn write(paths: &Paths, logger: &Logger, roles: Roles, web: bool) -> Result<bool> {
    let dir = directory(paths);
    fs::create_dir_all(&dir)?;
    let mut changed = false;
    if !mounts(roles) {
        // The unit and the link that enabled it, written before (V-529).
        for file in [
            dir.join(MOUNT_UNIT),
            dir.join("multi-user.target.wants").join(MOUNT_UNIT),
        ] {
            if fs::symlink_metadata(&file).is_ok() {
                fs::remove_file(&file)?;
                logger.info(&format!("{}: removed.", file.display()));
                changed = true;
            }
        }
    }
    for (name, text) in files(roles, web) {
        let file = dir.join(name);
        if fs::read_to_string(&file).is_ok_and(|current| current == text) {
            continue;
        }
        fsutil::write_atomic(&file, text.as_bytes(), 0o644)?;
        logger.info(&format!("{}: written.", file.display()));
        changed = true;
    }
    Ok(changed)
}

/// The unit files that are not in place (for `axiom check`).
#[must_use]
pub fn missing(paths: &Paths, roles: Roles, web: bool) -> Vec<&'static str> {
    let dir = directory(paths);
    files(roles, web)
        .into_iter()
        .filter(|(name, text)| !fs::read_to_string(dir.join(name)).is_ok_and(|c| c == *text))
        .map(|(name, _)| name)
        .collect()
}

/// V-776: what is left of a cockpit that is switched off.
fn left_over(paths: &Paths, web: bool) -> Vec<&'static str> {
    let dir = directory(paths);
    COCKPIT
        .into_iter()
        .filter(|name| !web && dir.join(name).exists())
        // A file that cannot be read says nothing about the cockpit.
        .filter(|_| crate::web::settings_of(paths).is_ok())
        .collect()
}

/// A warning if the cockpit is switched off and its units are still there.
#[must_use]
pub fn cockpit_warning(paths: &Paths, web: bool) -> Option<String> {
    let left = left_over(paths, web);
    (!left.is_empty()).then(|| {
        format!(
            "The web cockpit is switched off ([web] enabled in config.toml), but its units are still there: {}. 'sudo axiom setup --enable-timers' stops and removes them.",
            left.join(", ")
        )
    })
}

/// A warning for every timer that is not enabled (V-047): no run at all.
#[must_use]
pub fn timer_warnings(runner: &dyn Runner, roles: Roles, web: bool) -> Vec<String> {
    let mut found = Vec::new();
    for timer in timers(roles, web) {
        let command = Command::new("systemctl", &["is-enabled", timer], Duration::from_secs(20));
        let enabled = runner
            .run(&command)
            .is_ok_and(|o| o.success() && o.stdout.trim() == "enabled");
        if !enabled {
            found.push(format!(
                "{timer} is not enabled; run 'axiom setup --enable-timers'."
            ));
        }
    }
    found
}

/// V-313: Debian's own updater next to `storage-apt`: two programs that hold
/// the apt lock and update at different times. `None` if the job is off.
#[must_use]
pub fn second_updater(runner: &dyn Runner, paths: &Paths) -> Option<String> {
    const UNITS: [&str; 2] = ["unattended-upgrades.service", "apt-daily-upgrade.timer"];
    let schedule = crate::tick::conf::Config::load(paths);
    let job = schedule.find("storage-apt")?;
    if matches!(job.expr, crate::schedule::Expr::Off) {
        return None;
    }
    let enabled: Vec<&str> = UNITS
        .into_iter()
        .filter(|unit| {
            let command = Command::new("systemctl", &["is-enabled", unit], Duration::from_secs(20));
            runner
                .run(&command)
                .is_ok_and(|o| o.success() && o.stdout.trim() == "enabled")
        })
        .collect();
    (!enabled.is_empty()).then(|| {
        let units = enabled.join(" ");
        format!(
            "Debian updates apt as well, next to the job storage-apt; switch it off: sudo systemctl disable --now {units}"
        )
    })
}

/// Starts the services of the cockpit that run anew. Sessions stay.
const RENEW: [&str; 4] = [
    "try-restart",
    "axiom-feed.service",
    "axiom-gate.service",
    "axiom-count.service",
];

/// Makes systemd read unit files that `setup` changed after an update:
/// without it the old limits and settings count until the next boot.
pub fn take_up(runner: &dyn Runner, logger: &Logger, web: bool) {
    let steps = [&["daemon-reload"][..], &RENEW];
    for args in &steps[..if web { 2 } else { 1 }] {
        let command = Command::new("systemctl", args, Duration::from_mins(1));
        if !runner.run(&command).is_ok_and(|out| out.success()) {
            logger.warn(&format!(
                "\"systemctl {}\" failed: the changed units count only after it or a restart.",
                args.join(" ")
            ));
            return;
        }
    }
}

/// A unit that a newer version added to a cockpit that is already switched
/// on, which `setup` after an update has to start itself (V-536): without
/// `--enable-timers` nothing else would.
pub fn enable_added(runner: &dyn Runner, logger: &Logger, web: bool) {
    let systemctl = |args: &[&str]| {
        let command = Command::new("systemctl", args, Duration::from_mins(1));
        runner.run(&command).ok()
    };
    let enabled = |unit: &str| {
        systemctl(&["is-enabled", unit])
            .is_some_and(|o| o.success() && o.stdout.trim() == "enabled")
    };
    if !web || !enabled("axiom-gate.socket") {
        return;
    }
    for unit in ["axiom-look.path", "axiom-count.service"] {
        if enabled(unit) {
            continue;
        }
        let done = [&["daemon-reload"][..], &["enable", "--now", unit]]
            .iter()
            .all(|args| systemctl(args).is_some_and(|o| o.success()));
        if done {
            logger.info(&format!("{unit}: enabled."));
        } else {
            logger.warn(&format!(
                "{unit} could not be enabled; run 'axiom setup --enable-timers'."
            ));
        }
    }
}

/// Removes units of older versions, `daemon-reload`, then `enable --now` for the timers.
///
/// # Errors
/// A `systemctl` call fails.
pub fn enable(
    paths: &Paths,
    runner: &dyn Runner,
    logger: &Logger,
    roles: Roles,
    web: bool,
) -> Result<()> {
    let step = |args: &[&str]| -> Result<()> {
        let command = Command::new("systemctl", args, Duration::from_mins(1));
        let out = run_logged(runner, logger, &command, LogOptions::default())?;
        if out.success() {
            Ok(())
        } else {
            Err(crate::error::Error::failure(format!(
                "'systemctl {}' failed.",
                args.join(" ")
            )))
        }
    };
    let dir = directory(paths);
    if OLD.iter().any(|name| dir.join(name).exists()) {
        step(&["disable", "--now", OLD[0]])?;
        for name in OLD {
            if dir.join(name).exists() {
                fs::remove_file(dir.join(name))?;
            }
            logger.info(&format!("{}: removed.", dir.join(name).display()));
        }
    }
    let left = left_over(paths, web);
    if !left.is_empty() {
        let mut args = vec!["disable", "--now"];
        args.extend(&left);
        step(&args)?;
        for name in left {
            fs::remove_file(dir.join(name))?;
            logger.info(&format!("{}: removed.", dir.join(name).display()));
        }
    }
    step(&["daemon-reload"])?;
    if !mounts(roles) {
        // A failed start of the removed unit would stay listed until a boot.
        // It fails where there never was such a unit, which is fine.
        let args = ["reset-failed", MOUNT_UNIT];
        let _ = runner.run(&Command::new("systemctl", &args, Duration::from_mins(1)));
    }
    // V-396: one unit that does not start must not keep the others off.
    let timers = timers(roles, web);
    let failed: Vec<&str> = timers
        .iter()
        .copied()
        .filter(|unit| step(&["enable", "--now", unit]).is_err())
        .collect();
    if web {
        // They run already, perhaps with the units of before. Sessions stay.
        step(&RENEW)?;
    }
    if !failed.is_empty() {
        return Err(crate::error::Error::failure(format!(
            "These units could not be enabled and started (all others are): {}. See 'systemctl status UNIT'.",
            failed.join(", ")
        )));
    }
    logger.info(&format!(
        "The timers {} are enabled and started.",
        timers.join(" and ")
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::Output;
    use crate::testing::Bench;

    #[test]
    fn services_that_read_logs_give_memory_back() {
        for unit in [FEED, GATE] {
            assert!(
                unit.contains("\nEnvironment=MALLOC_ARENA_MAX=2 MALLOC_MMAP_THRESHOLD_=131072\n")
            );
        }
    }

    #[test]
    fn the_tick_unit_keeps_started_jobs_alive_and_the_journal_quiet() {
        let all = files(Roles::ALL, false);
        let tick = &all[0].1;
        assert!(tick.contains("ExecStart=/usr/local/bin/axiom tick\n"));
        assert!(tick.contains("KillMode=process\nLogLevelMax=notice\n"));
        assert!(tick.contains("TimeoutStartSec=120\n"));
        assert!(
            all[1]
                .1
                .contains("OnBootSec=10s\nOnCalendar=minutely\nAccuracySec=1s\n")
        );
        assert!(all[3].1.contains("OnCalendar=*:0/10\n"));
        assert!(!all[3].1.contains("OnBootSec"));
    }

    #[test]
    fn the_files_are_written_once_and_found_in_place() {
        let b = Bench::new();
        assert_eq!(missing(&b.paths, Roles::ALL, false).len(), 5);
        assert!(write(&b.paths, &b.logger, Roles::ALL, false).unwrap());
        assert!(missing(&b.paths, Roles::ALL, false).is_empty());
        assert!(!write(&b.paths, &b.logger, Roles::ALL, false).unwrap());
        assert!(
            b.read("etc/systemd/system/axiom-monitor.service")
                .contains("monitor run")
        );
    }

    #[test]
    fn the_pi_has_no_mount_unit_and_setup_removes_an_old_one() {
        let b = Bench::new();
        let pi = Roles::of(&[Role::Storage]);
        write(&b.paths, &b.logger, Roles::ALL, false).unwrap();
        b.write(
            "etc/systemd/system/multi-user.target.wants/axiom-mount.service",
            "",
        );
        assert!(write(&b.paths, &b.logger, pi, false).unwrap());
        for place in ["", "multi-user.target.wants/"] {
            let file = directory(&b.paths).join(format!("{place}{MOUNT_UNIT}"));
            assert!(!file.exists(), "{}", file.display());
        }
        assert!(missing(&b.paths, pi, false).is_empty());
        assert!(!timers(pi, false).contains(&MOUNT_UNIT));
    }

    #[test]
    fn enabling_reloads_first_and_starts_both_timers() {
        let b = Bench::new();
        for line in [
            "systemctl daemon-reload",
            "systemctl enable --now axiom-tick.timer",
            "systemctl enable --now axiom-monitor.timer",
            "systemctl enable --now axiom-mount.service",
        ] {
            b.runner.route(line, Output::exited(0, "", ""));
        }
        enable(&b.paths, b.runner.as_ref(), &b.logger, Roles::ALL, false).unwrap();
        let calls: Vec<String> = b.runner.calls().iter().map(Command::display).collect();
        assert_eq!(calls[0], "systemctl daemon-reload");
        assert_eq!(calls.len(), 4);
    }

    #[test]
    fn a_unit_that_does_not_start_does_not_stop_the_rest() {
        let b = Bench::new();
        for line in [
            "systemctl daemon-reload",
            "systemctl enable --now axiom-monitor.timer",
            "systemctl enable --now axiom-mount.service",
        ] {
            b.runner.route(line, Output::exited(0, "", ""));
        }
        b.runner.route(
            "systemctl enable --now axiom-tick.timer",
            Output::exited(1, "", "broken unit"),
        );
        let error = enable(&b.paths, b.runner.as_ref(), &b.logger, Roles::ALL, false).unwrap_err();
        assert!(error.message().contains("axiom-tick.timer"));
        assert!(!error.message().contains("axiom-monitor.timer"));
        assert_eq!(b.runner.calls().len(), 4);
    }

    #[test]
    fn a_unit_added_to_a_running_cockpit_is_enabled_by_setup() {
        let b = crate::testing::Bench::new();
        b.route("systemctl is-enabled axiom-gate.socket", "enabled\n");
        b.route("systemctl is-enabled axiom-look.path", "disabled\n");
        b.route("systemctl daemon-reload", "");
        enable_added(b.runner.as_ref(), &b.logger, true);
        let calls: Vec<String> = b.runner.calls().iter().map(Command::display).collect();
        assert!(
            calls
                .iter()
                .any(|c| c == "systemctl enable --now axiom-look.path"),
            "{calls:?}"
        );
        // Without the cockpit nothing is asked at all.
        let asked = b.runner.calls().len();
        enable_added(b.runner.as_ref(), &b.logger, false);
        assert_eq!(b.runner.calls().len(), asked);
    }

    #[test]
    fn changed_units_are_read_anew_before_their_services_start_anew() {
        let b = Bench::new();
        let restart =
            "systemctl try-restart axiom-feed.service axiom-gate.service axiom-count.service";
        b.route("systemctl daemon-reload", "");
        b.route(restart, "");
        let calls = || -> Vec<String> { b.runner.calls().iter().map(Command::display).collect() };
        take_up(b.runner.as_ref(), &b.logger, true);
        assert_eq!(calls(), ["systemctl daemon-reload", restart]);
        // Without the cockpit there is nothing to start anew.
        take_up(b.runner.as_ref(), &b.logger, false);
        assert_eq!(calls().len(), 3);
    }

    #[test]
    fn the_second_lock_has_units_only_with_the_cockpit() {
        assert_eq!(files(Roles::ALL, false).len(), 5);
        assert_eq!(files(Roles::ALL, false)[4].0, MOUNT_UNIT);
        let all = files(Roles::ALL, true);
        assert_eq!(all[5].0, "axiom-feed.service");
        assert_eq!(all[6].0, "axiom-gate.service");
        assert_eq!(
            timers(Roles::ALL, true)[3..],
            [
                "axiom-gate.socket",
                "axiom-feed.service",
                "axiom-look.path",
                "axiom-count.service"
            ]
        );
        assert!(LOOK_PATH.contains(crate::web::WAKE));
        assert!(FEED.contains(&format!("ExecStart={EXE} web feed\n")));
        // The folders the second lock reads are the ones that are written.
        for name in ["live", "output"] {
            assert!(GATE.contains(&format!(
                "-/run/axiom/{name}:{}/{name}",
                crate::web::gate::live::PLACE
            )));
            assert!(FEED.contains(&format!("axiom/{name}")));
        }
        assert!(GATE.contains(&format!("ExecStart={EXE} web gate\n")));
    }

    #[test]
    fn the_old_timer_of_the_cockpit_is_stopped_and_removed() {
        let b = Bench::new();
        for name in OLD {
            b.write(&format!("etc/systemd/system/{name}"), "[Unit]\n");
        }
        for line in [
            "systemctl disable --now axiom-web.timer",
            "systemctl daemon-reload",
            "systemctl enable --now axiom-tick.timer",
            "systemctl enable --now axiom-monitor.timer",
            "systemctl enable --now axiom-mount.service",
        ] {
            b.runner.route(line, Output::exited(0, "", ""));
        }
        for _ in 0..2 {
            let (runner, roles) = (b.runner.as_ref(), Roles::ALL);
            enable(&b.paths, runner, &b.logger, roles, false).unwrap();
        }
        let calls: Vec<String> = b.runner.calls().iter().map(Command::display).collect();
        assert_eq!(calls[0], "systemctl disable --now axiom-web.timer");
        assert_eq!(calls.iter().filter(|c| c.contains("disable")).count(), 1);
        for name in OLD {
            assert!(!directory(&b.paths).join(name).exists());
        }
    }

    #[test]
    fn a_cockpit_that_is_switched_off_is_named_stopped_and_removed() {
        // V-776.
        let b = Bench::new();
        write(&b.paths, &b.logger, Roles::ALL, true).unwrap();
        assert_eq!(cockpit_warning(&b.paths, true), None);
        b.write("etc/axiom/config.toml", "[web\n");
        assert_eq!(cockpit_warning(&b.paths, false), None);
        b.write("etc/axiom/config.toml", "ROLES = [\"service-node\"]\n");
        let text = cockpit_warning(&b.paths, false).unwrap();
        // Every unit that `files` knows only with the cockpit.
        let plain = files(Roles::ALL, false);
        for (name, _) in files(Roles::ALL, true) {
            let own = plain.iter().any(|(other, _)| *other == name);
            assert_eq!(text.contains(name), !own, "{name}");
        }
        let stop = format!("systemctl disable --now {}", COCKPIT.join(" "));
        for line in [
            &stop,
            "systemctl daemon-reload",
            "systemctl enable --now axiom-tick.timer",
            "systemctl enable --now axiom-monitor.timer",
            "systemctl enable --now axiom-mount.service",
        ] {
            b.runner.route(line, Output::exited(0, "", ""));
        }
        enable(&b.paths, b.runner.as_ref(), &b.logger, Roles::ALL, false).unwrap();
        assert_eq!(b.runner.calls()[0].display(), stop);
        assert_eq!(cockpit_warning(&b.paths, false), None);
        assert!(missing(&b.paths, Roles::ALL, false).is_empty());
    }

    #[test]
    fn a_timer_that_is_not_enabled_is_warned_about() {
        let b = Bench::new();
        b.runner.route(
            "systemctl is-enabled axiom-tick.timer",
            Output::exited(0, "enabled\n", ""),
        );
        b.runner.route(
            "systemctl is-enabled axiom-monitor.timer",
            Output::exited(1, "disabled\n", ""),
        );
        b.runner.route(
            "systemctl is-enabled axiom-mount.service",
            Output::exited(0, "enabled\n", ""),
        );
        let found = timer_warnings(b.runner.as_ref(), Roles::ALL, false);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("axiom-monitor.timer is not enabled"));
    }

    #[test]
    fn a_second_apt_updater_is_warned_about_while_storage_apt_runs() {
        let b = Bench::new();
        b.write("etc/axiom/config.toml", "ROLES = [\"storage-node\"]\n");
        for unit in ["unattended-upgrades.service", "apt-daily-upgrade.timer"] {
            b.runner.route(
                &format!("systemctl is-enabled {unit}"),
                Output::exited(0, "enabled\n", ""),
            );
        }
        let text = second_updater(b.runner.as_ref(), &b.paths).unwrap();
        assert!(
            text.ends_with("disable --now unattended-upgrades.service apt-daily-upgrade.timer"),
            "{text}"
        );
        b.runner.route(
            "systemctl is-enabled unattended-upgrades.service",
            Output::exited(1, "masked\n", ""),
        );
        let text = second_updater(b.runner.as_ref(), &b.paths).unwrap();
        assert!(text.ends_with("--now apt-daily-upgrade.timer"), "{text}");
        // The job is off: on a server, or switched off by hand.
        b.write("etc/axiom/config.toml", "ROLES = [\"service-node\"]\n");
        assert_eq!(second_updater(b.runner.as_ref(), &b.paths), None);
    }

    #[test]
    fn a_failed_systemctl_call_is_an_error() {
        let b = Bench::new();
        b.runner
            .route("systemctl daemon-reload", Output::exited(1, "", "no"));
        let runner = b.runner.as_ref();
        assert!(enable(&b.paths, runner, &b.logger, Roles::ALL, false).is_err());
    }
}
