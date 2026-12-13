//! The help texts: a short grouped overview, the full reference per command
//! (`axiom help COMMAND`) and the internal commands (`axiom help --all`).

/// The overview that fits on one screen (V-073).
pub(super) const USAGE: &str = "\
Usage: axiom [--debug] COMMAND

Overview
  status, check      State of everything; is everything in place (read-only)
  history, state     The event archive; all state files
  monitor, health    Alerts and checks; SMART, RAID and kernel log
Runs
  nightly            The whole night: backup, updates, reboot decision, summary
  backup, borg       Local Borg backup; check of both repositories
  updates, apps      apt, Docker and container updates; Nextcloud apps
  aio, timeshift     Nextcloud AIO backup; nightly Timeshift snapshot
  reboot, previews   Reboot decision; Nextcloud previews
  dyndns, tools      DynDNS update; versions of the core tools
Schedule
  schedule           Show or change when the jobs run
Setup and maintenance
  setup, config      Directories, configuration, systemd units and timers
  lists, diagnose    Check the lists; redacted diagnostic export
  self-update        Install the newest release
  upgrade-notes      Checklists for major upgrades
Storage and offsite
  offsite            Rehearse the offsite gate on the server
  storage, disk-check  Storage-node jobs (pull, scrub); the disk watch

One command in detail: axiom help COMMAND      Internal ones: axiom help --all
";

/// The internal commands, shown only by `axiom help --all`.
const INTERNAL: &str = "\
Internal (started by timers, jobs and SSH, not for daily use)
  tick               Timer entry point (every minute): start the jobs that are due
  boot recover       Recover Docker, mounts, AIO and services after a boot
  offsite serve      Forced command of backup-puller: serve one pull
  signups            Sign-up page jobs (off by default)
  notify             Send a test message or the nightly sample
";

/// Every command with its options, one line each (the source of `help COMMAND`).
const REFERENCE: &str = "\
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
  updates pull      Pull the container images before the backup (nightly step; a failure keeps everything as it is)
  updates run [--only|--skip system,containers] [--dry-run]  Apply the policy-authorized updates (apt, Docker) and restart the containers with the pulled images
  updates check     Check the preconditions of the updates (Docker, Compose, rollback tags, backup); changes nothing
  updates rollback  Show the old images kept after container updates
  dyndns update [--force]  Check the addresses; on a change update both INWX hosts (Caddy and LiveKit follow)
  previews run      Generate Nextcloud previews now (waits for a maintenance run; the tick retries)
  previews status   Show the last preview run
  signups notify    Report the notices of the sign-up page (a tick job, off by default)
  signups rebuild   Rebuild the sign-up stack from scratch (weekly tick job, off by default)
  notify test [info|alert] [TEXT]  Send a test message
  lists validate [--syntax-only]  Check the lists of targets, projects and URLs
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
  storage pull | storage scrub [--dry-run]  Jobs of a storage-node (pull the second copy; Btrfs scrub)
  disk-check [--boot]  Watch the data disk (SMART, Btrfs counters); any role
  state show [--json]  Show all state files (readable, in order)
  self-update [--check|--build|--rollback]  Install the newest release (--check: only look; --build: build the source; --rollback: back to axiom.prev)
  schedule show --json  The schedule as JSON
  tools check       Record the versions of the core tools, report changes, check smartd
  tools status      Show the recorded tool versions
  setup [--enable-timers]  Create directories, configuration and the systemd units (--enable-timers: start the timers)
  upgrade-notes [AREA]  Short checklists for major upgrades (text only)
  nightly [--dry-run]  Run the whole night: backup, Timeshift, updates, apps, reboot decision, summary (--dry-run: plan only)
  notify nightly-sample  Send the nightly message once with example data (layout preview)
  boot recover [--dry-run]  Recover Docker, mounts, AIO and services after a boot or an interrupted run
  status [--json]   Show boot, runs, backups, incidents, AIO, services and schedules (read-only)
  tick [--dry-run]  Timer entry point (every minute): start the jobs that are due
  schedule [HELP]   Show or change when the jobs run (axiom schedule help)
  version           Show the installed version
  help              Show this help
";

/// The whole overview including the internal commands.
pub(super) fn all() -> String {
    format!("{USAGE}\n{INTERNAL}")
}

/// The reference lines of one command, or `None` if there are none.
pub(super) fn command(name: &str) -> Option<String> {
    let lines: Vec<&str> = REFERENCE
        .lines()
        .filter(|line| line.split_whitespace().next() == Some(name))
        .collect();
    (!lines.is_empty()).then(|| format!("Usage: axiom {name} ...\n\n{}\n", lines.join("\n")))
}

/// The lines of the reference (tests).
#[cfg(test)]
pub(super) fn reference_lines() -> Vec<&'static str> {
    REFERENCE.lines().collect()
}
