//! The help texts, all made from one table: the overview (`axiom help`), the
//! page of one command (`axiom help COMMAND`, `axiom COMMAND --help`) and the
//! list with the internal commands (`axiom help --all`).

use std::fmt::Write as _;

/// Widest line of any help text.
const WIDTH: usize = 80;
/// Column of the descriptions in the overview and on the command pages.
const COLUMN: usize = 34;

const BOTH: &str = "server and Pi";
const SERVER: &str = "server";
const PI: &str = "Pi";

/// One command with everything the help says about it.
pub(super) struct Command {
    pub name: &'static str,
    group: &'static str,
    summary: &'static str,
    machine: &'static str,
    /// Arguments after the name (empty: the bare command) and what they do.
    pub usage: &'static [(&'static str, &'static str)],
    examples: &'static [&'static str],
    kind: Kind,
}

/// Where a command shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    /// Started by timers, jobs and SSH (`help --all`).
    Internal,
}

macro_rules! command {
    ($name:literal, $group:literal, $machine:ident, $summary:literal,
     [$(($args:literal, $what:literal)),+ $(,)?], [$($example:literal),* $(,)?]
     $(, $internal:ident)?) => {
        Command {
            name: $name,
            group: $group,
            summary: $summary,
            machine: $machine,
            usage: &[$(($args, $what)),+],
            examples: &[$($example),*],
            kind: command!(@kind $($internal)?),
        }
    };
    (@kind) => { Kind::Normal };
    (@kind internal) => { Kind::Internal };
}

/// The groups in the order of the overview.
const GROUPS: [&str; 7] = [
    "LOOK (changes nothing unless said)",
    "NIGHTLY RUN AND UPDATES",
    "BACKUP AND SNAPSHOTS",
    "SECOND COPY (offsite)",
    "SERVICES",
    "SCHEDULE AND ALERTS",
    "SETUP AND MAINTENANCE",
];

