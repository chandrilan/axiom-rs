# The runs, step by step

What happens in every run of AXIOM, in order. The words used here (tick, lock, run marker, group …) are explained in [concepts.md](concepts.md). What to do when something fails: [operations.md](operations.md).

| Run | Machine | When by default | Changes something |
|-----|---------|-----------------|-------------------|
| [Tick](#tick) | both | every minute | starts the others |
| [Nightly](#nightly-run) | server | 03:00 | yes |
| [Backup](#backup) | server | step of the night | stops services for a short time |
| [Updates](#updates) | server | step of the night | yes |
| [Reboot](#reboot) | server | step of the night, only if needed | restarts |
| [Recovery](#recovery) | server | after a boot, every 10 minutes | starts what is missing |
| [Monitor](#monitor) | both | every 10 minutes | no, it reads and alerts |
| [Offsite copy](#offsite-copy) | Pi | every 5 minutes | on the Pi only |
| [Borg check](#borg-check) | server | Sundays 06:00 | no |
| [Self-update](#self-update) | both | by hand; the Pi follows the server | replaces the program |

Every changing command has the same frame: take the lock, write the run marker, work, check the result, remove the marker.

## Tick

A systemd timer calls `axiom tick` every minute. The tick never does work itself and never waits.

```mermaid
flowchart TD
    A([systemd timer, every minute]) --> B{Is a tick still running?}
    B -- yes --> Z([Leave a note, end])
    B -- no --> C{First tick after a boot?}
    C -- yes --> D[Start the boot recovery]
    C -- no --> E
    D --> E[For every job: due, not paused,<br/>not already running?]
    E --> F[Start it in its own systemd scope,<br/>holding the job lock]
    F --> G([Write the tick status])
```

- What waits for maintenance or is cut off by a restart is noted on disk and started again: own scripts (`when-idle`, `exclusive` wait), `storage defrag`, `storage tidy`, the scrub, the backup check, a storage node's apt job.
- **One rule per job** (column `MAINTENANCE` of `axiom schedule`): `runs` beside maintenance, `waits` for it or `blocks` it; the nightly run `is it`. The recovery check and the rejoin wait too, but look themselves: an unfinished run is what they repair. A job that waits for more than a day is reported. The reboot waits for maintenance only: a job it cuts off is started again, a scrub goes on.
- A missed slot is made up within the job's catch-up window (nightly: 2 hours). A start that failed is tried again within it.
- If the state file cannot be written, the tick holds the state in `/run` and writes it later, so that no slot runs twice. A reboot forgets what is held.
- `schedule JOB once TIME` moves only the next run; `schedule pause` stops a job until `resume`.

## Nightly run

`axiom nightly` is a frame around the steps below. Each step is its own process with its own locks and a time limit, so a hung step does not stop the rest.

```mermaid
flowchart TD
    S([03:00]) --> L{Maintenance free?}
    L -- no, not within the wait --> X([Alert: the night did not run])
    L -- yes --> R{Run marker left over?}
    R -- yes --> R1[recovery]
    R -- no --> P
    R1 --> P[pull: fetch new images]
    P --> B[backup]
    B --> A[aio-backup: Nextcloud AIO's daily backup]
    A --> SN[snapshot of the system]
    SN --> U[updates]
    U --> RB[reboot, only if needed]
    RB --> M([One message, result recorded,<br/>measurements and health checks])
```

| Step | Time limit | Runs | If it fails |
|------|-----------|------|-------------|
| `recovery` | 4 h | only with a leftover run marker | the night goes on |
| `pull` | 3 h | always | no container update tonight |
| `backup` | the Borg limits | always | no updates that need a backup |
| `aio-backup` | 8 h | with AIO | updates wait, see [Updates](#updates) |
| `snapshot` | 3 h | Btrfs root, and only if the backup kept none | warning, alerted at once |
| `updates` | 12 h | always | see [Updates](#updates) |
| `reboot` | 3 h | always, restarts only if needed | alert |

A scheduled night begins nothing that restarts after `NIGHTLY_LATEST_RESTART` (06:00): no apt updates, no reboot, until the next night.

While a full repository check runs, the steps that need the repository are **postponed** to the next night, not failed.

**The message.** One per night. A good night waits for the offsite copy (10 minutes, up to 3 hours while a pull runs). A failed night is an alert at once. If a restart is pending, the boot recovery sends the summary afterwards.

## Backup

`axiom backup run`. The goal is a short standstill: services stop only until their snapshot exists, Borg reads the snapshot while they already run again.

```mermaid
sequenceDiagram
    participant A as AXIOM
    participant S as Services
    participant F as Btrfs
    participant B as Borg repository
    A->>B: lock, read-only access check
    A->>A: write run marker, free space if the disk is at 97 %
    A->>S: stop all groups side by side
    A->>F: snapshot of / and of every group
    A->>S: start again
    Note over S: services are back here
    A->>F: keep the daily snapshots
    A->>B: borg create (one archive, reads the snapshots)
    A->>F: remove the working snapshots
    A->>B: prune old states, compact
    A->>A: freshness marker, remove run marker
```

1. **Look before stopping.** Right host name, repository reachable, no repository check and no foreign program using it. Otherwise nothing is stopped.
2. **Full disk** (97 %): a shorter retention frees space first; if that is not enough, no archive is made.
3. **Record** what runs in the plan `backup-services`, so that a crash can be repaired.
4. **Stop, snapshot, start.** Where data is not on Btrfs, that group stays stopped until the archive is written.
5. **New images** pulled earlier are used by this start; projects that were not stopped are recreated at the same moment if their image is new. One whose container does not come up goes back at once (never data); URLs and the rest are judged in [Updates](#updates).
6. **Create the archive.** If this fails, the started images stay, the day's snapshots do not expire and no further image is pulled until a backup succeeds.
7. **Confirm** which services the archive holds; a service with a missing or empty path is an incident.
8. **Clean up:** retention (30 days, 6 months), leftovers of interrupted runs, compact.

Whatever goes wrong, every way out of the run starts the services again.

With AIO's own daily backup (the default), Nextcloud is not part of this run: the next step, `aio-backup`, lets AIO stop, update and back up itself into the same repository. With `AIO_OWN_BACKUP` AXIOM does both in one standstill.

## Updates

Images are fetched **before** the backup and started right after its snapshot, for every project, so all restarts lie in one window and the download does not count as downtime. The updates afterwards do apt and check everything once more.

```mermaid
flowchart TD
    A{System healthy?} -- no --> X([Stop, nothing changed])
    A -- yes --> B{AIO backup confirmed<br/>or repository only busy?}
    B -- no --> X2([Alert, no apt updates])
    B -- yes --> C[apt update and simulate]
    C --> D{Plan}
    D -- nothing --> I
    D -- removes packages<br/>it does not replace --> E[Only security updates that need<br/>no removal, the rest waits for you]
    D -- fine --> F{Contains Docker<br/>or containerd?}
    F -- yes, and backup of today --> G[Stop services, install, start]
    F -- yes, no backup --> W([Everything waits one night])
    F -- no --> H[apt dist-upgrade]
    G --> I[Containers: whatever still runs an old image]
    H --> I
    E --> I
    I --> J{Healthy and URLs answer?}
    J -- no --> K[Put the old images back, alert]
    J -- yes --> L[CrowdSec, Docker cleanup,<br/>endpoint checks, Nextcloud apps]
```

- A rollback brings back **images only, never data**.
- Without a confirmed backup from today no further container is changed; what already runs a new image stays and is judged like any update.
- The old image of every updated container is kept for 3 days (`axiom updates history`); afterwards only its registry digest, to pull it again.
- Every night the Docker cleanup removes what nothing uses: stopped containers of no stack, images no container or managed Compose file names (only those their registry can give back), dangling images and the build cache. Never volumes.
- Nextcloud apps are updated on their weekday, then every night until it works.

## Reboot

```mermaid
flowchart TD
    A{Is a reboot needed?} -- no --> Z([End])
    A -- yes --> B{Blocked? unfinished run, services<br/>not restored, AIO in maintenance}
    B -- yes --> Y([Alert: reboot blocked])
    B -- no --> C[Announce, write run marker]
    C --> D[Stop AIO and services side by side]
    D --> E{Everything really stopped?}
    E -- no --> R([Start everything again, alert])
    E -- yes --> F[Write the planned-reboot marker]
    F --> G([systemctl reboot])
```

The services stay stopped on purpose; the [recovery](#recovery) after the boot starts them. `axiom reboot now` and `axiom poweroff` do the same by hand.

## Recovery

Runs at the first tick after a boot, then every 10 minutes, and as the first step of a night if a marker is left.

```mermaid
flowchart TD
    A{Night or other<br/>maintenance active?} -- yes --> Z([Leave it to that run])
    A -- no --> B{What happened?}
    B -- same boot, nothing unfinished --> Z2([Nothing to do])
    B -- reboot or unfinished run --> C{Under 3 attempts<br/>in this boot?}
    C -- no --> X([Alert: manual inspection])
    C -- yes --> D[Wait for Docker and the disks]
    D --> E[Start the services that ran before,<br/>then AIO]
    E --> F{Verified, up to 12 minutes}
    F -- yes --> G([Record the boot, report])
    F -- no --> H([Keep the marker, try again later])
```

Recovery only starts services. It mounts nothing and never touches data.

## Monitor

`axiom monitor run`, every 10 minutes, its own timer. It changes nothing.

```mermaid
flowchart TD
    A([Start]) --> B{Held, or first 10 minutes<br/>after boot?}
    B -- yes --> Z([Only the sign of life])
    B -- no --> C{Maintenance running?}
    C -- yes --> D[Only checks that stopped services<br/>do not explain: disks, space, systemd]
    C -- no --> E[All checks, side by side]
    D --> F
    E --> F[Compare with the state:<br/>new, still open, recovered]
    F --> G[Alert, remind or all-clear]
    G --> H([Resend undelivered messages,<br/>call the heartbeat])
```

- A problem is reported only after `MONITOR_THRESHOLD` failures in a row (default 2).
- It reminds only when data is at risk; the rest appears as "Still open" in the nightly report.
- If one failure explains others, the cause is reported, not every symptom.

## Offsite copy

The Pi **pulls**. The server holds no key for the Pi, so it cannot delete the copy there.

```mermaid
sequenceDiagram
    participant P as Pi
    participant S as Server
    P->>S: anything new? busy?
    S-->>P: time of the last backup, AXIOM version
    Note over P: nothing new or server busy: done
    P->>S: rsync over SSH
    S->>S: export the repository read-only, shared lock
    S-->>P: changed files and a manifest
    P->>P: check manifest and repository
    P->>P: read-only snapshot, apply retention
    P->>S: result and disk usage
```

- A broken transfer keeps the partial files; the next start goes on.
- The server refuses a pull that could be inconsistent and marks an old state as *stale*.
- Kept snapshots: 7 daily, 4 weekly, 2 monthly.
- A full backup disk: the oldest snapshot goes, one per pull, the newest seven stay.
- A newer server version makes the Pi update itself to exactly that version.
- Failed pulls alert after half an hour of failing, then at most once a day.

## Borg check

`axiom backup check`, Sundays. Normally **quick** (repository structure). In the first week of January and July **full**: all data is read and verified, which takes hours and postpones the night's repository steps. After a good check a restore sample is read from the archives. A check that cannot run is *deferred*, never a success.

## Self-update

```mermaid
flowchart LR
    A[Find the release] --> B[Download] --> C{Signature and<br/>SHA-256 right?}
    C -- no --> X([Keep the old program])
    C -- yes --> D{Self test: starts and<br/>reads the configuration?}
    D -- no --> X
    D -- yes --> E[Swap the file,<br/>old one stays as axiom.prev] --> F([axiom setup of the new version])
```

`axiom self-update --rollback` returns to the previous program.

## Smaller jobs

| Job | Does |
|-----|------|
| `storage-scrub` | monthly: Btrfs reads everything and repairs from the mirror |
| `storage-balance` | does nothing until a Btrfs runs out of chunks, then balances |
| `storage-defrag` | January, April, July and October (a Pi: April): rewrites everything, only what fits into the free space |
| `storage-tidy` | Sundays: measures the folders of the databases (or `DEFRAG_FOLDERS`) with `compsize` and rewrites one that wastes much, if it fits; the next nightly message says so. Meeting maintenance, it goes on afterwards |
| `btrfs-rejoin` | takes up a disk that dropped out and came back (only with `BTRFS_REJOIN`) |
| `storage-apt` | apt updates on the Pi, without a restart |
| `web`, `web-space` | data of the cockpit |
