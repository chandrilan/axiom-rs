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
    internal: bool,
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
            internal: command!(@internal $($internal)?),
        }
    };
    (@internal) => { false };
    (@internal internal) => { true };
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
            ("--json", "The same as JSON")
        ],
        ["sudo axiom status"]
    ),
    command!(
        "check",
        "LOOK (changes nothing unless said)",
        BOTH,
        "Is everything installed and configured?",
        [("", "Tools, settings, lists, directories, systemd units")],
        ["sudo axiom check"]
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
                "Accept today's SMART counters as the new baseline"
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
                "Filter events by kind or text"
            ),
            ("import [DIR]", "Import the old Bash archive (repeatable)")
        ],
        ["sudo axiom history show --days 2"]
    ),
    command!(
        "state",
        "LOOK (changes nothing unless said)",
        BOTH,
        "All state files, readable",
        [
            ("", "Show them (same as 'state show')"),
            ("show [--json]", "Show them, optionally as JSON")
        ],
        []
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
        SERVER,
        "apt, Docker and container updates",
        [
            ("", "Same as 'updates check'"),
            ("check", "Check the preconditions; changes nothing"),
            ("simulate", "Show the apt changes; installs nothing"),
            ("pull", "Pull container images; containers keep running"),
            (
                "run [--dry-run]",
                "Apply the allowed updates and restart containers"
            ),
            ("run --only|--skip KINDS", "KINDS: system,containers"),
            ("rollback", "Show the old images kept for a way back")
        ],
        ["sudo axiom updates run --only containers"]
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
            ("run --test", "REBOOTS even if not needed")
        ],
        ["sudo axiom reboot evaluate"]
    ),
    command!(
        "backup",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "Local Borg backup",
        [
            ("run", "Back up now; services stand still meanwhile"),
            ("run --dry-run", "Show what would happen")
        ],
        ["sudo axiom backup run --dry-run"]
    ),
    command!(
        "borg",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "Check the Borg repositories",
        [
            ("check", "Check both; depth by date"),
            ("check --quick", "Faster check"),
            ("check --full", "Full check (takes long)")
        ],
        ["sudo axiom borg check --quick"]
    ),
    command!(
        "aio",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "Nextcloud AIO",
        [
            ("", "Same as 'aio status'"),
            ("status", "State of AIO (exit 1 unless ready)"),
            ("backup [--dry-run]", "Run and verify the AIO daily backup")
        ],
        ["sudo axiom aio status"]
    ),
    command!(
        "timeshift",
        "BACKUP AND SNAPSHOTS",
        SERVER,
        "System snapshots",
        [
            ("", "Same as 'timeshift status'"),
            ("status", "Device, snapshots and deviations"),
            ("snapshot", "Create a snapshot now and prune old ones"),
            (
                "setup [--dry-run]",
                "Configure Timeshift the way AXIOM needs it"
            ),
            (
                "setup --restore FILE",
                "Restore a saved Timeshift configuration"
            )
        ],
        ["sudo axiom timeshift status"]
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
            ("scrub", "Btrfs scrub of the backup disk"),
            ("scrub --dry-run", "Show what the scrub would do")
        ],
        ["sudo axiom storage pull"]
    ),
    command!(
        "disk-check",
        "SECOND COPY (offsite)",
        BOTH,
        "Watch the backup disk",
        [
            ("", "Disk present, SMART, Btrfs counters"),
            ("--boot", "The report after a restart")
        ],
        ["sudo axiom disk-check"]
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
        "previews",
        "SERVICES",
        SERVER,
        "Nextcloud previews",
        [
            ("", "Same as 'previews status'"),
            ("status", "Show the last run"),
            ("run", "Generate previews now")
        ],
        []
    ),
    command!(
        "dyndns",
        "SERVICES",
        SERVER,
        "DynDNS",
        [
            ("", "Same as 'dyndns status'"),
            ("status", "Show the last run and open problems"),
            ("update", "Check the addresses, update on a change"),
            ("update --force", "Update even without a change")
        ],
        ["sudo axiom dyndns update"]
    ),
    command!(
        "tools",
        "SERVICES",
        SERVER,
        "Versions of the core tools",
        [
            ("", "Same as 'tools status'"),
            ("status", "Show the recorded versions"),
            ("check", "Record versions, report changes, check smartd")
        ],
        []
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
            ("pause JOB|all [DURATION]", "Pause (default 1h, at most 7d)"),
            ("resume JOB|all", "End a pause"),
            ("run JOB", "Start a job now"),
            ("check", "Check the file; show what would run")
        ],
        [
            "sudo axiom schedule nightly 02:30",
            "sudo axiom schedule pause all 2h"
        ]
    ),
    command!(
        "monitor",
        "SCHEDULE AND ALERTS",
        SERVER,
        "Alerts",
        [
            ("", "Same as 'monitor status'"),
            ("status", "State of the monitor"),
            (
                "hold [MINUTES]",
                "Silence alerts (default 60, at most 1440)"
            ),
            ("release", "End the silence"),
            ("run [--dry-run]", "Run all checks now"),
            ("log-sample [SINCE]", "Errors of the watched logs (24h, 7d)")
        ],
        ["sudo axiom monitor hold 120"]
    ),
    command!(
        "notify",
        "SCHEDULE AND ALERTS",
        BOTH,
        "Test the messages",
        [
            ("test [info|alert] [TEXT]", "Send a test message"),
            (
                "nightly-sample",
                "Send the nightly message with example data"
            )
        ],
        ["sudo axiom notify test alert \"Hello\""]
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
            ("", "Same as 'config validate'"),
            ("validate", "Check syntax, rights and values"),
            ("sync", "Add missing settings"),
            ("migrate", "Convert the old files to TOML (once)")
        ],
        ["sudo axiom config validate"]
    ),
    command!(
        "lists",
        "SETUP AND MAINTENANCE",
        BOTH,
        "Lists of targets, projects and URLs",
        [
            ("", "Same as 'lists validate'"),
            ("validate [--syntax-only]", "Check the lists")
        ],
        []
    ),
    command!(
        "self-update",
        "SETUP AND MAINTENANCE",
        BOTH,
        "Update AXIOM itself",
        [
            ("", "INSTALLS the newest release"),
            ("--check", "Only look for a newer release"),
            ("--build", "Build from source instead"),
            ("--rollback", "Back to the previous version")
        ],
        ["sudo axiom self-update --check"]
    ),
    command!(
        "upgrade-notes",
        "SETUP AND MAINTENANCE",
        BOTH,
        "Checklists for major upgrades",
        [("", "List the areas"), ("AREA", "Show one checklist")],
        []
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
    command!(
        "signups",
        "INTERNAL",
        SERVER,
        "Sign-up page jobs (off by default)",
        [
            ("notify", "Report notices"),
            ("rebuild", "Rebuild the stack")
        ],
        [],
        internal
    ),
];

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

fn listing(internal: bool) -> String {
    let mut out = String::from(
        "Usage: axiom [--debug] COMMAND\n\n\
         Run as root (sudo). The machine a command is meant for is shown in [ ].\n",
    );
    for group in GROUPS {
        let _ = write!(out, "\n\n{group}\n");
        for command in COMMANDS.iter().filter(|c| c.group == group) {
            section(&mut out, command);
        }
    }
    if internal {
        out.push_str("\n\nINTERNAL (started by timers, jobs and SSH)\n");
        for command in COMMANDS.iter().filter(|c| c.internal) {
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
         Internal commands:      axiom help --all\n",
    );
    out
}

/// The overview.
pub(super) fn overview() -> String {
    listing(false)
}

/// The overview with the internal commands.
pub(super) fn all() -> String {
    listing(true)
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