pub(super) const COMMANDS: &[Command] = &[
    command!(
        "status",
        "LOOK (changes nothing unless said)",
        BOTH,
        "State of everything at a glance",
        [
            ("", "Boot, runs, backups, incidents, services, schedules"),
            ("--state [--json]", "All state files, readable"),
            ("--json", "The same as JSON")
        ],
        ["sudo axiom status"]
    ),
    command!(
        "watch",
        "LOOK (changes nothing unless said)",
        BOTH,
        "Look into what runs now",
        [
            (
                "",
                "Every job at work, and the log of a maintenance run as it grows; Ctrl+C ends only the look"
            ),
            ("JOB", "The output of one job, as it grows while it runs")
        ],
        ["sudo axiom watch", "sudo axiom watch web-space"]
    ),
    command!(
        "check",
        "LOOK (changes nothing unless said)",
        BOTH,
        "Is everything installed and configured?",
        [
            ("", "Tools, settings, lists, directories, systemd units"),
            (
                "--config",
                "Only the configuration (syntax, rights, values) and the lists"
            )
        ],
        ["sudo axiom check", "sudo axiom check --config"]
    ),
    command!(
        "health",
        "LOOK (changes nothing unless said)",
        BOTH,
        "SMART, RAID and kernel log",
        [
            ("", "Show the open findings (same as 'health status')"),
            ("status", "Show the open findings"),
            ("run", "Run the health checks now"),
            (
                "accept",
                "Accept today's SMART counters as the new baseline (on the Pi also the Btrfs readings)"
            )
        ],
        ["sudo axiom health run"]
    ),
    command!(
        "history",
        "LOOK (changes nothing unless said)",
        BOTH,
        "The event archive",
        [
            ("", "Size, event count and time span (same as 'status')"),
            ("status", "Size, event count and time span"),
            ("show [--days N] [--month YYYY-MM]", "Show events"),
            (
                "show [--kind KIND] [--grep TEXT]",
                "Filter events by kind (several with commas; 'updates' = pkg,ctu) or text"
            ),
            (
                "forecast-reset system|data|backup|pi",
                "Start the forecast of a disk anew; the chart keeps its history"
            ),
            (
                "forecast-skip system|data|backup|pi [DATE [TIME]] [--undo]",
                "List the changes of a disk; with a date leave that one out of the forecast, or take it back"
            )
        ],
        ["sudo axiom history show --days 2"]
    ),
    command!(
        "diagnose",
        "LOOK (changes nothing unless said)",
        BOTH,
        "Redacted export you may pass on",
        [
            ("", "Write the export to a file"),
            ("--print", "Print it instead")
        ],
        ["sudo axiom diagnose --print"]
    ),
    command!(
        "nightly",
        "NIGHTLY RUN AND UPDATES",
        SERVER,
        "The whole night in one run",
        [
            (
                "",
                "Asks first, then: backup, updates, apps, reboot decision"
            ),
            ("--dry-run", "Show the plan only")
        ],
        ["sudo axiom nightly --dry-run"]
    ),
    command!(
        "updates",
        "NIGHTLY RUN AND UPDATES",
        BOTH,
        "apt and containers (the Pi: apt only)",
        [
            (
                "",
                "Same as 'updates check'; on the Pi as 'updates simulate'"
            ),
            ("check", "Server: check the preconditions; changes nothing"),
            ("simulate", "Show the apt changes; installs nothing"),
            (
                "pull",
                "Server: pull container images; containers keep running"
            ),
            (
                "run [--dry-run]",
                "Apply the allowed updates; on the server restart containers"
            ),
            (
                "run --only|--skip KINDS",
                "KINDS: system,containers (the Pi has system only)"
            ),
            (
                "history",
                "Server: the old images kept for a way back (shows only)"
            )
        ],
        ["sudo axiom updates run --only system"]
    ),
    command!(
        "apps",
        "NIGHTLY RUN AND UPDATES",
        SERVER,
        "Nextcloud apps",
        [
            (
                "update",
                "Update the apps if today is the configured weekday"
            ),
            ("update --now", "Update the apps today"),
            ("update --dry-run", "Show what would happen")
        ],
        ["sudo axiom apps update --now"]
    ),
    command!(
        "reboot",
        "NIGHTLY RUN AND UPDATES",
        SERVER,
        "Planned reboot",
        [
            ("", "Same as 'reboot evaluate'"),
            ("evaluate", "Show reasons and blockers; never reboots"),
            ("run [--dry-run]", "REBOOTS if needed and safe"),
            ("run --test", "REBOOTS even if not needed"),
            (
                "now",
                "Restart by hand: stops the services cleanly, then REBOOTS"
            )
        ],
        ["sudo axiom reboot evaluate"]
    ),
    command!(
        "poweroff",
        "NIGHTLY RUN AND UPDATES",
        SERVER,
        "Power off by hand, with the services stopped cleanly",
        [("", "Stops the services and Nextcloud AIO, then POWERS OFF")],
        ["sudo axiom poweroff"]
    ),
    command!(
        "backup",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "Local Borg backup",
        [
            ("run", "Back up now; services stand still meanwhile"),
            ("run --dry-run", "Show what would happen"),
            (
                "coverage",
                "List paths of running services that no backup target contains"
            ),
            (
                "coverage --ignore /PATH \"REASON\"",
                "Exclude a path from that list on purpose"
            ),
            ("check", "Check the Borg repository; depth by date"),
            ("check --quick", "Faster check"),
            ("check --full", "Full check (takes long)")
        ],
        ["sudo axiom backup run --dry-run"]
    ),
    command!(
        "restore",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "Get files back from Borg (into a new directory)",
        [
            ("list", "The newest archives"),
            (
                "files ARCHIVE [TEXT]",
                "The paths of an archive that contain TEXT"
            ),
            (
                "get ARCHIVE PATH... --to NEWDIR",
                "Extract into a directory that is new"
            ),
            (
                "system --disk DEVICE --repo REPO",
                "After the loss of the system disk, from a live system: partitions it as before and brings system and services back, from Borg (Btrfs root; see docs/operations.md)"
            ),
            (
                "nextcloud [ARCHIVE]",
                "Put Nextcloud AIO back to an archive (default: the newest): replaces its data, database and settings, after you typed 'restore'"
            ),
            (
                "mount [DAY] [DIR] [--for 2h]",
                "Mount all archives of one backup state (DAY = YYYY-MM-DD or latest) as one read-only tree; DIR defaults to /mnt/axiom-stand; --for ends the mount by itself (90m, 2h)"
            ),
            (
                "mount --all [DIR] [--for 2h]",
                "The same for every day: one tree DIR/YYYY-MM-DD each"
            ),
            (
                "umount [DIR]",
                "Undo the mount (a mounted repository blocks the night's backup)"
            )
        ],
        [
            "sudo axiom restore list",
            "sudo axiom restore get latest etc/hosts --to /root/back"
        ]
    ),
    command!(
        "aio",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "Nextcloud AIO",
        [
            ("", "Same as 'aio status'"),
            ("status", "State of AIO (exit 1 unless ready)"),
            ("backup [--dry-run]", "Run and verify the AIO daily backup"),
            (
                "backup --own",
                "Back up AIO with AXIOM instead (trial for AIO_OWN_BACKUP)"
            )
        ],
        ["sudo axiom aio status"]
    ),
    command!(
        "start",
        "SERVICES",
        SERVER,
        "Switch things on by hand",
        [
            ("aio", "Start Nextcloud AIO (without updates)"),
            ("services", "Start the managed Compose projects"),
            ("all", "Both; removes the monitor hold"),
            ("NAME", "Start one managed Compose project")
        ],
        ["sudo axiom start aio"]
    ),
    command!(
        "stop",
        "SERVICES",
        SERVER,
        "Switch things off by hand (holds the monitor)",
        [
            ("aio", "Stop Nextcloud AIO"),
            ("services", "Stop the managed Compose projects"),
            ("all", "Both"),
            (
                "NAME",
                "Stop one managed Compose project; the monitor keeps quiet about it"
            )
        ],
        ["sudo axiom stop aio"]
    ),
    command!(
        "restart",
        "SERVICES",
        SERVER,
        "Stop, apply the Compose file again, start",
        [
            ("aio", "Nextcloud AIO with its master container"),
            ("services", "The managed Compose projects"),
            ("all", "Both"),
            ("NAME", "One managed Compose project")
        ],
        ["sudo axiom restart aio"]
    ),
    command!(
        "maintenance",
        "SERVICES",
        SERVER,
        "Set the maintenance page by hand",
        [
            ("", "What it is set for by hand"),
            (
                "on all|NAME|HOST...",
                "Put it in front of these sites, also while they run (NAME: a Compose project or aio)"
            ),
            (
                "off [NAME|HOST...]",
                "Take it down again, without a name everywhere"
            )
        ],
        ["sudo axiom maintenance on photos"]
    ),
    command!(
        "snapshot",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "System snapshots and way back (Btrfs on /)",
        [
            ("", "Same as 'snapshot list'"),
            ("list", "The snapshots, and the systems that were replaced"),
            ("create", "Create a snapshot now and prune old ones"),
            (
                "rollback NAME [--yes]",
                "Go back to it at the next restart; data stays"
            )
        ],
        ["sudo axiom snapshot list"]
    ),
    command!(
        "storage",
        "SECOND COPY (offsite)",
        PI,
        "Jobs of the Pi that holds the second copy",
        [
            (
                "pull",
                "Fetch the backup from the server now, then snapshot"
            ),
            (
                "pull --dry-run",
                "Check disk, key and server and show the retention plan; transfers nothing"
            ),
            (
                "scrub",
                "Btrfs scrub of the backup disk and every other Btrfs"
            ),
            ("scrub --dry-run", "Show what the scrub would do"),
            (
                "balance [--dry-run]",
                "Balance a Btrfs that can make no new chunk (every 10 minutes)"
            ),
            (
                "defrag [--dry-run]",
                "Rewrite every Btrfs, where it fits into the free space"
            ),
            (
                "tidy [--dry-run]",
                "Measure single folders and rewrite one that wastes much (weekly)"
            ),
            (
                "rejoin [--dry-run]",
                "Take up a Btrfs device that is back (BTRFS_REJOIN)"
            ),
            (
                "mount",
                "Mount a missing Btrfs, if need be degraded (run at boot)"
            ),
            (
                "superblocks UUID",
                "Compare the superblocks of a Btrfs mirror before its mount (run by udev)"
            )
        ],
        ["sudo axiom storage pull"]
    ),
    command!(
        "disk-check",
        "INTERNAL",
        BOTH,
        "Report after a restart (by the tick)",
        [("--boot", "The report after a restart")],
        [],
        internal
    ),
    command!(
        "offsite",
        "SECOND COPY (offsite)",
        SERVER,
        "The server's side of the Pi's pull",
        [
            ("", "Same as 'offsite check'"),
            ("check", "Rehearse the gate; changes nothing")
        ],
        ["sudo axiom offsite check"]
    ),
    command!(
        "schedule",
        "SCHEDULE AND ALERTS",
        BOTH,
        "When the jobs run ('axiom schedule help')",
        [
            ("", "All jobs with next run and last result"),
            ("JOB", "One job with its next five runs"),
            ("JOB EXPRESSION|default|off", "Change when it runs"),
            (
                "pause JOB|all [--for DURATION] [--reason TEXT]",
                "Pause until resume (or for a time)"
            ),
            ("resume JOB|all", "End a pause"),
            (
                "reset JOB|all",
                "Forget the record of a job; it counts again from its next slot"
            ),
            ("run JOB", "Start a job now"),
            (
                "JOB once HH:MM|off",
                "Move only the next run to another time"
            ),
            ("check", "Check the file; show what would run")
        ],
        [
            "sudo axiom schedule nightly 02:30",
            "sudo axiom schedule pause nightly --reason \"import\""
        ]
    ),
    command!(
        "versions",
        "SCHEDULE AND ALERTS",
        BOTH,
        "Watched software, upgrade notes",
        [
            ("", "The table (newest versions come from a daily cache)"),
            ("--refresh", "Fetch the newest versions now first"),
            ("notes [AREA]", "Checklists for major upgrades")
        ],
        ["sudo axiom versions", "axiom versions notes debian"]
    ),
    command!(
        "monitor",
        "SCHEDULE AND ALERTS",
        BOTH,
        "Alerts",
        [
            ("", "Same as 'monitor status'"),
            ("status", "State of the monitor"),
            (
                "hold [MINUTES]",
                "Silence alerts (default 60, at most 1440)"
            ),
            ("release", "End the silence"),
            (
                "mute KEY",
                "No reminders about one finding until it says something new"
            ),
            ("unmute KEY", "Reminders about it again"),
            (
                "dismiss KEY",
                "Take a finding off the list until it says something new"
            ),
            (
                "expect-load DURATION|off [--reason TEXT]",
                "Wanted high load (an import): alarm only above twice the limit"
            ),
            ("run [--dry-run]", "Run all checks now"),
            ("log-sample [SINCE]", "Errors of the watched logs (24h, 7d)")
        ],
        [
            "sudo axiom monitor hold 120",
            "sudo axiom monitor expect-load 3w --reason \"photo import\""
        ]
    ),
    command!(
        "notify",
        "SCHEDULE AND ALERTS",
        BOTH,
        "Test and count the messages",
        [
            ("test [info|alert] [TEXT]", "Send a test message"),
            (
                "nightly-sample",
                "Send the nightly message with example data"
            ),
            (
                "send info|both|alert SUBJECT [TEXT]",
                "Send a message (for own scripts; both = e-mail too)"
            ),
            ("history [DAYS]", "What was sent how often (7d)")
        ],
        [
            "sudo axiom notify test alert \"Hello\"",
            "sudo axiom notify history 30d"
        ]
    ),
    command!(
        "setup",
        "SETUP AND MAINTENANCE",
        BOTH,
        "Create directories, configuration, units",
        [
            ("", "CHANGES THE SYSTEM: set up what is missing"),
            (
                "--role service-node|storage-node",
                "Say what this machine is (or both, comma-separated); asked at a terminal"
            ),
            ("--enable-timers", "Also start the timers")
        ],
        ["sudo axiom setup --role service-node --enable-timers"]
    ),
    command!(
        "config",
        "SETUP AND MAINTENANCE",
        BOTH,
        "Configuration files",
        [
            ("", "Same as 'check --config'"),
            ("sync", "Add missing settings")
        ],
        ["sudo axiom config sync"]
    ),
    command!(
        "self-update",
        "SETUP AND MAINTENANCE",
        BOTH,
        "Update AXIOM itself",
        [
            ("", "INSTALLS the newest release"),
            ("--check", "Only look for a newer release"),
            ("--version X.Y.Z", "Install exactly this newer release"),
            ("--build", "Build from source instead"),
            ("--rollback", "Back to the previous version")
        ],
        ["sudo axiom self-update --check"]
    ),
    command!(
        "completion",
        "SETUP AND MAINTENANCE",
        BOTH,
        "The Tab key completes commands and names",
        [("bash", "Print the script; 'axiom setup' installs it")],
        ["source <(axiom completion bash)"]
    ),
    command!(
        "version",
        "SETUP AND MAINTENANCE",
        BOTH,
        "Show the installed version",
        [("", "Show the version")],
        []
    ),
    command!(
        "web",
        "SETUP AND MAINTENANCE",
        SERVER,
        "Web cockpit",
        [
            ("enroll", "Make the secret for its codes (shown once)"),
            ("enroll --new", "Replace it: locks all browsers"),
            ("update", "Timer: write page and data"),
            ("space", "Timer: measure who uses the space"),
            ("gate", "Service: checks codes and passkeys"),
            ("feed", "Service: what happens right now"),
            ("count", "Service: internet and home network, live")
        ],
        ["sudo axiom web enroll"]
    ),
    command!(
        "tick",
        "INTERNAL",
        BOTH,
        "Timer entry point, every minute",
        [
            ("", "Start the jobs that are due"),
            ("--dry-run", "Only show them")
        ],
        [],
        internal
    ),
    command!(
        "script",
        "INTERNAL",
        BOTH,
        "Entry point of the tick for an own script",
        [("NAME", "Run the script now, in this terminal")],
        [],
        internal
    ),
    command!(
        "boot",
        "INTERNAL",
        SERVER,
        "Recovery after a boot",
        [(
            "recover [--dry-run]",
            "Recover Docker, mounts, AIO and services"
        )],
        [],
        internal
    ),
];

