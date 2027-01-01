# Architecture

One Cargo project: a library (`src/lib.rs`) plus a thin CLI (`src/main.rs`), no workspace. The tests define the behaviour, the decisions are in `DECISIONS.md`.

## Overview

```
 main.rs ──► cli ──► command (ops/<group>) ──► domain module (backup, updates, monitor, …)
                                                   │
             ┌────────────────┬──────────────┬─────┴──────┬───────────┐
           Runner          Notify/Http      history       lock/state   paths/config
     (external programs)   (Matrix, mail)   (SQLite)   (flock, marker)   (root, TOML)
```

Every domain module gets its outside world (programs, HTTP, clock, sleep, file root) from outside. Tests replace it with doubles and recorded output; in production it is `SystemRunner`, `UreqHttp` and `Paths::system()`.

## Modules

| Module | Task |
|--------|------|
| `error` | One error type with an exit status (1 failure, 2 usage, 3 configuration, 75 another run is active) |
| `paths` | All paths (`/etc/axiom`, `/var/lib/axiom`, `/var/log/axiom`, `/run/axiom`) relative to a replaceable root |
| `fsutil` | Atomic writing, private directories, permission check (no symlink, 0600/0700, owner root) |
| `redact` | Removes secret values (from 6 characters) from every text; used by log and messages |
| `config` | `config.toml` and `secrets.toml`, schema in code, type check, all errors collected (names only, never values); `config::parse` names key and line of a TOML error |
| `exec` | External programs behind `Runner` (`SystemRunner` real, `FakeRunner` for tests): time limit with process group, SIGTERM then SIGKILL, `LC_ALL=C`, repetition (`retry`) |
| `log` | Log lines in the documented format, redaction, stderr rules, run ID |
| `lock` | `flock` locks (maintenance, repository with an order rule, jobs); lock files stay |
| `state` | Run marker `active-run` (TOML): never overwritten, only the owner changes or deletes it; `begin` demands the proof `MaintenanceLock` |
| `history` | SQLite (WAL, `busy_timeout`), events as a row with JSON; writing is secondary and warns at most once; snapshot through `VACUUM INTO`. Evaluation: `history show`, run time limit for the monitor, storage forecast |
| `kv` | The `key=value` state files: one reader (regular files only) and a strict one for files that serve as proof |
| `notify` | Matrix directly over HTTP (interface `Http`, `UreqHttp` real), then mail (`mail`), then a file in `undelivered/`; an alert that Matrix does not accept also goes to ntfy (`NTFY_URL`). Without Matrix mail comes first and ntfy carries the rest (V-302). An alert carries its reason (`Why`), which decides repetition and channel. In the night two sinks collect: info in the facts, alerts in `nightly::alerts` |
| `sent` | History of delivered messages (event `msg`: level, subject, channel) and `axiom notify history` |
| `schedule` | Schedule expressions, slots (safe across daylight saving time), catch-up window, `decide` (pure function per job) |
| `cli` | Arguments, help, version, `check --config`, `health`, `history show`, `monitor`; `Clock` (time and zone as parameters); `cli::ops` builds the real services; the commands are in `cli/ops/` by group (monitoring, backup, updates, system, nightly, offsite, tools, install) |
| `registry` | List of all state, run and log files and locks with their owner; a test finds file names in the source that are missing there; `check` reports unknown files |
| `health` | Health check: SMART, kernel log and owner of the Nextcloud data in one state model (`health-state.tsv`) |
| `monitor` | Monitoring: `checks` (all checks, results per key `<area>:<thing>`, parallel, read only), `state` (counter, threshold, reminder, all-clear, delivery, `status`/`hold`/`release`), `awaited` (services that wait for their first backup), `causes` (which failure explains which others, from `services.toml`), `run` (quiet times, lock, run, dry run), `list` (`[monitor]` from `config.toml`), `settings`; the AIO query comes from outside as `AioState` (a call that runs only when needed) |
| `aio` | Nextcloud AIO: read-only state query (`inspect`, every unclear answer means "not safe"), classification (`classify`, pure function), waiting for idle (`Wait::until_idle`). With `AIO_ENABLED = false` the state is `State::Off`: nothing asks Docker, and every step that needs AIO goes on without it |
| `aio::control` | Controls AIO: stop and start (`STOP_CONTAINERS`/`START_CONTAINERS` through `/daily-backup.sh` in the master container), daily backup as one call with backup and updates, at most three attempts, self-update of the master container (wait or second call), check of the result (script output, Borg container, Borg log, return to idle), freshness marker `last-successful-aio-backup`; demands `Held` (maintenance lock plus exclusive `aio-borg`). `aio::control::restore` (V-411): `axiom restore nextcloud` through AIO's own restore container. `aio::control::own` (V-411): AIO's volumes and excludes, the check for a clean stop, update and start after a snapshot; `backup::aio` uses it where AXIOM writes AIO's archive itself (`AIO_OWN_BACKUP`); `scripts/aio-layout.py` compares the assumptions with AIO's sources |
| `record` | Incident and evidence files (`incident-*.txt`, `evidence/`, redacted before they are shortened, the ten newest of each kind, incidents and evidence alike) and the facts of the nightly run (`Facts`, checked file `AXIOM_NIGHTLY_FACTS`) |
| `job` | `Env`: everything a changing job needs from outside (paths, `Runner`, logger, `Notify`, history, facts, clock, whether AIO is used) |
| `btrfs` | Which Btrfs file systems there are (`findmnt`, or `BTRFS_MOUNTS`), their devices, profiles (`/sys/fs/btrfs`) and error counters; used by the monitor and the scrub |
| `btrfsuse` | Where the space of a Btrfs went: per subvolume, only held by snapshots, allocated but in no file; for `diagnose` and the cockpit (V-649) |
| `storage` | Check of mount point, free space and inodes (`mountpoint`, `df`) |
| `systemsnap` | With `/` on Btrfs `@`: nightly read-only snapshot beside `@`, `axiom snapshot list/create/rollback` (data and nested subvolumes stay as they are) |
| `lists` | The lists as tables in `config.toml` and `services.toml`: syntax check, existence check, derived backup targets and start order |
| `backup` | Local Borg backup: disk check with freeing space (97 %), service plan (`backup-services`), stop, `borg create`, restore with check and wait, freshness marker, maintenance; `Backup::run` brings the services back on every path and says whether the run marker is "safe" |
| `services` | Managed Compose services: record the plan, stop in reverse order, restore (repetition, wait, alert), check for quiescence; shared by `backup` and `updates` |
| `coverage` | `backup coverage`: which mounted paths of the running containers no backup target covers, `--ignore` with a reason |
| `restore` | `restore list\|files\|get\|mount\|umount`: reading access to the archives, one tree per day |
| `scripts` | Your own scripts: find them in the folders of `[scripts]`, read the `# axiom:` header and `.axiomignore`, check and start one (`script NAME`, called by the tick), 75 as deferral, failure counter with alert and all-clear |
| `defer` | One note per open job, `defer-<job>` in the state directory: the tick starts it again (`begin`, `mark`, `end`); `gate` is the one start check |
| `jobresult`, `streak` | Result of the last run per job (`job-result-<name>`); counts failures in a row, so that an alert comes only when something repeats |
| `reboot` | Planned restart: `reboot evaluate` (needrestart reasons; blockers: unfinished run, services not restored, no Docker, AIO stopped or in maintenance), `reboot run [--test]` (stop AIO and the service groups side by side (V-507, `services::stop_beside`), check quiescence, marker `planned-reboot`, `systemctl reboot`; restore everything on failure); services stay stopped on purpose, the boot recovery starts them |
| `updates` | `updates pull\|run\|simulate\|history`, `aio backup`: apt plan (`apt`: simulation, policy, needrestart; all or nothing; removals only for packages the same plan replaces), state check (`gate`), container updates in two stages (`containers`: pull before the backup, restart with check and image rollback after it), rollback tags (`rollback`), final stages (`stages`: CrowdSec, image care, endpoints, WordPress), sequence (`run`); every exit brings services and AIO back; then the Docker cleanup (`cleanup`: rollback records, stopped containers, unused images, build cache) |
| `nightly` | `nightly`, `notify nightly-sample`: nightly run (lock `nightly`, facts file, steps in this order: `recovery` (only with a marker), `pull`, `backup`, `aio-backup`, `snapshot`, `updates` (with the Nextcloud apps at the end), `reboot`) as child processes `axiom <command>` with `AXIOM_NIGHTLY_STEP=1`; during a full repository check the steps that need the repository are postponed; `nightly::layout` (message from facts, text and HTML), `nightly::state` (`last-nightly`), `nightly::measure` (events `mnt`), `nightly::report` (the report waits for the offsite copy, state `night-report`); steps replaceable behind the trait `Steps` |
| `tick` | `tick [--dry-run]`, `schedule …`: schedule (`tick::conf`: jobs, expressions, catch-up), state per job (`tick::state`, file `schedule-state`), the tick's own status (`tick::status`, file `tick-status`), decision (`schedule::decide`), job start through `Spawner` (job lock inherited by the child), deferral, healing of the monitor; `tick::command` for the operator commands |
| `recovery` | `boot recover`: classification of the boot (`recovery::boot`: first start, same boot, planned or unplanned restart, marker check), attempt budget (3 per boot, one alert), wait for Docker and mounts, restore the service plan, make sure AIO runs, check (12×60 s), record the boot, confirm a planned restart; `recovery::status` for `axiom status` (read only) |
| `rejoin` | `storage rejoin`: a returned Btrfs device is taken up again (stop, unmount, mount, start, balance, scrub), with run marker and maintenance lock; over `dm-multipath` only balance and scrub are left (V-395) |
| `repohold` | A long repository check holds the repository; the other jobs are postponed meanwhile |
| `setup` | `setup`, `config sync`, `check`: private directories, add missing keys from the schema (existing ones stay), systemd units, preflight check |
| `units` | The four systemd units (tick and monitor, service and timer each); `setup` writes them, `setup --enable-timers` starts the timers |
| `logrotate` | Rotation of `axiom.log` and `cron.log` (2 MiB, 30 gzip generations, 30 days), before every command |
| `diagnose` | `diagnose [--print]`: redacted export (redact first, then shorten) |
| `stateformat` | Format number of the state directory; a newer state is refused |
| `upgrade_notes` | `versions notes [AREA]`: the lists from `docs/major-upgrades.md`, embedded |
| `timefmt` | Format epoch seconds in a time zone |
| `apps` | `apps update [--now]`: weekly Nextcloud app updates on the chosen weekday, then daily until they succeed (`apps-last-success`); `updates run` calls it at the end |
| `snapshot` | Btrfs snapshots for the backup (V-096): which subvolumes show a path completely, snapshot, `unshare` with bind mounts so that Borg reads the original paths, removal and sweep |
| `systemdisk` | The system disk after a total loss (V-398): `layout` records partitions, UUIDs and subvolumes before the backup, `restore` is `restore system` on a live system |
| `borgcheck` | `backup check [--full\|--quick]`: check of the Borg repository, then a restore sample |
| `progress` | Watches long Borg and AIO calls: state from `/proc`, alert after 30 minutes without progress, line in `status` |
| `offsite` | Server side of the second copy: `offsite serve` (forced SSH command of the pull user, gives `rrsync` the real input and output; takes the result of the Pi with `axiom-result …`, `last-pi-result`) and `offsite check` |
| `ui`, `egg` | Terminal output: marks, colours, clock and live line only on a colour terminal, otherwise line by line; `egg` holds the silent Easter eggs (never in logs, messages, JSON) |
| `roles` | Roles `service-node` and `storage-node`: mandatory keys, default jobs, timers, `check`, `status` |
| `pi` | The jobs of the storage node as subcommands (`storage pull`, `storage scrub`, `disk-check --boot`); same configuration and same message channels as everywhere; `pi::message` formats the messages, `pi::pull` counts failures in `/var/lib/offsite-pull/failures`, `pi::ports` tries which ports of the server are open |
| `selfupdate` | `self-update`: fetch the release, check signature, SHA-256 and self-test, swap the file with a hard link and `rename`, `axiom.prev` as the way back |
| `signals` | HUP, INT, TERM are only noted; the process runner stops the running program and returns exit 128 + signal |
| `versions` | `versions …`: the version watcher (`/etc/axiom/versions.d`), sources and jumps installed since the last night |
| `web` | Web cockpit; its parts are listed [below](#the-web-module) |
| `output` | What a running job says, line by line, to `/run/axiom/output/<job>` for the cockpit |
| `dryrun` | Plans for `--dry-run`: collects facts, evaluates them, changes nothing |
| `stateview` | `status --state [--json]`: shows all state files in readable form |
| `smartctl`, `dockerps`, `failedunits` | Parsers for `smartctl -j`, `docker ps --format json`, `systemctl --failed`; an unknown format is an error, never a silent "healthy" |
| `plain`, `banner` | Simple number check; the crab of `--version` on a terminal |

### The `web` module

Web cockpit (`axiom web update`, the job `web` when `[web]` is on).

- `stacks` (map from `docker ps`)
- `backups` (every service with its copies and how long it was away)
- `caddy` (follows and classifies the access logs)
- `place` (server itself, home or outside)
- `door` (which services the login guards)
- `pack` (old days in a small form)
- `databases` (sizes, connections and work per second, asked through `docker exec`)
- `space` (who uses the space and what nobody uses, walks over the disks once a night: `axiom web space`, the job `web-space`)
- `load` (read and written per disk and service, RAID, SMART)
- `server` (containers that fell over, system start, open packages, power)
- `country` (country of an address from the registries' lists)
- `outside` (connections that begin here)
- `sample` (measurements from `/proc`, `/sys` and the cgroups of the containers)
- `procs` (every process: each minute for seven days, each day for good under `web/procs/`; every few seconds for the last hour in `/run/axiom/live`, handed out by the second lock)
- `resources` (`res.json` and `res-long.json` for the page "Resources")
- `seconds` (a value every five seconds for about a day, per server and container; the last hour for the second lock)
- `store` (`web.db`)
- `view` (`data.json` from named fields)
- `gate` (second lock: `axiom web enroll` and the service `axiom-gate`; `gate::http` one request per connection over the socket, `gate::keys` codes and passkeys, `gate::live` streams and search for unlocked browsers)
- `feed` (root service `axiom-feed`: newest requests and what runs, every second, to `/run/axiom/live`; the logs of containers in a thread of their own); `count` (service `axiom-count`, only `CAP_NET_ADMIN`: reads the counting table for the feed, as often as the feed asks)
- `logs` (live logs of a container, only while somebody looks)
- `search` (one packed file per day and the search in it)
- `safety` (CrowdSec, logins over SSH, open ports, who changed something)
- `trouble` (disturbances of the monitor, kept for good, and the updates before them)
- `link` (subject of a message → its place on the page)
- `own` (schedule, messages and sizes of AXIOM itself)

The page is in `assets/web/`, part of the program; what it calculates happens there: `app.js`, `scene.js` (the map in space), `world.js` (world map, outside, last hour), `axiom.js` (stream, running job, AXIOM itself, search), `safety.js` (security), `trouble.js` (disturbances and updates), `backups.js` (copies of every service), `databases.js`, `server.js` (containers that fell over, system start, packages, power), `resources.js` (curves and ranking), `service.js` (the page of one service), `week.js` (the last seven days), `space.js` (services, areas of the disks, load, state of the disks).

## Services and backup as one design

Four parts form one sequence, not a set of independent functions:

1. **Definition.** `services.toml` is the only source: per service a name, optionally a Compose project, paths, `needs`. `lists::read_config` derives the backup targets and the start order of the Compose files from it; all other parts read only these derived lists (`lists::entries`, `lists::service_defs_of`), nobody knows a second definition.
2. **Sequence.** `backup::Lists::groups` builds groups from `needs`. All groups stop, a snapshot of each and of `/` is taken, all start; then one archive is made from the snapshots, `<stamp>-<host>-full` with the system in it, `<stamp>-<host>` where there is no snapshot of `/` (a group without a snapshot stands until the archive is there).
3. **State.** The plan (`backup-services`) records for each Compose file how far it is (`found` … `started`), before and after each action; it is the only truth about what must be started again after a crash (boot recovery). It uses the same names as the definition.
4. **Check.** The expected services follow from the definition; after the run the manifest `last-backup-archives` records which of them the archive holds, a service with a missing or empty path is an incident and is not recorded, and the monitor checks `backup:archives`. Retention works per backup state (all archives of a run stay or go together).

Deliberately not: a check per path (`borg list` over large archives is expensive; a path without any file is noticed before the archive is made).

## Flow of a changing run

1. `Locks::maintenance()` (taken: skip the run)
2. `RunState::begin` (old marker: stop)
3. phases with `set_phase`, tools through `Runner`, events in `History`, messages through `Notifier`
4. `finish` after checked postconditions, otherwise `conclude` at the end

## Tests with real programs

`make check` replaces every program with recorded answers (`RoutedRunner` answers per command line, `RecordingNotify` remembers messages). `scripts/real-tests.sh` checks the interplay with Docker, Compose, Borg, rsync, `sshd` and real mounts in the GitHub workflow "real tests": at night if the program changed since they last passed, on Mondays in any case, by hand (Actions → real tests → Run workflow), only on the throwaway runner. Nextcloud AIO is not part of it (a placeholder stands in for it); the last scenario runs with `AIO_ENABLED = false`. `scripts/restore-tests.py` (workflow `restore tests`) lets a virtual machine with a Btrfs root back up, restores onto an empty disk and boots it (V-398). `scripts/disk-tests.py` (workflow `disk tests`) boots a real Debian in a virtual machine with a Btrfs mirror on USB disks, pulls disks and cuts the power; by hand it runs for hours with random times (V-395). There it also damages blocks, uses up the unallocated space, replaces a dead disk by the manual and defrags beside a backup (V-481). `scripts/night-tests.sh` (workflow `night tests`, weekly) runs whole nights with jobs and monitor beside them on a busy disk, each with one disturbance; every incident of a real night adds its case there (V-480).
