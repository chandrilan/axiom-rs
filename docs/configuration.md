# Configuration

Everything lives in `/etc/axiom/` (root, mode 0700 and 0600, no symlinks):

| File | Content |
|------|---------|
| `config.toml` | settings and lists (backup targets, Compose projects, URLs, monitor) |
| `secrets.toml` | secrets; never shown in logs or messages |
| `schedule.conf` | changed schedules (only deviations from the default) |
| `rollback-keep.list` | what `axiom snapshot rollback` keeps as it is; `axiom setup` creates it with defaults if missing and never overwrites it |

Numbers are TOML integers, yes/no values are TOML booleans, an empty string counts as "not set"; a number or `true`/`false` in quotes is accepted too.

```sh
axiom setup            # create missing directories and files
axiom config sync      # add new keys, take out dropped ones, keep config.toml in order by topic (a copy stays)
axiom check --config   # syntax, permissions, types, ranges (names only, never values) and the lists with their paths
```

## Smallest configuration

One server, one service, no Pi, no Nextcloud AIO, messages by ntfy. `/etc/axiom/config.toml`:

```toml
CONFIG_VERSION = 1
ROLES = ["service-node"]
HOSTNAME = "myserver"                                  # exactly what `hostname` prints
AIO_ENABLED = false
BACKUP_MOUNT = "/mnt/backup"                           # mount point of the backup disk
DATA_MOUNT = "off"                                     # no separate data disk
BORG_REPO = "/mnt/backup/server-backup/borg"           # always <BACKUP_MOUNT>/<folder>/borg
NTFY_URL = "https://ntfy.sh/choose-a-long-random-name" # whoever knows the name can read along

[backup]
targets = ["/opt/docker/vaultwarden", "/etc"]

[[compose]]
file = "/opt/docker/vaultwarden/compose.yml"
```

`/etc/axiom/secrets.toml`:

```toml
BORG_PASSPHRASE = "a long passphrase of your own"      # keep a copy outside the server
```

The backup disk must be mounted at `BACKUP_MOUNT`, otherwise the backup refuses to run: it must never fill the system disk by mistake.

Create the repository once, with the same passphrase, then check:

```sh
sudo borg init --encryption=repokey --make-parent-dirs /mnt/backup/server-backup/borg
sudo axiom check
sudo axiom notify test info "Hello"
sudo axiom nightly --dry-run      # changes nothing
```

## Required settings