impl Command {
    /// The role a machine needs to run the command (V-086); none for a
    /// command of every machine.
    pub(super) fn needs(&self) -> Option<crate::roles::Role> {
        match self.machine {
            SERVER => Some(crate::roles::Role::Service),
            PI => Some(crate::roles::Role::Storage),
            _ => None,
        }
    }

    /// False for the commands that only timers, jobs and SSH start.
    pub(super) fn is_public(&self) -> bool {
        self.kind == Kind::Normal
    }

    /// True if a machine with `roles` can use the command; a machine without
    /// a role yet can use all (it is being set up).
    pub(super) fn fits(&self, roles: crate::roles::Roles) -> bool {
        roles.is_empty() || self.needs().is_none_or(|role| roles.has(role))
    }
}

/// Why `words` cannot run on a machine with `roles`, if it cannot (V-086).
pub(super) fn refusal(words: &[&str], roles: crate::roles::Roles) -> Option<String> {
    let name = *words.first()?;
    // The server checks, mounts and rejoins its own Btrfs with these, though
    // the group belongs to the Pi (V-378, V-379).
    if matches!(
        words,
        [
            "storage",
            "scrub"
                | "rejoin"
                | "mount"
                | "superblocks"
                | "defrag"
                | "tidy"
                | "balance"
                | "snapshot",
            ..
        ]
    ) {
        return None;
    }
    let command = find(name)?;
    if command.fits(roles) {
        return None;
    }
    let (what, role) = match command.needs()? {
        crate::roles::Role::Service => ("the server", "service-node"),
        crate::roles::Role::Storage => ("the Pi that holds the second copy", "storage-node"),
    };
    Some(format!(
        "'{name}' is a command of {what} (role {role}); it does not exist on this machine (role {roles}). 'axiom help --all' shows every command."
    ))
}

