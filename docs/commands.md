# Commands

<!-- Generated from src/cli/help.rs: do not edit. Renew with `AXIOM_BLESS=1 cargo test --lib the_command_list`. -->

The same as `axiom help`. `--dry-run` shows the plan and changes nothing. What the runs do step by step: [runs.md](runs.md).

## LOOK (changes nothing unless said)

### `axiom status`

State of everything at a glance (server and Pi)

| Command | Does |
|---|---|
| `axiom status` | Boot, runs, backups, incidents, services, schedules |
| `axiom status --state [--json]` | All state files, readable |
| `axiom status --json` | The same as JSON |

### `axiom watch`

Look into what runs now (server and Pi)

| Command | Does |
|---|---|
| `axiom watch` | Every job at work, and the log of a maintenance run as it grows; Ctrl+C ends only the look |
| `axiom watch JOB` | The output of one job, as it grows while it runs |

### `axiom check`

Is everything installed and configured? (server and Pi)

| Command | Does |
|---|---|
| `axiom check` | Tools, settings, lists, directories, systemd units |
| `axiom check --config` | Only the configuration (syntax, rights, values) and the lists |

### `axiom health`

SMART, RAID and kernel log (server and Pi)

| Command | Does |
|---|---|
| `axiom health` | Show the open findings (same as 'health status') |
| `axiom health status` | Show the open findings |
| `axiom health run` | Run the health checks now |
| `axiom health accept` | Accept today's SMART counters as the new baseline (on the Pi also the Btrfs readings) |

### `axiom history`

The event archive (server and Pi)

| Command | Does |
|---|---|
| `axiom history` | Size, event count and time span (same as 'status') |
| `axiom history status` | Size, event count and time span |
| `axiom history show [--days N] [--month YYYY-MM]` | Show events |
| `axiom history show [--kind KIND] [--grep TEXT]` | Filter events by kind (several with commas; 'updates' = pkg,ctu) or text |
| `axiom history forecast-reset system\|data\|backup\|pi` | Start the forecast of a disk anew; the chart keeps its history |
| `axiom history forecast-skip system\|data\|backup\|pi [DATE [TIME]] [--undo]` | List the changes of a disk; with a date leave that one out of the forecast, or take it back |

### `axiom diagnose`

Redacted export you may pass on (server and Pi)

| Command | Does |
|---|---|
| `axiom diagnose` | Write the export to a file |
| `axiom diagnose --print` | Print it instead |

## NIGHTLY RUN AND UPDATES

### `axiom nightly`

The whole night in one run (server)

| Command | Does |
|---|---|
| `axiom nightly` | Asks first, then: backup, updates, apps, reboot decision |
| `axiom nightly --dry-run` | Show the plan only |

### `axiom updates`

apt and containers (the Pi: apt only) (server and Pi)

| Command | Does |
|---|---|
| `axiom updates` | Same as 'updates check'; on the Pi as 'updates simulate' |
| `axiom updates check` | Server: check the preconditions; changes nothing |
| `axiom updates simulate` | Show the apt changes; installs nothing |
| `axiom updates pull` | Server: pull container images; containers keep running |
| `axiom updates run [--dry-run]` | Apply the allowed updates; on the server restart containers |
| `axiom updates run --only\|--skip KINDS` | KINDS: system,containers (the Pi has system only) |
| `axiom updates history` | Server: the old images kept for a way back (shows only) |

### `axiom apps`

Nextcloud apps (server)

| Command | Does |
|---|---|
| `axiom apps update` | Update the apps if today is the configured weekday |
| `axiom apps update --now` | Update the apps today |
| `axiom apps update --dry-run` | Show what would happen |

### `axiom reboot`

Planned reboot (server)

| Command | Does |
|---|---|
| `axiom reboot` | Same as 'reboot evaluate' |
| `axiom reboot evaluate` | Show reasons and blockers; never reboots |
| `axiom reboot run [--dry-run]` | REBOOTS if needed and safe |
| `axiom reboot run --test` | REBOOTS even if not needed |
| `axiom reboot now` | Restart by hand: stops the services cleanly, then REBOOTS |

### `axiom poweroff`

Power off by hand, with the services stopped cleanly (server)

| Command | Does |
|---|---|
| `axiom poweroff` | Stops the services and Nextcloud AIO, then POWERS OFF |

## BACKUP AND SNAPSHOTS

### `axiom backup`

Local Borg backup (server)

