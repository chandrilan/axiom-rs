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
/// Every role has the tick; the monitor watches the services of a
/// service-node.
#[must_use]
pub fn timers(roles: Roles) -> Vec<&'static str> {
    let mut timers = vec!["axiom-tick.timer"];
    if roles.has(Role::Service) {
        timers.push("axiom-monitor.timer");
    }
    timers
}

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
pub fn files(roles: Roles) -> Vec<(&'static str, String)> {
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
    if roles.has(Role::Service) {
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
    files
}

/// The names of the AXIOM units that belong to no role of this machine but
/// to a role of another one (V-087): a leftover of an earlier setup.
#[must_use]
pub fn foreign(roles: Roles) -> Vec<&'static str> {
    let own: Vec<&str> = files(roles).iter().map(|(name, _)| *name).collect();
    files(Roles::ALL)
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| !own.contains(name))
        .collect()
}

/// The foreign units whose file is still there (for `axiom check`).
#[must_use]
pub fn foreign_present(paths: &Paths, roles: Roles) -> Vec<&'static str> {
    let dir = directory(paths);
    foreign(roles)
        .into_iter()
        .filter(|name| dir.join(name).exists())
        .collect()
}

fn is_timer(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|ext| ext == "timer")
}

/// Stops, disables and deletes the units of other roles (V-087): timers
/// first, so that they cannot start the service again. Returns the names
/// that were removed.
///
/// # Errors
/// A file cannot be removed.
pub fn remove_foreign(
    paths: &Paths,
    runner: &dyn Runner,
    logger: &Logger,
    roles: Roles,
) -> Result<Vec<&'static str>> {
    let dir = directory(paths);
    let mut gone = Vec::new();
    let mut names = foreign_present(paths, roles);
    names.sort_by_key(|name| !is_timer(name));
    for name in names {
        for action in ["stop", "disable"] {
            let command = Command::new("systemctl", &[action, name], Duration::from_mins(1));
            // A unit that is not loaded is no problem: the file goes anyway.
            let _ = run_logged(runner, logger, &command, LogOptions::default());
        }
        fs::remove_file(dir.join(name))?;
        logger.info(&format!(
            "{}: removed (belongs to no role of this machine).",
            dir.join(name).display()
        ));
        gone.push(name);
    }
    if !gone.is_empty() {
        let command = Command::new("systemctl", &["daemon-reload"], Duration::from_mins(1));
        let _ = run_logged(runner, logger, &command, LogOptions::default());
    }
    Ok(gone)
}

fn directory(paths: &Paths) -> std::path::PathBuf {
    paths.root().join("etc/systemd/system")
}