| Key | Meaning |
|-----|---------|
| `CONFIG_VERSION` | format version, currently `1` |
| `ROLES` | roles of the machine, a list: `["service-node"]`, `["storage-node"]` or both. No default; `config sync` writes `ROLES = []` until you fill it in (or use `axiom setup --role …`). Only the settings of the chosen roles are created |
| `HOSTNAME` | name of the machine |
| a message channel | Matrix, mail or ntfy, see [Message channels](#message-channels) |
| `BORG_REPO`, `BORG_PASSPHRASE` (secret) | `service-node` only: local Borg repository and its passphrase |
| `OFFSITE_TARGET` | `storage-node` only: account and server the Pi pulls the backup from (`user@server`) |

**Roles:** `service-node` runs services, maintenance, monitor and backup of the machine (nightly run, Borg check …). `storage-node` keeps the second copy and checks the disks (`storage-pull`, `storage-scrub`, `disk-check`); `storage-scrub` and `storage-defrag` also run on a `service-node` and do nothing without a Btrfs. The role decides which keys are required, which jobs run by default, which timers exist and what `axiom check` and `axiom status` show; it never changes how a job works.

## Message channels

At least one must be set up; two that do not depend on each other are better.

| Channel | Keys |
|---------|------|
| Matrix | `MATRIX_URL`, `MATRIX_ROOM_INFO`, `MATRIX_ROOM_ALERT` (server and the two rooms; both may be the same room) and `MATRIX_TOKEN` (secret, access token of the reporting account): all four or none |
| Mail | `EMAIL_ADDRESS`: recipient; needs a working `mail` command on the machine |
| ntfy | `NTFY_URL`: full address of a topic, best on a service outside the server; `NTFY_TOKEN` (secret, optional) |

- **With Matrix**, everything goes there; mail steps in when Matrix fails. An alert that Matrix does not accept also goes to ntfy; info messages never do.
- **Without Matrix**, mail comes first and ntfy carries what the mail does not. Alerts go to both. With ntfy alone, everything goes there: alerts with high priority, the rest with the default one. ntfy shows plain text and turns messages above its size limit (4 KB on ntfy.sh) into an attachment.

`axiom notify test alert "Hello"` tries it out.

## Optional settings

Empty or missing means default. Ranges are checked by `axiom check --config`; a dash means there is none.

### Messages and emergency

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `MATRIX_ROOM_VERSIONS` | info room | – | room for the version watcher |
| `HEARTBEAT_URL` | off | – | address of a [dead man's switch](operations.md#setting-up-a-dead-mans-switch), called by every monitor run |
| `RECOVERY_KIT_CHECKED` | – | `YYYY-MM-DD` | `service-node`: when you last checked that everything needed after a total loss exists outside the server; `axiom check` reminds you if missing or older than a year |

### Disks

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `BACKUP_MOUNT` | `/mnt/data-backup` | – | mount point of the backup disk of the server |
| `DATA_MOUNT` | `/mnt/data-raid` | – | mount point of the data disk, `"off"` if there is none |
| `STORAGE_MOUNT` | `/mnt/backup` | – | mount point of the data disk for `storage pull`, `storage scrub` and the disk check |
| `BTRFS_MOUNTS` | all mounted | – | mount points to watch and scrub, separated by spaces; `off` watches none |
| `DEFRAG_FOLDERS` | database folders | – | folders `storage tidy` measures and rewrites, separated by spaces |

The backup and the recovery after a boot run only if the server's disks are mounted; the monitor watches both.

### Btrfs: late and returned disks

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `BTRFS_DEGRADED_AFTER_SECONDS` | 60 | 10–600 | how long a late disk has to appear before `storage mount` takes the file system `degraded` (server and Pi). A disk left out costs a scrub |
| `BTRFS_REJOIN` | off | – | `true` switches on the job `btrfs-rejoin`, see below |

**Rejoin.** The job `btrfs-rejoin` (every 3 minutes) takes up a device that is back and stayed for a minute. Services stop, the file system is unmounted and mounted again (its mount points must be in `/etc/fstab`), then balance and scrub follow. After a failed try the next one comes an hour later at the earliest, at most three a day. With [`dm-multipath`](operations.md#usb-disks-of-a-btrfs-mirror) nothing is stopped, only the scrub follows.

**At boot** (independent of the rejoin) `axiom-mount.service` mounts a Btrfs of `/etc/fstab` that is missing, after the waiting time above with `-o degraded`. Give these entries `nofail`.

### Snapshots

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `SNAPSHOT_KEEP_NIGHTS` | 1 | 1–30 | nights that the daily snapshots of the data and of the system stay ([daily snapshots](operations.md#daily-snapshots)) |
| `SNAPSHOT_PATHS` | `[]` | – | further subvolumes to save at that moment, such as `["/mnt/data-raid/photos"]` |

With `/` on the Btrfs subvolume `@` AXIOM takes system snapshots by itself ([going back](operations.md#back-after-a-broken-update-root-on-btrfs)).

### Backup and retention

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `BACKUP_KEEP_DAILY` | 30 | 1–365 | days for which the last backup is kept |
| `BACKUP_KEEP_MONTHLY` | 6 | 0–120 | months for which the last backup is kept; the emergency retention is never longer |
| `BACKUP_CREATE_LIMIT_HOURS` | 6 | 1–72 | longest run of `borg create` |
| `BACKUP_PRUNE_LIMIT_HOURS` | 2 | 1–24 | longest run of pruning |
| `BACKUP_COMPACT_LIMIT_HOURS` | 6 | 1–24 | longest run of `borg compact` |
| `BORG_RESTORE_SAMPLE` | yes | – | restore sample after a good weekly check |

### Offsite copy: server

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `OFFSITE_WAIT_SECONDS` | 5400 | up to 7000 |  |
| `OFFSITE_MAX_AGE_SECONDS` | 129600 | 3600–604800 |  |
| `OFFSITE_PULL_OVERDUE_SECONDS` | 259200 | 43200–604800 | after so long without a pull the server alerts |
| `OFFSITE_MAX_SESSION_SECONDS` | 28800 | 600–72000 | reaching it is a pause, not an error |

### Offsite copy: Pi

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `OFFSITE_PORT` | 22 | – | SSH port of the server |
| `OFFSITE_KEY` | `/home/pi/.ssh/offsite-backup` | – | SSH key for the pull |
| `PULL_LIMIT_HOURS` | 20 | 1–72 | total time of one pull |
| `PULL_IDLE_MINUTES` | 15 | 1–60 | how long rsync may receive nothing |
| `PULL_KEEP_DAILY` | 7 | 1–365 | daily snapshots kept |
| `PULL_KEEP_WEEKLY` | 4 | 0–104 | weekly snapshots kept |
| `PULL_KEEP_MONTHLY` | 2 | 0–120 | monthly snapshots kept |
| `PULL_KEEP_STALE` | 3 | 1–30 | stale snapshots kept |

### Nightly run

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `NIGHTLY_SKIP` | empty | `snapshot`, `reboot` | steps to leave out, comma separated; backup, update and recovery cannot be switched off |
| `NIGHTLY_LATEST_RESTART` | 06:00 | – | a scheduled night begins no apt updates and no reboot from this time until 20:00; the backup and containers run, an alert says it. The night also waits this long (at least 2 hours) for another maintenance run |
| `NIGHTLY_WARN_AT` | 08:00 | – | a run started before and still active is reported by the monitor; there is no hard stop |
| `NIGHTLY_RUNTIME_WARN_FACTOR` | 3 | 2–10 | the monitor alerts about a run that takes this many times as long as usual … |
| `NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES` | 120 | 10–720 | … plus this; while `borg` is still reading only after 30 minutes of standstill or 12 hours |
| `MISSED_RUN_HOURS` | 26 | 25–168 | so long without a night is a missed run |
| `NEXTCLOUD_APP_UPDATE_WEEKDAY` | 6 | 0–7 | 1 = Monday … 7, 0 = off |

### Monitor: when to report

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `MONITOR_THRESHOLD` | 2 | 1–6 | failures in a row before a report |
| `MONITOR_REMIND_HOURS` | 24 | 0–168 | reminder, only for problems that endanger data; 0 = off |
| `MONITOR_MAINT_GRACE_MINUTES` | 15 | 0–120 | quiet time after maintenance (a stopped AIO core without a run always alerts after 15 minutes) |
| `MONITOR_STOPPED_MINUTES` | 15 | 0–720 | report a service that stands longer while a run holds the maintenance (Nextcloud only with `AIO_OWN_BACKUP`; not what `axiom stop` stopped, AIO or Docker updating themselves); 0 = off |

### Monitor: limits

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `MONITOR_BACKUP_MAX_HOURS` | 36 | 6–720 | maximum age of the backup |
| `MONITOR_TLS_MIN_DAYS` | 14 | 1–60 | remaining days of a certificate |
| `MONITOR_MEMORY_MIN_MB` | 300 | 50–8192 | free memory |
| `MONITOR_INODE_PERCENT` | 90 | 50–99 | inode use |
| `LOAD_MINUTES` | 30 | 10–720 | how long the load must exceed the limit |
| `CPU_BUSY_MINUTES` | 60 | 0–720 | processor above 90 % for that long (needs the cockpit); 0 = off |
| `TEMP_CPU_WARN` | 85 | 0–110 | processor temperature in °C; 0 = off |
| `TEMP_DISK_WARN` | 60 | 0–90 | disk temperature in °C; 0 = off |

The monitor looks every ten minutes. A value outside its range counts as not set. `axiom monitor expect-load 3w --reason "Import"` allows twice the load limit for that time and keeps the processor warning quiet.

### Nextcloud AIO

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `AIO_ENABLED` | yes | – | see [Without Nextcloud AIO](#without-nextcloud-aio) |
| `AIO_OWN_BACKUP` | no | – | AXIOM backs up AIO itself, only after [your own test restore](operations.md#axioms-own-backup-of-nextcloud-aio) |

### Machine and updates

| Key | Default | Range | Meaning |
|-----|---------|-------|---------|
| `ADMIN_USER` | – | – | services |
| `GITHUB_TOKEN` | – | – | secret, for self-update |
| `SELF_UPDATE_BUILD_USER` | – | – | self-update by build |
| `SELF_UPDATE_REPO` | – | – | self-update of a fork ([forks](installation.md#forks)) |
| `TICK_SYSTEMD_SCOPE` | on | – | jobs run in their own `systemd-run --scope` |

The paths under `/mnt/…` are defaults; set your own.

## Lists in `config.toml`

```toml
[backup]
targets = ["/opt/docker", "/home", "/etc"]       # absolute paths, no duplicates

[healthcheck]
urls = ["https://example.org/status"]            # checked after updates and continuously by the monitor

[[compose]]                                       # order = start order
file = "/opt/docker/caddy/compose.yml"

[[compose]]
file = "/opt/docker/nextcloud/compose.yml"

# Services: see "Services" below. With services, `targets` and `[[compose]]`
# are dropped: they follow from the services.

[updates]
exclude = ["/opt/docker/example/compose.yml"]     # Compose projects (managed or not) the container update leaves alone

[monitor]
containers = ["caddy"]                            # more keys: services, ignore_container,
                                                  # log_containers, log_ignore, [[monitor.upstream]],
                                                  # [[monitor.http]]
```

An unknown key, a duplicate or an empty required list is an error with path and index. The log check is off until `[monitor] log_containers` names containers. It looks at the error lines of the last 24 hours (never warnings): `FATAL`, `CRITICAL` and an error that occurs five times are reported at once, a single error is not reported; `log_ignore` (regular expressions) excludes known ones. `axiom monitor log-sample 7d` shows beforehand what the logs really contain.

## Services (`services.toml`)

Without services everything is stopped together and saved into one archive (with `[backup] targets` and `[[compose]]`). With services there is **one** definition, in `/etc/axiom/services.toml` (or as `[[service]]` in `config.toml`), containing only `[[service]]` tables.

```toml
[[service]]
name = "nextcloud"                                # 1-40 characters: letters, digits, . _ -
compose = "/opt/docker/nextcloud/compose.yml"     # absent for services without a Compose project
paths = ["/opt/docker/nextcloud"]                 # what is saved while the service is stopped
needs = ["db"]                                    # needs the service db

[[service]]
name = "db"
compose = "/opt/docker/db/compose.yml"
paths = ["/opt/docker/db", "/var/lib/db"]

[[service]]
name = "etc"                                      # paths only: not stopped, only saved
paths = ["/etc/axiom"]
```

- **Backup targets and start order follow from the services.** `[backup] targets` and `[[compose]]` must then be absent from `config.toml`. A service starts after the ones it `needs` and stops in reverse order; otherwise the order of the file applies.
- Services connected by `needs` are stopped together. All services go into the one archive of the night, `<date>_<time>-<host>-full` (UTC, as AIO; without `-full` where the system disk has no snapshot); its name in the manifest tells the monitor which services it holds.
- `needs` also tells the monitor what explains what: with the database down there is one message about it, and the services that need it stand below as consequences.
- Every Compose file and path belongs to exactly one service. Paths that belong to no service go into one without `compose` (for example `rest`), so the completeness check (`backup:archives`) knows every target.
- If you keep writing `[backup] targets` and `[[compose]]` yourself, `axiom check --config` verifies that both match the services.

## Schedule

The defaults are in the code; `schedule.conf` holds only deviations. A file with an error is ignored as a whole and all defaults apply, because a typo must never stop the backup. A line for a job that does not exist is reported and kept, it spoils nothing.

| Job | Default | Catch-up window |
|-----|---------|-----------------|
| `nightly` | 03:00 | 2 h |
| `recovery-check` | every 10 minutes (:03) | – |
| `borg-check` | Sundays 06:00 | 24 h |
| `web` (only with `[web] enabled`) | every minute | – |
| `web-space` (only with `[web] enabled`) | 05:30 | 6 h |
| own scripts ([below](#own-scripts)) | from the header of the script | from the header, else – |

```sh
sudo axiom schedule                            # all jobs: schedule, next run, last slot and result
sudo axiom schedule nightly                    # one job with its next five runs
sudo axiom schedule nightly 02:30              # change the schedule
sudo axiom schedule nightly default            # back to the default
sudo axiom schedule nightly catchup 3h         # catch-up window (0, 2h, 1d, any, default)
sudo axiom schedule pause borg-check --for 3d --reason "Import"   # without --for until resume
sudo axiom schedule resume borg-check
sudo axiom schedule run previews               # start now, as the tick would (here an own script)
sudo axiom schedule check                      # check the file and show what the tick would do now
```

`sudo axiom schedule JOB off` disables a job; `nightly` and `recovery-check` need `--force`. `sudo axiom schedule help` shows everything.

Expressions: `03:00`, `sun 06:00`, `mon,thu 22:15`, `weekdays 07:30`, `day 1,15 07:00 jan,jul`, `day last 03:00`, `every 10m at :05`, `every 6h at :30`, `off`. Several times are separated by `;`. The catch-up window says how late a missed run is still made up.

## Own scripts

AXIOM runs your own scripts like its built-in jobs. Every `*.sh` (run with `bash`) and `*.py` (run with `python3`) directly in a script folder is a job, called like the file without its ending. `sudo axiom schedule` lists them below its own jobs, one block per folder. The folders are in `config.toml`; without the table it is `/opt/scripts`:

```toml
[scripts]
folders = ["/opt/scripts", "/opt/more-scripts"]
```

**Defaults** stand in a comment within the first 20 lines of the script. A script with a time is planned as soon as it lies in the folder; one without is listed as `off`.

```sh
#!/usr/bin/env bash
# axiom: time=mon 05:00 timeout=2h when-idle
```

| Option | Meaning | Default |
|--------|---------|---------|
| `time=` | expressions as above | `off` |
| `catchup=` | how late a missed run is made up: `0`, `3h`, `1d`, `any` | `0` |
| `timeout=` | the script is stopped after this time: `90s`, `30m`, `2h`; at most `24h` | `1h` |
| `alert-after=` | failures in a row before an alert, 1 to 1000 | `1` |
| `when-idle` | waits while maintenance runs or is unfinished | no |
| `exclusive` | like `when-idle`, and keeps maintenance out while the script runs | no |

**Changes** of time and catch-up (`sudo axiom schedule NAME "sun 04:00"`, `off`, `default`) go into `schedule.conf`; AXIOM never writes into a script. The other options are changed in the header.

**Not a job:** subfolders (libraries belong there), other endings, and the file names in `.axiomignore` in the folder, one per line, `#` for comments.

Rules for a script:

- The name is 1 to 32 of `a-z`, `0-9` and `-`, a letter first, no name of a built-in job and no word of `axiom schedule` (`all`, `check`, `help`, `pause`, `reset`, `resume`, `run`, `show`). Two scripts with one name do not start.
- Folder and file belong to root and are writable by no one else; no symbolic links. The script runs as root in its folder, with `AXIOM_JOB=NAME`; the executable bit is not needed.
- Exit **0**: good. **75**: "not now", the tick tries again every minute, nothing counts as failure. Anything else: failure; after `alert-after` in a row one alert, after the next success an all-clear. The output goes to the log.
- It ends by itself and asks nothing: there is no terminal.
- Own messages: `axiom notify send info|both|alert "Subject" "Text"` (`both` = Matrix and mail). Secrets are redacted, control characters removed.

The monitor reports a bad header, a folder that cannot be read and a script that ran or was changed and is gone (`script:NAME`). If it is gone on purpose: `sudo axiom schedule NAME default`.

## One shared Borg repository

`BORG_REPO` is the repository of AIO (`<backup mount>/<folder>/borg`); AXIOM writes its archives into it.

- The AIO interface also lists the `<hostname>-*` archives: for a Nextcloud restore choose only `*-nextcloud-aio`.

## Without Nextcloud AIO

`AIO_ENABLED = false` in `config.toml` is for a server that does not run Nextcloud AIO. AXIOM then neither asks nor waits for it:

- the AIO backup step of the night and the Nextcloud app updates are left out; `aio backup`, `start aio` and `stop aio` refuse, `start all` and `stop all` mean the services;
- Docker updates and the offsite copy need only AXIOM's own backup;
- recovery, reboot and Borg check go on without a look at AIO, and the monitor does not watch its containers and its backup.

`BORG_REPO` keeps its form `<backup mount>/<folder>/borg`. `axiom check` warns if the switch and the machine contradict each other. The Pi must run a version that knows the switch before it is turned off.

## Upstream check (`[[monitor.upstream]]`)

```toml
[[monitor.upstream]]
name = "immich"
repo = "immich-app/immich"          # GitHub, release file `releases/latest/download/ASSET`
asset = "docker-compose.yml"
compose = "/opt/docker/immich/compose.yml"
service = "database"                # its image: is compared
```

The monitor fetches the file once a day and reports a differing `image:` line (new versions of the software itself are reported by `versions.d`). Fetch errors are silent; after three weeks without success `upstream:NAME:fetch` warns.

## Web cockpit (`[web]`)

Off by default, only for the role `server`. Every minute the job `web` of `axiom schedule` writes a page and its data to `/var/lib/axiom/web`; the reverse proxy serves this directory as plain files. AXIOM opens no port. **Whoever can open the page sees how the server is built and who visits it: put it behind a login with a second factor.** Requests and measurements are kept for good (addresses of strangers whole for 90 days, then only their network) in `/var/lib/axiom/web.db`, days older than ten packed, expect about 50 MB for the last days and below 0.1 GB a year; days since the beginning are in `long.json`. The job `web-space` measures once a night who uses the space and writes the main folder of every service to `space.json`; nothing below it is named anywhere.

```toml
[web]
enabled = true
host = "axiom.example.org"                   # name of the page, for the second lock and the links in messages
unlock_days = 7                              # how long a browser stays unlocked (1 to 90)
proxy = "caddy"                              # Compose project of the reverse proxy
caddy_logs = ["/opt/docker/caddy/log"]       # folders with *-access.log (JSON)
line_down_mbit = 100                         # speed of the internet line in Mbit/s, drawn as a limit in the network chart
line_up_mbit = 40
ports = [22, 80, 443]                        # TCP ports that shall be open from outside; others are marked and reported by the monitor
countries = true                             # fetch the lists of the address registries once a month (57 MB)
home = ["/opt/docker/caddy/conf/own_ip.list"]  # also at home: addresses, networks, or files with them

[web.devices]                                # addresses with a name of their own
"192.0.2.10" = "Laptop"

[web.logs]                                   # access log -> Compose project, only where AXIOM does not find it
"blog" = "wordpress-alpha"
```

After switching it on or off: `sudo axiom setup --enable-timers` (off: it stops and removes the units of the cockpit). An access log called `NAME-access.log` belongs to the project or container `NAME`; what is not found keeps the name of the log. Requests to `host` itself are counted as the service `cockpit`; the page "Traffic" leaves them out until switched on. What counts as home comes from the networks of the interfaces, also with public IPv6 addresses; what reaches the proxy with the changing IPv4 address of the router needs `home`. The networks of Docker are the server itself. The map needs no configuration: a project in the network of another project uses it.

### Security

"Security" also names the city of an address, read from `/var/lib/crowdsec/data/GeoLite2-City.mmdb` where CrowdSec is installed on the host; without the file only the country shows.

A block can be lifted on the page: of CrowdSec (`cscli decisions delete --ip`) and of a running Authelia 4.39 or newer (`authelia storage bans`). Like every action it wants an unlock within the last hour and is noted in the history; one that fails sends a message with the reason and stands on the page for an hour.

The page reads what is there already: `cscli decisions list` (without the list of the community), the bans of Authelia, the journal of `sshd` and of the second lock (`journalctl`, every five minutes), and the commands by hand from the history. Names that strangers tried over SSH are never kept, because people type passwords there; addresses of strangers are shortened after 90 days.

Which ports are open, the Pi finds out: once a day, when there is nothing to fetch, it tries the TCP ports on which the server listens and 28 well-known ones, over IPv4 and IPv6, at the address of `OFFSITE_TARGET`. It waits six seconds after every closed one, so that CrowdSec does not take it for an attack; that makes a few minutes. If the Pi is in the same network, or reaches the server through a VPN, this is not the view from outside. UDP is not checked.

### Second lock

**Maintenance page.** With the cockpit on (`host` set) and Caddy as the proxy, a site whose service AXIOM stopped answers 503 with `Retry-After` and, during a run, the time it is expected back. The page is only Caddy's answer when it **cannot reach** the service (an error route for 502, 503 and 504): a service that runs and answers is never behind it. It applies to what a run stopped (until it is started again or the run ends) and to what `axiom stop` stopped (until it runs again); a service that failed to start or broke by itself shows the normal error. A site belongs to a service if the address Caddy passes it to is the container or service name, or a port of the host that the container publishes. The cockpit and the site of its login never get it. The tick tells a restarted proxy again and, after a run that died, takes the page away within a minute. The backup and `axiom stop` leave the proxy project running to serve it.

**By hand.** `sudo axiom maintenance on all|NAME|HOST` puts the page **in front of** these sites, also while they run (NAME: a Compose project or `aio`; HOST: the host name of a site); `sudo axiom maintenance off [NAME|HOST]` takes it away, `sudo axiom maintenance` shows it. Nothing else removes it; `axiom start` only says that it is still set.

**Muting alerts.** An unlocked browser can pause all alerts (1, 4 or 24 hours) and resume them, accept the disk error counters (as `axiom health accept`), and mute one open finding: no more reminders until it ends or its words change (moving numbers do not count), at most 7 days. The service of the second lock only leaves a wish; `axiom web update` does it within a minute, records it in the history and says so by Matrix. Nothing else can be asked for.

**Logins at the login service.** With Authelia running in a container and its database a file (`/config/db.sqlite3` in the container), the page "Security" shows the newest tries and how many were right or wrong per day, read every minute and not copied.

After the login of the proxy the page asks for a code or a passkey of its own, once per browser and again after `unlock_days`; using the page does not make it longer. `sudo axiom web enroll` makes the secret for the authenticator app and shows it once. Passkeys are added on the page `/gate/` within ten minutes after unlocking, and deleted there; deleting one also locks the browsers it opened. After five wrong codes every further one has to wait, from 30 seconds up to 15 minutes. `sudo axiom web enroll --new` helps after a lost device: every browser is locked and all passkeys are forgotten. It is also needed after a change of `host` or `unlock_days`. The page "Security" lists all unlocked browsers, those of other accounts too, and locks each on its own. A new passkey and a newly unlocked browser are also told by message.

An unlocked browser can mute alerts. Within an hour of unlocking it can also start, stop and restart a managed stack, run a job or the backup now and restart the server or plan it (`/gate/?again` unlocks anew). The page only notes the wish; the job `web` does it within a minute as root with AXIOM's own commands, notes it in the history and says so by Matrix. Proxy and login cannot be stopped from there.

The service `axiom-gate` listens only on the socket `/var/lib/axiom/web-socket/gate.sock`, which only root can open, so also Caddy in a container of root. The proxy must send the name of the user as `Remote-User` (Authelia does). If the service does not run, the proxy shows nothing.

It also serves the live part of the page under `/gate/live/`, to unlocked browsers only. What it shows is written by the service `axiom-feed`, which runs as root and takes no connection: `systemctl status axiom-feed`.

### Caddy

`/var/lib/axiom/web` is mounted as `/axiom-web`, `/var/lib/axiom/web-socket` as `/axiom-gate`, both read-only. Both must exist before the container starts: first `sudo axiom setup --enable-timers`, then Caddy.

```caddyfile
axiom.example.org {
	header Content-Security-Policy "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
	route {
		# Only the sign-in may say who is there.
		request_header -Remote-User
		forward_auth authelia:9091 {
			uri /api/authz/forward-auth
			copy_headers Remote-User
		}
		handle /gate/* {
			reverse_proxy unix//axiom-gate/gate.sock
		}
		handle {
			forward_auth unix//axiom-gate/gate.sock {
				uri /check
			}
			header Cache-Control "no-cache"
			# The page and its data, never `/gate/*`.
			encode zstd gzip
			root * /axiom-web
			file_server
		}
	}
}
```

If the site has an access log, add `log_skip /data.json`, `log_skip /res.json`, `log_skip /res-long.json`, `log_skip /procs/*` and `log_skip /gate/live/*`: a live stream is one request of up to an hour, and the text of a search holds addresses and paths.

## Version watcher (`/etc/axiom/versions.d`)

One TOML file per program; `axiom config sync` creates examples for Headscale, Immich, Synapse, Element Web, LiveKit, PostgreSQL, Debian, Authelia, MAS and lk-jwt if missing and never overwrites a differing file. `axiom check --config` checks the files, `axiom versions` shows name, running and latest version, scheme and state.

```toml
title = "Synapse"

[[component]]          # several parts: one [[component]] each, with `name`
notify = "minor"       # major | minor | patch | any (default: major)
pattern = '...'        # optional: regex, group 1 is the version text
notes = "https://github.com/element-hq/synapse/releases/tag/{latest}"
latest = { from = "atom", url = "https://github.com/element-hq/synapse/releases.atom" }
running = { from = "container", container = "synapse" }
```

Sources of the latest version (`latest.from`): `github-release` (`repo`), `atom` (`url`), `registry` (`image`, Docker Hub; plain number tags only, otherwise `pattern`), `url` (`url` and `pattern`), `command` (`program`, `args`). Sources of the running version (`running.from`): `container` (`container`, optional `label`; otherwise the image tag), `image` (`container`, `image` with registry; for images that name their version nowhere: compares the digest of the running image with that of the newest version in the registry, public images only; `?` until the running version was once the newest one while AXIOM watched), `log` (`container`; `pattern` with group 1 = version, the newest match in the last 500 lines), `os-release`, `compose` (`file`, `service`), `command`. Pre-releases (rc, beta, alpha, pre, dev …) never count as latest.

Findings go to `MATRIX_ROOM_VERSIONS` (optional; otherwise the info room). The latest versions are fetched once a day and after an update of AXIOM, findings (`versions:NAME:update`) are derived on every monitor run; each version is reported once and is then listed by `axiom monitor status` under `new-versions`, not as a problem. A running version that cannot be read for three days is listed there under `unreadable-versions`. Fetch errors are silent; after three weeks without success `versions:NAME:fetch` reports. A new latest version is also recorded as `version_found` in the history.