| Command | Does |
|---|---|
| `axiom backup run` | Back up now; services stand still meanwhile |
| `axiom backup run --dry-run` | Show what would happen |
| `axiom backup coverage` | List paths of running services that no backup target contains |
| `axiom backup coverage --ignore /PATH "REASON"` | Exclude a path from that list on purpose |
| `axiom backup check` | Check the Borg repository; depth by date |
| `axiom backup check --quick` | Faster check |
| `axiom backup check --full` | Full check (takes long) |

### `axiom restore`

Get files back from Borg (into a new directory) (server)

| Command | Does |
|---|---|
| `axiom restore list` | The newest archives |
| `axiom restore files ARCHIVE [TEXT]` | The paths of an archive that contain TEXT |
| `axiom restore get ARCHIVE PATH... --to NEWDIR` | Extract into a directory that is new |
| `axiom restore system --disk DEVICE --repo REPO` | After the loss of the system disk, from a live system: partitions it as before and brings system and services back, from Borg (Btrfs root; see docs/operations.md) |
| `axiom restore nextcloud [ARCHIVE]` | Put Nextcloud AIO back to an archive (default: the newest): replaces its data, database and settings, after you typed 'restore' |
| `axiom restore mount [DAY] [DIR] [--for 2h]` | Mount all archives of one backup state (DAY = YYYY-MM-DD or latest) as one read-only tree; DIR defaults to /mnt/axiom-stand; --for ends the mount by itself (90m, 2h) |
| `axiom restore mount --all [DIR] [--for 2h]` | The same for every day: one tree DIR/YYYY-MM-DD each |
| `axiom restore umount [DIR]` | Undo the mount (a mounted repository blocks the night's backup) |

### `axiom aio`

Nextcloud AIO (server)

| Command | Does |
|---|---|
| `axiom aio` | Same as 'aio status' |
| `axiom aio status` | State of AIO (exit 1 unless ready) |
| `axiom aio backup [--dry-run]` | Run and verify the AIO daily backup |
| `axiom aio backup --own` | Back up AIO with AXIOM instead (trial for AIO_OWN_BACKUP) |

### `axiom snapshot`

System snapshots and way back (Btrfs on /) (server)

| Command | Does |
|---|---|
| `axiom snapshot` | Same as 'snapshot list' |
| `axiom snapshot list` | The snapshots, and the systems that were replaced |
| `axiom snapshot create` | Create a snapshot now and prune old ones |
| `axiom snapshot rollback NAME [--yes]` | Go back to it at the next restart; data stays |

## SECOND COPY (offsite)

### `axiom storage`

Jobs of the Pi that holds the second copy (Pi)

| Command | Does |
|---|---|
| `axiom storage pull` | Fetch the backup from the server now, then snapshot |
| `axiom storage pull --dry-run` | Check disk, key and server and show the retention plan; transfers nothing |
| `axiom storage scrub` | Btrfs scrub of the backup disk and every other Btrfs |
| `axiom storage scrub --dry-run` | Show what the scrub would do |
| `axiom storage balance [--dry-run]` | Balance a Btrfs that can make no new chunk (every 10 minutes) |
| `axiom storage defrag [--dry-run]` | Rewrite every Btrfs, where it fits into the free space |
| `axiom storage tidy [--dry-run]` | Measure single folders and rewrite one that wastes much (weekly) |
| `axiom storage rejoin [--dry-run]` | Take up a Btrfs device that is back (BTRFS_REJOIN) |
| `axiom storage mount` | Mount a missing Btrfs, if need be degraded (run at boot) |
| `axiom storage superblocks UUID` | Compare the superblocks of a Btrfs mirror before its mount (run by udev) |

### `axiom offsite`

The server's side of the Pi's pull (server)

| Command | Does |
|---|---|
| `axiom offsite` | Same as 'offsite check' |
| `axiom offsite check` | Rehearse the gate; changes nothing |

## SERVICES

### `axiom start`

Switch things on by hand (server)

| Command | Does |
|---|---|
| `axiom start aio` | Start Nextcloud AIO (without updates) |
| `axiom start services` | Start the managed Compose projects |
| `axiom start all` | Both; removes the monitor hold |
| `axiom start NAME` | Start one managed Compose project |

### `axiom stop`

Switch things off by hand (holds the monitor) (server)

| Command | Does |
|---|---|
| `axiom stop aio` | Stop Nextcloud AIO |
| `axiom stop services` | Stop the managed Compose projects |
| `axiom stop all` | Both |
| `axiom stop NAME` | Stop one managed Compose project; the monitor keeps quiet about it |

### `axiom restart`

Stop, apply the Compose file again, start (server)

| Command | Does |
|---|---|
| `axiom restart aio` | Nextcloud AIO with its master container |
| `axiom restart services` | The managed Compose projects |
| `axiom restart all` | Both |
| `axiom restart NAME` | One managed Compose project |

### `axiom maintenance`

Set the maintenance page by hand (server)

| Command | Does |
|---|---|
| `axiom maintenance` | What it is set for by hand |
| `axiom maintenance on all\|NAME\|HOST...` | Put it in front of these sites, also while they run (NAME: a Compose project or aio) |
| `axiom maintenance off [NAME\|HOST...]` | Take it down again, without a name everywhere |

## SCHEDULE AND ALERTS

### `axiom schedule`

When the jobs run ('axiom schedule help') (server and Pi)

| Command | Does |
|---|---|
| `axiom schedule` | All jobs with next run and last result |
| `axiom schedule JOB` | One job with its next five runs |
| `axiom schedule JOB EXPRESSION\|default\|off` | Change when it runs |
| `axiom schedule pause JOB\|all [--for DURATION] [--reason TEXT]` | Pause until resume (or for a time) |
| `axiom schedule resume JOB\|all` | End a pause |
| `axiom schedule reset JOB\|all` | Forget the record of a job; it counts again from its next slot |
| `axiom schedule run JOB` | Start a job now |
| `axiom schedule JOB once HH:MM\|off` | Move only the next run to another time |
| `axiom schedule check` | Check the file; show what would run |

### `axiom versions`

Watched software, upgrade notes (server and Pi)

| Command | Does |
|---|---|
| `axiom versions` | The table (newest versions come from a daily cache) |
| `axiom versions --refresh` | Fetch the newest versions now first |
| `axiom versions notes [AREA]` | Checklists for major upgrades |

### `axiom monitor`

Alerts (server and Pi)

| Command | Does |
|---|---|
| `axiom monitor` | Same as 'monitor status' |
| `axiom monitor status` | State of the monitor |
| `axiom monitor hold [MINUTES]` | Silence alerts (default 60, at most 1440) |
| `axiom monitor release` | End the silence |
| `axiom monitor mute KEY` | No reminders about one finding until it says something new |
| `axiom monitor unmute KEY` | Reminders about it again |
| `axiom monitor dismiss KEY` | Take a finding off the list until it says something new |
| `axiom monitor expect-load DURATION\|off [--reason TEXT]` | Wanted high load (an import): alarm only above twice the limit |
| `axiom monitor run [--dry-run]` | Run all checks now |
| `axiom monitor log-sample [SINCE]` | Errors of the watched logs (24h, 7d) |

### `axiom notify`

Test and count the messages (server and Pi)

| Command | Does |
|---|---|
| `axiom notify test [info\|alert] [TEXT]` | Send a test message |
| `axiom notify nightly-sample` | Send the nightly message with example data |
| `axiom notify send info\|both\|alert SUBJECT [TEXT]` | Send a message (for own scripts; both = e-mail too) |
| `axiom notify history [DAYS]` | What was sent how often (7d) |

## SETUP AND MAINTENANCE

### `axiom setup`

Create directories, configuration, units (server and Pi)

| Command | Does |
|---|---|
| `axiom setup` | CHANGES THE SYSTEM: set up what is missing |
| `axiom setup --role service-node\|storage-node` | Say what this machine is (or both, comma-separated); asked at a terminal |
| `axiom setup --enable-timers` | Also start the timers |

### `axiom config`

Configuration files (server and Pi)

| Command | Does |
|---|---|
| `axiom config` | Same as 'check --config' |
| `axiom config sync` | Add missing settings |

### `axiom self-update`

Update AXIOM itself (server and Pi)

| Command | Does |
|---|---|
| `axiom self-update` | INSTALLS the newest release |
| `axiom self-update --check` | Only look for a newer release |
| `axiom self-update --version X.Y.Z` | Install exactly this newer release |
| `axiom self-update --build` | Build from source instead |
| `axiom self-update --rollback` | Back to the previous version |

### `axiom completion`

The Tab key completes commands and names (server and Pi)

| Command | Does |
|---|---|
| `axiom completion bash` | Print the script; 'axiom setup' installs it |

### `axiom version`

Show the installed version (server and Pi)

| Command | Does |
|---|---|
| `axiom version` | Show the version |

### `axiom web`

Web cockpit (server)

| Command | Does |
|---|---|
| `axiom web enroll` | Make the secret for its codes (shown once) |
| `axiom web enroll --new` | Replace it: locks all browsers |
| `axiom web update` | Timer: write page and data |
| `axiom web space` | Timer: measure who uses the space |
| `axiom web gate` | Service: checks codes and passkeys |
| `axiom web feed` | Service: what happens right now |
| `axiom web count` | Service: internet and home network, live |