/// The command of that name.
pub(super) fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// Appends `left` in a column and `text` wrapped beside it.
fn row(out: &mut String, indent: usize, left: &str, text: &str) {
    let mut line = format!("{:indent$}{left}", "");
    if line.len() + 2 > COLUMN {
        out.push_str(&line);
        out.push('\n');
        line.clear();
    }
    let _ = write!(line, "{:1$}", "", COLUMN - line.len());
    for word in text.split(' ') {
        if line.len() > COLUMN && line.len() + 1 + word.len() > WIDTH {
            out.push_str(&line);
            out.push('\n');
            line = " ".repeat(COLUMN);
        }
        if line.len() > COLUMN {
            line.push(' ');
        }
        line.push_str(word);
    }
    out.push_str(line.trim_end());
    out.push('\n');
}

fn section(out: &mut String, command: &Command) {
    let _ = writeln!(
        out,
        "\n  {:<16}{}  [{}]",
        command.name, command.summary, command.machine
    );
    for (args, what) in command.usage {
        let left = if args.is_empty() {
            command.name.to_owned()
        } else {
            format!("{} {args}", command.name)
        };
        row(out, 4, &left, what);
    }
}

/// The text with the commands that suit `roles`; `internal` adds the
/// internal ones and (as `help --all`) the commands of every machine.
fn listing(internal: bool, roles: crate::roles::Roles) -> String {
    let mut out = String::from(
        "Usage: axiom [--debug] COMMAND\n\n\
         Run as root (sudo). The machine a command is meant for is shown in [ ].\n",
    );
    let shown = |c: &Command| internal || c.fits(roles);
    for group in GROUPS {
        let _ = write!(out, "\n\n{group}\n");
        for command in COMMANDS
            .iter()
            .filter(|c| c.group == group && c.kind == Kind::Normal && shown(c))
        {
            section(&mut out, command);
        }
    }
    if internal {
        out.push_str("\n\nINTERNAL (started by timers, jobs and SSH)\n");
        for command in COMMANDS.iter().filter(|c| c.kind == Kind::Internal) {
            section(&mut out, command);
        }
        row(
            &mut out,
            4,
            "offsite serve",
            "Forced command of backup-puller: serve one pull",
        );
    }
    out.push_str(
        "\n\nOne command in detail:  axiom help COMMAND   or   axiom COMMAND --help\n\
         Every command, also those of the other machine:  axiom help --all\n",
    );
    out
}

