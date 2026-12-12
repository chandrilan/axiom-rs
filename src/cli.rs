//! Command line handling. The binary calls [`run`]; everything else is
//! testable with a temporary root and in-memory output.

use crate::config::Config;
use crate::fsutil::OwnerCheck;
use crate::paths::Paths;
use crate::redact::Redactor;
use jiff::tz::TimeZone;
use std::io::Write;

mod ops;

/// The time as the commands see it: the current second and the zone for
/// dates in the output (local time in production, fixed in tests).
#[derive(Clone, Debug)]
pub struct Clock {
    /// Seconds since the Unix epoch.
    pub now: i64,
    pub zone: TimeZone,
}

impl Clock {
    /// The real clock and the system's time zone.
    #[must_use]
    pub fn system() -> Self {
        Self {
            now: jiff::Timestamp::now().as_second(),
            zone: TimeZone::system(),
        }
    }
}

const USAGE: &str = "\
Usage: axiom [--debug] COMMAND

Commands:
  aio status        Show the Nextcloud AIO state (exit 1 unless ready)
  aio backup [--dry-run]  Run and verify the AIO daily backup (with AIO's own updates)
  config validate   Check the configuration files (syntax, rights, values)
  health [status]   Show the open health findings
  health run        Run the health checks (SMART, RAID, kernel log)
  health accept     Accept today's SMART counters as the new baseline
  history status    Show size, event count and time span of the archive
  history show      Show the archive (--month, --kind, --grep, --days)
  history import [DIR]  Import the Bash archive once (default: <state>/history; repeatable)
  monitor status    Show the state of the monitor
  monitor hold [MINUTES]  Silence monitor alerts (default 60, at most 1440)
  monitor release   Remove the hold
  monitor run [--dry-run]  Run all checks (dry run: only list the results)
  backup run [--dry-run]  Run the local Borg backup (services stand still meanwhile)
  updates simulate  Simulate and classify the apt changes; installs nothing
  updates run [--dry-run]  Apply the policy-authorized updates (apt, Docker, containers)
  updates check     Check the preconditions of the updates (Docker, Watchtower, rollback tags, backup); changes nothing
  updates rollback  Show the old images kept after container updates
  dyndns update [--force]  Check the addresses; on a change update both INWX hosts (Caddy and LiveKit follow)
  previews run      Generate Nextcloud previews now (waits for a maintenance run; the tick retries)
  previews status   Show the last preview run
  signups notify    Report the notices of the sign-up page (a tick job, off by default)
  signups rebuild   Rebuild the sign-up stack from scratch (weekly tick job, off by default)
  notify test [info|alert] [TEXT]  Send a test message
  lists validate [--syntax-only]  Check the lists of targets, projects and URLs
  setup             Create the directories and the configuration files (repeatable)
  check             Check that everything is in place (changes nothing)
  config sync       Add the settings that are missing to the configuration files
  config migrate    Convert the old config.conf, secrets.conf and lists to TOML (once)
  diagnose [--print]  Write a redacted diagnostic export that may be passed on
  dyndns status     Show the last DynDNS run and open problems
  reboot evaluate   Show the reboot reasons and what blocks a reboot (never reboots)
  reboot run [--test] [--dry-run]  Reboot the server if needed and safe (--test: also if not needed)
  timeshift snapshot  Create the nightly Timeshift snapshot and prune old ones
  timeshift status  Show device, snapshots, newest snapshot and deviations
  timeshift setup [--dry-run|--restore FILE]  Set Timeshift up the way AXIOM needs it
  apps update [--now] [--dry-run]  Update the Nextcloud apps on the configured weekday (--now: today)
  borg check [--full|--quick]  Check both Borg repositories (default: by date)
  offsite check     Rehearse the offsite gate (read-only)
  offsite serve     Forced command of backup-puller: serve one pull (not for manual use)
  offsite-pi pull|scrub [--dry-run]|disk-check [--boot]  Raspberry Pi jobs
  state show [--json]  Show all state files (readable, in order)
  self-update [--check|--build|--rollback]  Install the newest release (--check: only look; --build: build the source; --rollback: back to axiom.prev)
  status --json     The status report as JSON
  schedule show --json  The schedule as JSON
  tools check       Record the versions of the core tools, report changes, check smartd
  tools status      Show the recorded tool versions
  setup [--enable-timers]  Create directories, configuration and the systemd units (--enable-timers: start the timers)
  upgrade-notes [AREA]  Short checklists for major upgrades (text only)
  nightly [--dry-run]  Run the whole night: backup, Timeshift, updates, apps, reboot decision, summary (--dry-run: plan only)
  notify nightly-sample  Send the nightly message once with example data (layout preview)
  boot recover [--dry-run]  Recover Docker, mounts, AIO and services after a boot or an interrupted run
  status            Show boot, runs, backups, incidents, AIO, services and schedules (read-only)
  tick [--dry-run]  Timer entry point (every minute): start the jobs that are due
  schedule [HELP]   Show or change when the jobs run (axiom schedule help)
  version           Show the installed version
  help              Show this help
";

/// Runs the command line `args` (without the program name) and returns the
/// process exit code: 0 success, 1 failure, 2 wrong usage, 3 configuration.
#[allow(clippy::too_many_lines)]
pub fn run(
    args: &[String],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let mut words: Vec<&str> = args.iter().map(String::as_str).collect();
    // `--debug` must come first; it only affects diagnostics, which the
    // commands available so far do not produce.
    let debug = words.first() == Some(&"--debug");
    if debug {
        words.remove(0);
    }
    if !matches!(
        words.as_slice(),
        [] | [
            "help" | "--help" | "-h" | "version" | "--version" | "-V" | "tick",
            ..
        ]
    ) {
        // A state from a newer AXIOM is never touched (V-030). Only the
        // commands that bring the right program back stay available.
        let privileged = owner != OwnerCheck::Root || rustix::process::geteuid().is_root();
        if privileged
            && !matches!(
                words.as_slice(),
                ["self-update" | "diagnose", ..] | ["check"]
            )
            && let Err(error) = crate::stateformat::ensure(paths)
        {
            return fail(err, &error);
        }
        let _ = crate::logrotate::rotate(
            paths,
            std::time::UNIX_EPOCH
                + std::time::Duration::from_secs(u64::try_from(clock.now).unwrap_or(0)),
        );
        record_command(&words, paths, owner, clock);
    }
    match words.as_slice() {
        [] | ["help" | "--help" | "-h"] => {
            let _ = write!(out, "{USAGE}");
            0
        }
        ["upgrade-notes", rest @ ..] if rest.len() <= 1 => {
            match crate::upgrade_notes::text(rest.first().copied()) {
                Ok(text) => {
                    let _ = write!(out, "{text}");
                    0
                }
                Err(message) => {
                    let _ = writeln!(err, "axiom: ERROR: {message}");
                    2
                }
            }
        }
        ["version" | "--version" | "-V"] => {
            let _ = writeln!(out, "axiom {}", crate::version());
            0
        }
        [rest @ .., "--dry-run"] if dry_run_command(rest).is_some() => {
            let command = dry_run_command(rest).unwrap_or(crate::dryrun::Command::AioBackup);
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::dry_run(&services, paths, clock, command, out)
            })();
            match result {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(error) => fail(err, &error),
            }
        }
        ["self-update", rest @ ..] if rest.len() <= 1 => {
            use crate::selfupdate::Mode;
            let mode = match rest {
                [] => Some(Mode::Update),
                ["--check"] => Some(Mode::Check),
                ["--build"] => Some(Mode::Build),
                ["--rollback"] => Some(Mode::Rollback),
                _ => None,
            };
            let Some(mode) = mode else {
                let _ = writeln!(
                    err,
                    "axiom: ERROR: Usage: axiom self-update [--check|--build|--rollback]"
                );
                return 2;
            };
            let result = require_root(owner)
                .and_then(|()| ops::self_update(paths, owner, debug, clock, mode, out));
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["signups", sub @ ("notify" | "rebuild")] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::signups(&services, paths, clock, *sub == "rebuild")
            })();
            match result {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(error) => fail(err, &error),
            }
        }
        ["signups", ..] => {
            let _ = writeln!(err, "axiom: ERROR: Usage: axiom signups notify|rebuild");
            2
        }
        ["diagnose", rest @ ..] if rest.is_empty() || rest == ["--print"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::diagnose(&services, paths, owner, clock, !rest.is_empty(), out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["diagnose", ..] => {
            let _ = writeln!(err, "axiom: ERROR: Usage: axiom diagnose [--print]");
            2
        }
        ["setup"] | ["setup", "--enable-timers"] => {
            match ops::setup(paths, owner, debug, clock, words.len() == 2) {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["config", "sync"] => match ops::config_sync(paths, owner, debug, clock) {
            Ok(()) => 0,
            Err(error) => fail(err, &error),
        },
        ["config", "migrate"] => match ops::config_migrate(paths, owner, debug, clock) {
            Ok(()) => 0,
            Err(error) => fail(err, &error),
        },
        ["check"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::check(&services, paths, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["config", "validate"] => config_validate(paths, owner, out, err),
        ["health", sub @ ("run" | "accept")] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::health_run(&services, paths, clock, *sub == "accept", out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["aio", "status" | "backup"]
        | ["updates", "run" | "simulate" | "rollback" | "check"]
        | ["reboot", "evaluate" | "run"]
        | ["reboot", "run", "--test"]
        | ["dyndns", "update" | "status"]
        | ["dyndns", "update", "--force"]
        | ["previews", "run" | "status"] => {
            root_command(&words, paths, owner, debug, clock, out, err)
        }
        ["backup", "run"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::backup_run(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["apps", "update"] | ["apps", "update", "--now"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::apps_update(&services, paths, clock, words.len() == 3)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["apps", "update", other, ..] => {
            let _ = writeln!(
                err,
                "axiom: ERROR: Unknown option for apps update: {other}."
            );
            2
        }
        ["borg", "check", rest @ ..] if rest.len() <= 1 => {
            let depth = match rest {
                [] => Ok(None),
                ["--full"] => Ok(Some(crate::borgcheck::Depth::Full)),
                ["--quick"] => Ok(Some(crate::borgcheck::Depth::Quick)),
                [other, ..] => Err(*other),
            };
            match depth {
                Err(other) => {
                    let _ = writeln!(err, "axiom: ERROR: Unknown option for borg check: {other}.");
                    2
                }
                Ok(depth) => {
                    let result = (|| {
                        require_root(owner)?;
                        let services = ops::services(paths, owner, debug, clock)?;
                        ops::borg_check(&services, paths, clock, depth)
                    })();
                    match result {
                        Ok(()) => 0,
                        Err(error) => fail(err, &error),
                    }
                }
            }
        }
        ["borg", "check", other, ..] => {
            let _ = writeln!(err, "axiom: ERROR: Unknown option for borg check: {other}.");
            2
        }
        ["offsite", sub @ ("serve" | "check")] => {
            let serve = *sub == "serve";
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::offsite(&services, paths, clock, owner, serve, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["tools", "check"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::tools_check(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["tools", "status"] => match require_root(owner) {
            Ok(()) => {
                let _ = write!(
                    out,
                    "{}",
                    crate::tools::status(&paths.state_dir(), clock.now)
                );
                0
            }
            Err(error) => fail(err, &error),
        },
        ["nightly"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::nightly_run(&services, paths, clock, debug)
            })();
            match result {
                Ok(true) => 0,
                // A failed night has sent its messages already.
                Ok(false) => 1,
                Err(error) => fail(err, &error),
            }
        }
        ["notify", "test", rest @ ..] => {
            let (level, text) = match rest {
                [] => (Some(crate::notify::Level::Info), None),
                ["info", text @ ..] => (Some(crate::notify::Level::Info), text.first()),
                ["alert", text @ ..] => (Some(crate::notify::Level::Alert), text.first()),
                [text] => (Some(crate::notify::Level::Info), Some(text)),
                _ => (None, None),
            };
            let too_many = matches!(rest, ["info" | "alert", _, _, ..]);
            let Some(level) = level.filter(|_| !too_many) else {
                let _ = writeln!(
                    err,
                    "axiom: ERROR: Usage: axiom notify test [info|alert] [TEXT]"
                );
                return 2;
            };
            let text = text.map_or("This is a test message. No action is required.", |t| *t);
            let result = (|| {
                let services = ops::services(paths, owner, debug, clock)?;
                ops::notify_test(&services, paths, level, text)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["lists", "validate", rest @ ..] if rest.is_empty() || rest == ["--syntax-only"] => {
            let result = (|| {
                let services = ops::services(paths, owner, debug, clock)?;
                ops::lists_validate(&services, paths, owner, !rest.is_empty())
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["lists", ..] => {
            let _ = writeln!(
                err,
                "axiom: ERROR: Usage: axiom lists validate [--syntax-only]"
            );
            2
        }
        ["notify", "nightly-sample"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::nightly_sample(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["boot", "recover"] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::boot_recover(&services, paths, clock)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["status"] | ["status", "--json"] => {
            let json = args.len() == 2;
            let mut buffer = Vec::new();
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                let target: &mut dyn Write = if json { &mut buffer } else { out };
                ops::status(&services, paths, owner, clock, target)
            })();
            match result {
                Ok(code) => {
                    if json {
                        let text = String::from_utf8_lossy(&buffer).into_owned();
                        let _ = out.write_all(crate::stateview::report_json(&text).as_bytes());
                    }
                    code
                }
                Err(error) => fail(err, &error),
            }
        }
        ["offsite-pi", "pull" | "scrub" | "disk-check"]
        | ["offsite-pi", "scrub", "--dry-run"]
        | ["offsite-pi", "disk-check", "--boot"] => {
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: ERROR: This operation must be run as root.");
                return 2;
            }
            let rest: Vec<&str> = args[2..].iter().map(String::as_str).collect();
            let code = ops::offsite_pi(paths, clock, owner, &args[1], &rest, err);
            u8::try_from(code).unwrap_or(1)
        }
        ["state", "show"] | ["state", "show", "--json"] => match require_root(owner) {
            Ok(()) => {
                let text = crate::stateview::show(paths, args.len() == 3);
                let _ = out.write_all(text.as_bytes());
                0
            }
            Err(error) => fail(err, &error),
        },
        ["tick", rest @ ..] => {
            if !matches!(rest, [] | ["--dry-run"]) {
                let _ = writeln!(
                    err,
                    "axiom: tick is for the systemd timer and takes only --dry-run; try \"axiom schedule check\"."
                );
                return 2;
            }
            if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
                let _ = writeln!(err, "axiom: {}", crate::tick::not_root().message());
                return 2;
            }
            // Silent by design: the timer would fill the journal with every word.
            u8::from(ops::tick(paths, clock, !rest.is_empty()).is_err())
        }
        ["schedule", rest @ ..] => {
            let json = rest == ["show", "--json"];
            let rest = if json { &rest[..1] } else { rest };
            let mut buffer = Vec::new();
            let result = (|| {
                require_root(owner)?;
                let target: &mut dyn Write = if json { &mut buffer } else { out };
                ops::schedule(paths, owner, debug, clock, rest, target)
            })();
            match result {
                Ok(()) => {
                    if json {
                        let text = String::from_utf8_lossy(&buffer).into_owned();
                        let _ = out.write_all(crate::stateview::report_json(&text).as_bytes());
                    }
                    0
                }
                Err(error) => fail(err, &error),
            }
        }
        ["timeshift", rest @ ..]
            if !matches!(
                rest,
                ["snapshot" | "status" | "setup"]
                    | ["setup", "--dry-run"]
                    | ["setup", "--restore", _]
            ) =>
        {
            let _ = writeln!(
                err,
                "axiom: ERROR: Usage: axiom timeshift snapshot|status|setup [--dry-run|--restore FILE]"
            );
            2
        }
        ["timeshift", rest @ ..] => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::timeshift_command(&services, paths, clock, rest, out)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["health"] | ["health", "status"] => match crate::health::show(paths, &clock.zone, out) {
            Ok(()) => 0,
            Err(error) => fail(err, &crate::error::Error::failure(error.to_string())),
        },
        ["monitor", rest @ ..] => monitor_command(rest, paths, owner, clock, debug, out, err),
        ["history", "show", rest @ ..] => history_show(rest, paths, owner, clock, out, err),
        ["history", "import"] => history_import(None, paths, owner, out, err),
        ["history", "import", dir] => history_import(Some(dir), paths, owner, out, err),
        ["history"] | ["history", "status"] => history_status(paths, owner, clock, out, err),
        ["history", ..] => {
            let _ = writeln!(
                err,
                "axiom: ERROR: Usage: axiom history [status|import [DIR]|show [--month YYYY-MM] [--kind KIND] [--grep TEXT] [--days N]]"
            );
            2
        }
        _ => {
            let _ = write!(err, "{USAGE}");
            let _ = writeln!(err, "axiom: ERROR: Unknown command.");
            2
        }
    }
}

/// The changing command a `--dry-run` belongs to (V-015).
fn dry_run_command(words: &[&str]) -> Option<crate::dryrun::Command> {
    use crate::dryrun::Command;
    match words {
        ["backup", "run"] => Some(Command::Backup),
        ["updates", "run"] => Some(Command::UpdatesRun),
        ["reboot", "run"] => Some(Command::RebootRun { test: false }),
        ["reboot", "run", "--test"] => Some(Command::RebootRun { test: true }),
        ["boot", "recover"] => Some(Command::BootRecover),
        ["apps", "update"] => Some(Command::AppsUpdate { now: false }),
        ["apps", "update", "--now"] => Some(Command::AppsUpdate { now: true }),
        ["aio", "backup"] => Some(Command::AioBackup),
        ["nightly"] => Some(Command::Nightly),
        _ => None,
    }
}

/// `aio status|backup` and `updates run|simulate|rollback`: the commands
/// that need root and the production services.
fn root_command(
    words: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        require_root(owner)?;
        let services = ops::services(paths, owner, debug, clock)?;
        match words {
            ["aio", "status"] => ops::aio_status(&services, out),
            ["aio", "backup"] => ops::aio_backup(&services, paths, clock).map(|()| true),
            ["updates", "run"] => ops::updates_run(&services, paths, clock).map(|()| true),
            ["previews", "run"] => ops::previews_run(&services, paths, clock),
            ["previews", "status"] => {
                crate::previews::status(paths, clock.now, out);
                Ok(true)
            }
            ["dyndns", "update"] => ops::dyndns_update(&services, paths, clock, false),
            ["dyndns", "update", "--force"] => ops::dyndns_update(&services, paths, clock, true),
            ["dyndns", "status"] => {
                ops::dyndns_status(&services, paths, clock, out);
                Ok(true)
            }
            ["reboot", "evaluate"] => {
                ops::reboot_evaluate(&services, paths, clock, out).map(|()| true)
            }
            ["reboot", "run"] => {
                ops::reboot_run(&services, paths, clock, false, out).map(|()| true)
            }
            ["reboot", "run", "--test"] => {
                ops::reboot_run(&services, paths, clock, true, out).map(|()| true)
            }
            ["updates", sub] => {
                ops::updates_read_only(&services, paths, clock, sub, out).map(|()| true)
            }
            _ => Ok(true),
        }
    })();
    match result {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => fail(err, &error),
    }
}

/// Exit code and message of a failed command.
fn fail(err: &mut dyn Write, error: &crate::error::Error) -> u8 {
    let _ = writeln!(err, "axiom: ERROR: {error}");
    error.exit_code()
}

/// The words of a command that the archive records as `cmd` (manual
/// runs only), joined as `<word1>-<word2>`; `nightly` and `setup` count
/// with their first word.
fn recorded_command(words: &[&str]) -> Option<String> {
    if words.contains(&"--dry-run") {
        return None;
    }
    let name = match words {
        ["nightly", ..] => "nightly".to_owned(),
        ["setup", ..] => "setup".to_owned(),
        ["backup", "run"] => "backup-run".to_owned(),
        ["updates", "run"] => "updates-run".to_owned(),
        ["reboot", "run", ..] if !words.contains(&"--test") => "reboot-run".to_owned(),
        ["aio", "backup"] => "aio-backup".to_owned(),
        ["apps", "update", ..] => "apps-update".to_owned(),
        ["boot", "recover"] => "boot-recover".to_owned(),
        ["timeshift", sub @ ("snapshot" | "setup"), ..] => format!("timeshift-{sub}"),
        ["config", "sync"] => "config-sync".to_owned(),
        ["borg", "check", ..] => "borg-check".to_owned(),
        ["schedule", sub @ ("pause" | "resume" | "run" | "reset"), ..] => {
            format!("schedule-{sub}")
        }
        _ => return None,
    };
    Some(name)
}

/// Records a manual command in the history archive: as root, from a
/// terminal or `sudo`, never inside the nightly run.
fn record_command(words: &[&str], paths: &Paths, owner: OwnerCheck, clock: &Clock) {
    use std::io::IsTerminal;
    let Some(command) = recorded_command(words) else {
        return;
    };
    let manual = std::env::var_os("SUDO_USER").is_some() || std::io::stdin().is_terminal();
    let root = owner == OwnerCheck::Ignore || rustix::process::geteuid().is_root();
    if !root || !manual || std::env::var_os("AXIOM_NIGHTLY_RUN_ID").is_some() {
        return;
    }
    let user = std::env::var("SUDO_USER").unwrap_or_else(|_| "root".to_owned());
    if !paths.history_db().is_file() {
        return;
    }
    if let Ok(history) = crate::history::History::open(&paths.history_db()) {
        let _ = history.try_record(
            clock.now,
            "cmd",
            None,
            &[
                ("c", serde_json::Value::from(command)),
                ("u", serde_json::Value::from(user)),
            ],
        );
    }
}

fn require_root(owner: OwnerCheck) -> crate::error::Result<()> {
    if owner == OwnerCheck::Root && !rustix::process::geteuid().is_root() {
        return Err(crate::error::Error::usage(
            "This operation must be run as root.",
        ));
    }
    Ok(())
}

fn history_status(
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        require_root(owner)?;
        crate::history::status(&paths.history_db(), &clock.zone, out)
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

fn history_import(
    dir: Option<&str>,
    paths: &Paths,
    owner: OwnerCheck,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        require_root(owner)?;
        let dir = dir.map_or_else(
            || paths.state_dir().join("history"),
            std::path::PathBuf::from,
        );
        let history = crate::history::History::open(&paths.history_db())?;
        let done = crate::history::import_dir(&history, &dir)?;
        let _ = writeln!(
            out,
            "Imported {} event(s) from {} file(s) of {} ({} already there, {} unreadable line(s) skipped).",
            done.added,
            done.files,
            dir.display(),
            done.present,
            done.bad
        );
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

fn history_show(
    args: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| {
        let options = crate::history::ShowOptions::parse(args)?;
        require_root(owner)?;
        let database = paths.history_db();
        if !std::fs::symlink_metadata(&database).is_ok_and(|m| m.is_file()) {
            let _ = writeln!(out, "The archive is empty (nothing written yet).");
            return Ok(());
        }
        let history = crate::history::History::open(&database)?;
        crate::history::show(&history, &options, clock.now, &clock.zone, out)
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

fn monitor_command(
    args: &[&str],
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    debug: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let result = (|| -> crate::error::Result<()> {
        let usage = || {
            crate::error::Error::usage(
                "Usage: axiom monitor [status|hold [MINUTES]|release|run --dry-run|log-sample [SINCE]]",
            )
        };
        match args {
            ["status"] => {
                require_root(owner)?;
                let _ = write!(
                    out,
                    "{}",
                    crate::monitor::status(paths, &clock.zone, clock.now)
                );
            }
            ["hold"] | ["hold", _] => {
                require_root(owner)?;
                let minutes = args.get(1).copied();
                let text = crate::monitor::hold(paths, &clock.zone, clock.now, minutes)?;
                let _ = writeln!(out, "{text}");
            }
            ["release"] => {
                require_root(owner)?;
                let _ = writeln!(out, "{}", crate::monitor::release(paths)?);
            }
            ["run"] | ["run", "--dry-run"] => {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                ops::monitor_run(&services, paths, clock, args.len() == 2, out)?;
            }
            ["log-sample"] | ["log-sample", _] => {
                require_root(owner)?;
                let since = args.get(1).copied().unwrap_or("7d");
                if !(since.is_ascii()
                    && since.ends_with(['s', 'm', 'h', 'd'])
                    && since.len() >= 2
                    && crate::plain::positive(&since[..since.len() - 1], 5).is_some())
                {
                    return Err(crate::error::Error::usage(
                        "Usage: axiom monitor log-sample [SINCE]  (SINCE like 24h or 7d)",
                    ));
                }
                crate::exec::require_tools(crate::exec::PRODUCTION_PATH, &["docker"])?;
                let _ = write!(out, "{}", ops::log_sample(paths, since));
            }
            _ => return Err(usage()),
        }
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(error) => fail(err, &error),
    }
}

fn config_validate(
    paths: &Paths,
    owner: OwnerCheck,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    match Config::load(paths, owner, &Redactor::new()) {
        Ok(config) => {
            for (_, key) in config.unknown_keys() {
                let _ = writeln!(
                    err,
                    "axiom: WARN: Unknown setting {key} is ignored; remove the line if it is obsolete."
                );
            }
            let _ = writeln!(out, "The configuration is valid.");
            0
        }
        Err(error) => {
            let _ = writeln!(err, "axiom: ERROR: {error}");
            error.exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_args(args: &[&str]) -> (u8, String, String) {
        let root = tempfile::tempdir().unwrap();
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(
            &args,
            &Paths::with_root(root.path()),
            OwnerCheck::Ignore,
            &Clock {
                now: 1_796_868_241,
                zone: TimeZone::UTC,
            },
            &mut out,
            &mut err,
        );
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn no_arguments_and_help_print_the_usage_on_stdout() {
        for args in [
            &[][..],
            &["help"],
            &["--help"],
            &["-h"],
            &["--debug", "help"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!((code, err.as_str()), (0, ""), "{args:?}");
            assert!(out.starts_with("Usage: axiom"), "{args:?}");
        }
    }

    #[test]
    fn version_prints_name_and_version() {
        for args in [&["version"][..], &["--version"], &["-V"]] {
            let (code, out, _) = run_args(args);
            assert_eq!(code, 0);
            assert_eq!(out, format!("axiom {}\n", crate::version()));
        }
    }

    #[test]
    fn unknown_commands_and_extra_arguments_exit_with_2() {
        for args in [&["frobnicate"][..], &["version", "extra"], &["config"]] {
            let (code, out, err) = run_args(args);
            assert_eq!(code, 2, "{args:?}");
            assert_eq!(out, "");
            assert!(err.contains("Usage: axiom"));
            assert!(err.contains("Unknown command."));
        }
    }

    #[test]
    fn health_status_prints_the_hint_without_findings_and_the_findings_otherwise() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(root.path());
        let clock = Clock {
            now: 1_796_868_241,
            zone: TimeZone::UTC,
        };
        let go = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(
                &args,
                &paths,
                OwnerCheck::Ignore,
                &clock,
                &mut out,
                &mut err,
            );
            (
                code,
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
            )
        };
        let (code, out, err) = go(&["health"]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.starts_with("No open finding."), "{out}");
        std::fs::create_dir_all(paths.state_dir()).unwrap();
        std::fs::write(
            paths.health_state(),
            "raid:md127\tcritical\t1796868241\t1796868241\t2\tdegraded\n",
        )
        .unwrap();
        let (code, out, _) = go(&["health", "status"]);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "critical  raid:md127 (since 2026-12-10, seen 2 times)\n          degraded\n"
        );
    }

    #[test]
    fn history_show_reads_the_archive_and_reports_bad_options() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(root.path());
        let clock = Clock {
            now: 1_796_868_241,
            zone: TimeZone::UTC,
        };
        let go = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(
                &args,
                &paths,
                OwnerCheck::Ignore,
                &clock,
                &mut out,
                &mut err,
            );
            (
                code,
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
            )
        };
        let (code, out, _) = go(&["history", "show"]);
        assert_eq!(
            (code, out.as_str()),
            (0, "The archive is empty (nothing written yet).\n")
        );

        let history = crate::history::History::open(&paths.history_db()).unwrap();
        history
            .try_record(
                1_796_868_000,
                "bkp",
                None,
                &[
                    ("st", serde_json::json!("ok")),
                    ("d", serde_json::json!(233)),
                ],
            )
            .unwrap();
        drop(history);
        let (code, out, err) = go(&["history", "show", "--days", "1"]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(out, "2026-12-10 02:00  backup    ok after 233s\n");

        let (code, out, err) = go(&["history", "show", "--days", "x"]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert_eq!(err, "axiom: ERROR: history show: --days needs a number.\n");

        let (code, _, err) = go(&["history", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(
            err.contains("Usage: axiom history [status|import [DIR]|show"),
            "{err}"
        );
        let (code, out, err) = go(&["history", "status"]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.contains("  Events:  1\n"), "{out}");
        assert!(out.contains("  Newest:  2026-12-10 02:00\n"), "{out}");
        let (code, _, _) = go(&["history", "pack"]);
        assert_eq!(code, 2, "pack was removed (V-008)");
    }

    #[test]
    fn monitor_status_hold_release_and_usage() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(root.path());
        let clock = Clock {
            now: 1_796_899_100,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
        };
        let go = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = run(
                &args,
                &paths,
                OwnerCheck::Ignore,
                &clock,
                &mut out,
                &mut err,
            );
            (
                code,
                String::from_utf8(out).unwrap(),
                String::from_utf8(err).unwrap(),
            )
        };
        let (code, out, _) = go(&["monitor", "status"]);
        assert_eq!(code, 0);
        assert!(out.starts_with("monitor-last-run: never\nmonitor-hold: none\n"));
        let (code, out, _) = go(&["monitor", "hold", "30"]);
        assert_eq!(
            (code, out.as_str()),
            (0, "Monitor alerts are on hold until 2026-12-10 12:08:20.\n")
        );
        let (code, out, _) = go(&["monitor", "status"]);
        assert_eq!(code, 0);
        assert!(out.contains("monitor-hold: until 2026-12-10 12:08:20"));
        let (code, out, _) = go(&["monitor", "release"]);
        assert_eq!((code, out.as_str()), (0, "The monitor hold was removed.\n"));
        let (code, _, err) = go(&["monitor", "hold", "0"]);
        assert_eq!(code, 2);
        assert!(err.contains("MINUTES must be between 1 and 1440."));
        let (code, _, err) = go(&["monitor", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(err.contains("Usage: axiom monitor"));
        let (code, _, err) = go(&["monitor", "run", "--dry-run"]);
        assert_eq!(code, 3, "{err}");
    }

    #[test]
    fn aio_status_without_an_installation_exits_with_3() {
        let (code, out, err) = run_args(&["aio", "status"]);
        assert_eq!((code, out.as_str()), (3, ""));
        assert!(err.contains("axiom setup"), "{err}");
        let (code, _, err) = run_args(&["aio", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(err.contains("Unknown command."));
    }

    #[test]
    fn updates_and_aio_backup_without_an_installation_exit_with_3() {
        for args in [
            &["updates", "run"][..],
            &["updates", "simulate"],
            &["updates", "rollback"],
            &["updates", "check"],
            &["aio", "backup"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!((code, out.as_str()), (3, ""), "{args:?}: {err}");
        }
        for args in [
            &["reboot", "evaluate"][..],
            &["reboot", "run"],
            &["reboot", "run", "--test"],
            &["dyndns", "update"],
            &["dyndns", "update", "--force"],
            &["dyndns", "status"],
            &["previews", "run"],
            &["previews", "status"],
        ] {
            let (code, out, err) = run_args(args);
            assert_eq!((code, out.as_str()), (3, ""), "{args:?}: {err}");
        }
        let (code, _, err) = run_args(&["reboot", "frobnicate"]);
        assert_eq!(code, 2, "{err}");
        let (code, _, err) = run_args(&["updates", "frobnicate"]);
        assert_eq!(code, 2);
        assert!(err.contains("Unknown command."));
    }

    #[test]
    fn backup_run_without_an_installation_exits_with_3() {
        let (code, out, err) = run_args(&["backup", "run"]);
        assert_eq!((code, out.as_str()), (3, ""), "{err}");
        let (code, _, _) = run_args(&["backup"]);
        assert_eq!(code, 2);
    }

    #[test]
    fn dry_run_without_an_installation_exits_with_3_and_unknown_forms_with_2() {
        for words in [
            &["backup", "run", "--dry-run"][..],
            &["updates", "run", "--dry-run"],
            &["reboot", "run", "--test", "--dry-run"],
            &["boot", "recover", "--dry-run"],
            &["apps", "update", "--now", "--dry-run"],
            &["aio", "backup", "--dry-run"],
        ] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (3, ""), "{words:?}: {err}");
        }
        for words in [&["status", "--dry-run"][..], &["backup", "--dry-run"]] {
            let (code, _, _) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
        }
    }

    #[test]
    fn self_update_checks_its_arguments_and_rolls_back_only_with_a_previous_binary() {
        let (code, _, err) = run_args(&["self-update", "--now"]);
        assert_eq!(code, 2, "{err}");
        assert!(err.contains("Usage: axiom self-update"), "{err}");
        let (code, _, err) = run_args(&["self-update", "--rollback"]);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("nothing to go back to"), "{err}");
    }

    #[test]
    fn signups_takes_exactly_notify_or_rebuild_and_needs_an_installation() {
        for words in [
            &["signups"][..],
            &["signups", "other"],
            &["signups", "notify", "now"],
        ] {
            let (code, _, err) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
            assert!(err.contains("Usage: axiom signups notify|rebuild"), "{err}");
        }
        for sub in ["notify", "rebuild"] {
            let (code, out, err) = run_args(&["signups", sub]);
            assert_eq!((code, out.as_str()), (3, ""), "{sub}: {err}");
        }
    }

    #[test]
    fn diagnose_takes_only_print_and_needs_an_installation() {
        for words in [&["diagnose", "now"][..], &["diagnose", "--print", "x"]] {
            let (code, _, err) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
            assert!(err.contains("Usage: axiom diagnose [--print]"), "{err}");
        }
        for words in [&["diagnose"][..], &["diagnose", "--print"]] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (3, ""), "{words:?}: {err}");
        }
    }

    #[test]
    fn notify_test_and_lists_validate_check_their_words_and_need_an_installation() {
        for words in [
            &["notify", "test", "info", "a", "b"][..],
            &["notify", "test", "x", "y"],
            &["lists"],
            &["lists", "validate", "--all"],
        ] {
            let (code, _, _) = run_args(words);
            assert_eq!(code, 2, "{words:?}");
        }
        for words in [
            &["notify", "test"][..],
            &["notify", "test", "alert", "hello"],
            &["lists", "validate"],
            &["lists", "validate", "--syntax-only"],
        ] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (3, ""), "{words:?}: {err}");
        }
    }

    #[test]
    fn timeshift_checks_its_words_before_anything_else() {
        for words in [
            &["timeshift"][..],
            &["timeshift", "frobnicate"],
            &["timeshift", "setup", "--restore"],
            &["timeshift", "setup", "--dry-run", "x"],
        ] {
            let (code, out, err) = run_args(words);
            assert_eq!((code, out.as_str()), (2, ""), "{words:?}");
            assert!(
                err.contains(
                    "Usage: axiom timeshift snapshot|status|setup [--dry-run|--restore FILE]"
                ),
                "{err}"
            );
        }
        let (code, _, err) = run_args(&["timeshift", "status"]);
        assert_eq!(code, 3, "{err}");
    }

    #[test]
    fn config_validate_without_an_installation_exits_with_3() {
        let (code, _, err) = run_args(&["config", "validate"]);
        assert_eq!(code, 3);
        assert!(err.contains("axiom setup"));
    }

    #[test]
    fn only_manual_changing_commands_are_recorded_by_their_joined_words() {
        for (words, expected) in [
            (&["backup", "run"][..], Some("backup-run")),
            (&["nightly", "--x"], Some("nightly")),
            (&["setup"], Some("setup")),
            (&["timeshift", "setup", "--dry-run"], None),
            (&["nightly", "--dry-run"], None),
            (&["timeshift", "status"], None),
            (&["schedule", "pause", "x"], Some("schedule-pause")),
            (&["schedule"], None),
            (&["reboot", "run", "--test"], None),
            (&["reboot", "run"], Some("reboot-run")),
            (&["status"], None),
        ] {
            assert_eq!(recorded_command(words).as_deref(), expected, "{words:?}");
        }
    }
}
