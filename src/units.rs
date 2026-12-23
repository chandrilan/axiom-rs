//! The systemd units of AXIOM (V-017, V-020, V-021): the tick and the
//! monitor, each a `oneshot` service started by a timer. `axiom setup`
//! writes the files; `axiom setup --enable-timers` also loads and starts
//! them. Cron and the timers must not run side by side.

use crate::error::Result;
use crate::exec::{Command, LogOptions, Runner, run_logged};
use crate::fsutil;
use crate::log::Logger;
use crate::paths::Paths;
use crate::roles::Roles;
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

/// The program the units start; `self-update` installs it there.
pub const EXE: &str = "/usr/local/bin/axiom";

/// The timers a machine with `roles` has, in the order they are enabled.
/// Every role has the tick and the monitor; the role selects the checks of
/// the monitor (V-085). `web`: the web cockpit is on (V-324).
#[must_use]
pub fn timers(_roles: Roles, web: bool) -> Vec<&'static str> {
    let mut timers = vec!["axiom-tick.timer", "axiom-monitor.timer"];
    if web {
        timers.extend(["axiom-web.timer", "axiom-gate.socket"]);
    }
    timers
}

/// The second lock (V-328). It has no rights, no network and sees nothing
/// of the system; the socket is its standard input.
const GATE: &str = "[Unit]
Description=AXIOM web cockpit, second lock

[Service]
ExecStart=/usr/local/bin/axiom web gate
StandardInput=socket
StandardOutput=journal
StandardError=journal
DynamicUser=yes
StateDirectory=axiom-gate
StateDirectoryMode=0700
UMask=0077
LoadCredential=gate:/var/lib/axiom/web-gate.json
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
MemoryMax=64M
TasksMax=40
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
pub fn files(_roles: Roles, web: bool) -> Vec<(&'static str, String)> {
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
    if web {
        let mut text = service(
            "AXIOM web cockpit (page and data)",
            "web update",
            120,
            false,
        );
        // Every minute: no "Starting/Finished", and never in the way of a job.
        text.push_str("LogLevelMax=notice\nNice=10\nIOSchedulingClass=idle\n");
        files.push(("axiom-web.service", text));
        files.push((
            "axiom-web.timer",
            timer("AXIOM web cockpit every minute", false, "*:*:20"),
        ));
        files.push(("axiom-gate.service", GATE.to_owned()));
        files.push(("axiom-gate.socket", GATE_SOCKET.to_owned()));
    }
    files
}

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

/// `daemon-reload`, then `enable --now` for the timers.
///
/// # Errors
/// A `systemctl` call fails.
pub fn enable(runner: &dyn Runner, logger: &Logger, roles: Roles, web: bool) -> Result<()> {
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
    step(&["daemon-reload"])?;
    let timers = timers(roles, web);
    for timer in &timers {
        step(&["enable", "--now", timer])?;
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
        assert_eq!(missing(&b.paths, Roles::ALL, false).len(), 4);
        assert!(write(&b.paths, &b.logger, Roles::ALL, false).unwrap());
        assert!(missing(&b.paths, Roles::ALL, false).is_empty());
        assert!(!write(&b.paths, &b.logger, Roles::ALL, false).unwrap());
        assert!(
            b.read("etc/systemd/system/axiom-monitor.service")
                .contains("monitor run")
        );
    }

    #[test]
    fn enabling_reloads_first_and_starts_both_timers() {
        let b = Bench::new();
        for line in [
            "systemctl daemon-reload",
            "systemctl enable --now axiom-tick.timer",
            "systemctl enable --now axiom-monitor.timer",
        ] {
            b.runner.route(line, Output::exited(0, "", ""));
        }
        enable(b.runner.as_ref(), &b.logger, Roles::ALL, false).unwrap();
        let calls: Vec<String> = b.runner.calls().iter().map(Command::display).collect();
        assert_eq!(calls[0], "systemctl daemon-reload");
        assert_eq!(calls.len(), 3);
    }

    #[test]
    fn the_web_cockpit_has_its_own_timer_only_when_it_is_on() {
        assert_eq!(files(Roles::ALL, false).len(), 4);
        let all = files(Roles::ALL, true);
        assert_eq!(all[4].0, "axiom-web.service");
        assert!(
            all[4]
                .1
                .contains("ExecStart=/usr/local/bin/axiom web update\n")
        );
        assert!(all[5].1.contains("OnCalendar=*:*:20\n"));
        assert_eq!(
            timers(Roles::ALL, true)[2..],
            ["axiom-web.timer", "axiom-gate.socket"]
        );
        assert!(GATE.contains(&format!("ExecStart={EXE} web gate\n")));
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
        assert!(enable(b.runner.as_ref(), &b.logger, Roles::ALL, false).is_err());
    }
}