/// The overview of what suits a machine with `roles`.
pub(super) fn overview(roles: crate::roles::Roles) -> String {
    listing(false, roles)
}

/// Every command, also those of the other machine, the internal ones and
/// the SSH command of the Pi.
pub(super) fn all() -> String {
    listing(true, crate::roles::Roles::ALL)
}

/// The page of one command.
pub(super) fn command(name: &str) -> Option<String> {
    let command = find(name)?;
    let mut out = format!(
        "Usage: axiom {name} ...\n\n{}\nMeant for: {}\n\nCOMMANDS\n\n",
        command.summary, command.machine
    );
    for (args, what) in command.usage {
        let left = format!("axiom {name} {args}");
        row(&mut out, 2, left.trim_end(), what);
    }
    if !command.examples.is_empty() {
        out.push_str("\nEXAMPLES\n\n");
        for example in command.examples {
            let _ = writeln!(out, "  {example}");
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roles::{Role, Roles};

    /// 0.19.0: `axiom-mount.service` failed on the server, because the group
    /// `storage` was refused there; the jobs `storage-scrub` and
    /// `storage-rejoin` would have been refused too.
    #[test]
    fn no_job_and_no_unit_calls_a_command_that_its_machine_refuses() {
        for role in Role::ALL {
            let roles = Roles::of(&[role]);
            for spec in crate::tick::conf::SPECS {
                if spec.roles.contains(&role) {
                    assert_eq!(refusal(spec.command, roles), None, "{}", spec.name);
                }
            }
        }
        // The units that run a command of AXIOM; the gate is of the server.
        let server = Roles::of(&[Role::Service]);
        for (unit, text) in crate::units::files(server, true) {
            for line in text.lines() {
                if let Some(command) = line.strip_prefix("ExecStart=/usr/local/bin/axiom ") {
                    let words: Vec<&str> = command.split_whitespace().collect();
                    assert_eq!(refusal(&words, server), None, "{unit}");
                }
            }
        }
        // The other commands of the group stay with the Pi.
        assert!(refusal(&["storage", "pull"], server).is_some());
    }

    /// `docs/commands.md`: the same table as the help, for reading in the
    /// repository.
    fn markdown() -> String {
        let cell = |text: &str| text.replace('|', "\\|");
        let mut out = "# Commands\n\n<!-- Generated from src/cli/help.rs: do not edit. \
Renew with `AXIOM_BLESS=1 cargo test --lib the_command_list`. -->\n\n\
The same as `axiom help`. `--dry-run` shows the plan and changes nothing. \
What the runs do step by step: [runs.md](runs.md).\n"
            .to_owned();
        for group in GROUPS {
            let _ = writeln!(out, "\n## {group}");
            for command in COMMANDS.iter().filter(|c| c.group == group) {
                let note = match command.kind {
                    Kind::Normal => "",
                    Kind::Internal => ", started by AXIOM itself",
                };
                let _ = writeln!(
                    out,
                    "\n### `axiom {}`\n\n{} ({}{note})\n\n| Command | Does |\n|---|---|",
                    command.name, command.summary, command.machine
                );
                for (args, what) in command.usage {
                    let left = format!("axiom {} {args}", command.name);
                    let _ = writeln!(out, "| `{}` | {} |", cell(left.trim_end()), cell(what));
                }
            }
        }
        out
    }

    #[test]
    fn the_command_list_in_docs_is_current() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/commands.md");
        if std::env::var_os("AXIOM_BLESS").is_some() {
            std::fs::write(&file, markdown()).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            markdown(),
            "run: AXIOM_BLESS=1 cargo test --lib the_command_list"
        );
    }
}