/// Writes the unit files that are missing or differ; returns whether
/// anything changed.
///
/// # Errors
/// A file cannot be written.
pub fn write(paths: &Paths, logger: &Logger, roles: Roles) -> Result<bool> {
    let dir = directory(paths);
    fs::create_dir_all(&dir)?;
    let mut changed = false;
    for (name, text) in files(roles) {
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
pub fn missing(paths: &Paths, roles: Roles) -> Vec<&'static str> {
    let dir = directory(paths);
    files(roles)
        .into_iter()
        .filter(|(name, text)| !fs::read_to_string(dir.join(name)).is_ok_and(|c| c == *text))
        .map(|(name, _)| name)
        .collect()
}

/// Warnings about the switch from cron to the timers (V-047): a timer that
/// is not enabled, or an AXIOM line that is still in a crontab (both would
/// mean no run at all, or two runs at once).
#[must_use]
pub fn switch_warnings(paths: &Paths, runner: &dyn Runner, roles: Roles) -> Vec<String> {
    let mut found = Vec::new();
    for timer in timers(roles) {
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
    let mut crontabs = vec![paths.root().join("var/spool/cron/crontabs/root")];
    if let Ok(entries) = fs::read_dir(paths.cron_dir()) {
        crontabs.extend(entries.flatten().map(|e| e.path()));
    }
    for file in crontabs {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let live = text.lines().any(|line| {
            let line = line.trim();
            !line.starts_with('#')
                && [" tick", " monitor run", " boot recover"]
                    .iter()
                    .any(|word| line.contains(&format!("axiom{word}")))
        });
        if live {
            found.push(format!(
                "{} still runs AXIOM; remove those lines when the timers are enabled (no double operation).",
                file.display()
            ));
        }
    }
    found
}

/// `daemon-reload`, then `enable --now` for both timers.
///
/// # Errors
/// A `systemctl` call fails.
pub fn enable(runner: &dyn Runner, logger: &Logger, roles: Roles) -> Result<()> {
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
    let timers = timers(roles);
    for timer in &timers {
        step(&["enable", "--now", timer])?;
    }
    logger.info(&format!(
        "The timers {} are enabled and started. Remove the AXIOM lines from the root crontab now.",
        timers.join(" and ")
    ));
    Ok(())
}

#[cfg(test)]
mod foreign_tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn units_of_other_roles_are_found_and_removed_timer_first() {
        let b = Bench::new();
        write(&b.paths, &b.logger, Roles::ALL).unwrap();
        let storage = Roles::of(&[Role::Storage]);
        let found = foreign_present(&b.paths, storage);
        assert_eq!(foreign(storage), found);
        assert!(found.contains(&"axiom-monitor.timer"));
        assert!(foreign_present(&b.paths, Roles::ALL).is_empty());
        let removed = remove_foreign(&b.paths, b.runner.as_ref(), &b.logger, storage).unwrap();
        assert_eq!(removed.len(), found.len());
        assert!(is_timer(removed[0]), "{removed:?}");
        assert!(foreign_present(&b.paths, storage).is_empty());
        assert!(missing(&b.paths, storage).is_empty(), "own units stay");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::Output;
    use crate::testing::Bench;

    #[test]
    fn the_tick_unit_keeps_started_jobs_alive_and_the_journal_quiet() {
        let all = files(Roles::ALL);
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
        assert_eq!(missing(&b.paths, Roles::ALL).len(), 4);
        assert!(write(&b.paths, &b.logger, Roles::ALL).unwrap());
        assert!(missing(&b.paths, Roles::ALL).is_empty());
        assert!(!write(&b.paths, &b.logger, Roles::ALL).unwrap());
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
        enable(b.runner.as_ref(), &b.logger, Roles::ALL).unwrap();
        let calls: Vec<String> = b.runner.calls().iter().map(Command::display).collect();
        assert_eq!(calls[0], "systemctl daemon-reload");
        assert_eq!(calls.len(), 3);
    }

    #[test]
    fn the_switch_is_checked_for_missing_timers_and_old_cron_lines() {
        let b = Bench::new();
        b.runner.route(
            "systemctl is-enabled axiom-tick.timer",
            Output::exited(0, "enabled\n", ""),
        );
        b.runner.route(
            "systemctl is-enabled axiom-monitor.timer",
            Output::exited(1, "disabled\n", ""),
        );
        b.write(
            "var/spool/cron/crontabs/root",
            "# axiom tick\n* * * * * /opt/axiom/axiom tick\n",
        );
        let found = switch_warnings(&b.paths, b.runner.as_ref(), Roles::ALL);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("axiom-monitor.timer is not enabled"));
        assert!(found[1].contains("still runs AXIOM"));
        b.write("var/spool/cron/crontabs/root", "# axiom tick\n");
        assert_eq!(
            switch_warnings(&b.paths, b.runner.as_ref(), Roles::ALL).len(),
            1
        );
    }

    #[test]
    fn a_failed_systemctl_call_is_an_error() {
        let b = Bench::new();
        b.runner
            .route("systemctl daemon-reload", Output::exited(1, "", "no"));
        assert!(enable(b.runner.as_ref(), &b.logger, Roles::ALL).is_err());
    }
}
