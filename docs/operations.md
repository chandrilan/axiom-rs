# Operations manual

For daily life with AXIOM: what happens at night, where to look, and what to do when something breaks.

Paths under `/mnt/…`, host names and dates in this document are examples; yours are in `/etc/axiom/`. "Server" is the machine with the role `service-node`, "Pi" the one with `storage-node`. Everything about Nextcloud AIO does not apply with `AIO_ENABLED = false`.

## How the parts fit together

```
systemd timers  axiom-tick.timer    (every minute)  ──►  axiom tick  ──►  starts due jobs
                axiom-monitor.timer (every 10 min)  ──►  axiom monitor run (read only)

Jobs of the tick: nightly · recovery-check · borg-check · your own scripts
```

Every minute the tick decides which jobs are due and starts them in their own `systemd-run --scope`. Every job holds locks: never two changing runs at once. If the maintenance lock is taken, a run is skipped or deferred, and the tick repeats it later.

## The nightly run (`nightly`, 03:00)

Order:

0. First: if an old run marker is left over, recovery brings services and AIO back
1. `pull`: fetch the container images of all running Compose projects (except `[updates] exclude`) and keep the old images as rollback tags; if the pull fails, everything stays as it is (no container update tonight), the backup still runs
2. `backup`: local Borg backup (one archive); the services start again right after their snapshot, already with the fetched images; `updates` judges them
3. `aio-backup`: the Nextcloud AIO daily backup, a step of its own (not with `AIO_OWN_BACKUP`: then AIO is part of `backup`, see [below](#axioms-own-backup-of-nextcloud-aio))
4. `snapshot`: system snapshot (Btrfs on `/`; left out if the backup's own already stays)
5. `updates`: apt, then `docker compose up -d` for all projects, a check of containers and endpoints, image rollback on errors (never data); the policy demands a confirmed backup; last the Nextcloud apps on their weekday: if that update did not go through, it is repeated every following night until it works; a failure is only a warning
6. `reboot`: decision; if necessary and safe, a restart followed by recovery

A failed step does not stop the others. At the end comes **one** message: the nightly report.

```sh
axiom nightly --dry-run       # order and skipped steps, changes nothing
axiom notify nightly-sample   # see the nightly message once with sample data
axiom status                  # contains the result of the last night
```

If the run is interrupted (signal, crash, power cut), the run marker `active-run` stays. The next boot or the `recovery-check` brings services and AIO back; at most three attempts per boot, then there is an alert.

## Where to look

| Question | Command |
|----------|---------|
| How is everything? | `axiom status` (`--json` for machines) |
| What happened? | `axiom history show --days 1` (filters: `--month`, `--kind`, `--grep`) |
| How large is the archive? | `axiom history status` |
| The monthly report names a disk far fuller than it is (up to 0.60.2) | It took the last night of the past month; from the next version it says how full the disk is today, with its date. A night without a measurement is made up by the monitor |
| "Read and written" on the storage page shows only the backup disk (up to 0.61.0) | A Btrfs was not recognised; fixed in the next version. The curves under "Resources" were right |
| The days until a disk is full do not fit what is used now | The Storage page counts what is used now as the newest measurement. Alerts, mail and the monthly report count the nights. |
| The disk forecast is off after a large clean-up | `sudo axiom history forecast-skip system` (or `data`, `backup`, `pi`) lists the changes; the same with a date, such as `forecast-skip system 2026-12-30`, leaves that one out, `--undo` takes it back. Everything else counts. To start anew instead, `history forecast-reset`: only newer measurements count, the chart keeps everything. A number shows after 2 days, a message after 7 (on the Pi's disk, which only the forecast watches, too) |
| Which state files are there? | `axiom status --state` |
| What does the health check say? | `axiom health` (open findings); the monitor reports them as `health:<key>` with reminder and all-clear, `axiom health accept` accepts today's values (on the Pi also those of the backup disk) |
| When do the jobs run? | `sudo axiom schedule` |
| Is the monitor running? | `axiom monitor status` |
| Which updates are pending? | `axiom updates simulate`, `axiom updates check` |
| Which old images are ready for a rollback (the previous one per container, for 3 days; after that only its registry digest)? | `axiom updates history` |
| How does it all hang together, who visits it? | The web cockpit, if it is on ([configuration](configuration.md#web-cockpit-web)) |
| Logs | `/var/log/axiom/axiom.log`, `cron.log` (rotated from 2 MiB, 30 generations, 30 days) |
| Where did the space go? | `axiom diagnose --print`, section "Btrfs use", or "Where the space went" on the cockpit's storage page: each subvolume, held only by snapshots, allocated but in no file |
| Something odd that you want to pass on | `axiom diagnose` (redacted export) |

Failed changing runs leave **incidents** (`incident-*.txt` in the state directory) and evidence files (`evidence/`, redacted, at most 256 KiB, the ten newest of each kind, incidents and evidence alike).

## Messages

Matrix (directly over HTTP) → mail → file in `undelivered/`; an alert that Matrix does not accept also goes to ntfy (`NTFY_URL`, optional). Without Matrix: mail, then ntfy ([message channels](configuration.md#message-channels)). The monitor resends what lies in `undelivered/` as soon as a way works again. What went out only by e-mail or ntfy because Matrix did not take it is handed on to Matrix later, marked "(late)" with the time it was sent. In Matrix there are two rooms: info and alert.

- The monitor reports only after a number of failures in a row (`MONITOR_THRESHOLD`).
- It reminds only when data is at risk, all in one message at most once per `MONITOR_REMIND_HOURS`; what is new since the last nightly report appears there as "Newly open" (without version findings; Pi: a weekly reminder).
- A flapping check gives one alert, the nightly report counts the rest; an all-clear comes on its own only after more than a day.
- Alerts of the nightly run are collected at the top of the nightly report; only what cannot wait comes at once (a service does not start, the backup disk is full, a call stands still).
- `axiom notify history 30d` shows what came how often.

```sh
axiom notify test info "Hello"     # check the delivery
axiom notify test alert "Hello"
axiom monitor hold 120             # no alerts for 2 hours (default 60, at most 1440 minutes)
axiom monitor release              # end the silence
axiom monitor dismiss KEY          # take a finding off the list until it says something new (mute KEY, unmute KEY)
```

## Setting up a dead man's switch

A server without power or network cannot report itself. So every monitor run (every 10 minutes) calls an address at a service outside; if the calls stop, that service reports. Without `HEARTBEAT_URL` nothing happens. Setup, for example at healthchecks.io (one check each for server and Pi):

1. Create an account with a mail address that is **not** hosted on your own server.
2. Create a check: period 10 minutes, grace 30 minutes (a restart should not alert).
3. Put the "ping URL" into `/etc/axiom/config.toml`: `HEARTBEAT_URL = "https://…"`.
4. `sudo axiom check --config && sudo axiom monitor run`; the check at the service is then "up".

Do not share the address: whoever knows it can fake the sign of life. Maintenance or `monitor hold` does not interrupt the calls; pause the check at the service for a longer planned shutdown.

## Getting files back

```sh
sudo axiom restore list                                   # the newest archives
sudo axiom restore files latest etc/hosts                 # search paths
sudo axiom restore get latest etc/hosts --to /root/back   # into a NEW directory
```

This only reads; an existing target directory is refused, nothing is overwritten. It is also meant for practice.

## Before maintenance

Restart or switch off the server with `sudo axiom reboot now` or `sudo axiom poweroff`, not with `systemctl`: AXIOM stops AIO and the services cleanly and notes it as wanted, so the next boot starts everything and reports no unplanned reboot. Both refuse while a run is active.

```sh
sudo axiom schedule pause all --reason "Import"   # no jobs, no alerts about missed ones, until resume
sudo axiom schedule pause nightly --for 48h       # or with an end
axiom monitor hold 120                       # monitor completely silent (at most 24 h)
# ... maintenance ...
sudo axiom schedule resume all                    # nothing is made up; the next regular run counts
sudo axiom schedule nightly once 22:00            # only the next run at another time; `once off` takes it back
axiom monitor release
```

**What is running?** `sudo axiom watch` shows which run holds the maintenance, since when, and follows its log and the progress of long calls; Ctrl+C ends only the look. the line `running now` of `axiom status` names it, and a command that is refused because of it says so too.

Changing commands (`backup run`, `updates run`, `reboot run`, `aio backup`, `start`, `stop`, `snapshot create`, …) hold the maintenance lock. If something is running, they say so and do nothing. `start` and `stop` also refuse during the nightly run. `stop` pauses the monitor for 60 minutes (a longer pause stays longer), `start` only ends that pause.

## Checking backups

```sh
axiom backup check               # the repository, depth by date (default)
axiom backup check --quick       # faster
axiom backup check --full        # full check
```

The weekly run (`borg-check`, Sundays 06:00) includes a restore sample from the whole archive (`BORG_RESTORE_SAMPLE`). Practising a **complete restore** by hand remains your job (every six months). The repository on the Pi is a copy of the same repository with the same passphrase (`BORG_PASSPHRASE`); the passphrase itself is not on the Pi.

## Restore Nextcloud

`sudo axiom restore nextcloud [ARCHIVE]` puts Nextcloud AIO back to the newest archive, or to one that `sudo axiom restore list` shows (`…-nextcloud-aio`). It **replaces** data, database and settings; what was written since is lost, so it asks you to type `restore`. AXIOM stops AIO, lets AIO's own restore container do the work (hours for a large data directory; `docker logs -f nextcloud-aio-borgbackup`), fetches the images of that state and starts AIO. It needs the running master container and a local repository in a folder named `borg`.

On Btrfs, AXIOM takes a snapshot of AIO's volumes and data directory after the stop and before the restore (V-497). Picked the wrong archive? Go back to it as under "Kept snapshots" below (`axiom status` shows it as `before a restore`). It stays at least 3 days, until the next AIO archive after that, and needs room for what the restore rewrites. Without Btrfs a warning says that nothing is kept.

AXIOM starts that container through an inside of AIO which an update may change (the weekly `aio tests` try it). If it fails, restore in the AIO interface ("restore from backup", same folder and passphrase): that way always works.

## AXIOM's own backup of Nextcloud AIO

With `AIO_OWN_BACKUP = true` (default off, V-411) the `backup` step saves AIO itself: newer images are fetched while Nextcloud runs, `STOP_CONTAINERS` while the other services stop side by side (V-507), and in this one standstill all snapshots are taken (AIO's volumes and data directory, the services, the system). The services start again, then `AUTOMATIC_UPDATES=1` updates and starts AIO, then Borg reads the snapshots while everything runs (V-503). Nextcloud is down for its stop, the stop of the other services, the snapshots, their start and its update. The archive is `<stamp>-nextcloud-aio` in AIO's layout, so the AIO interface restores it as before. Where no snapshot can be made (a data disk without Btrfs), Nextcloud stands until Borg has read everything.

AIO is left alone, with an alert, while its own daily backup is switched on or additional backup directories are set. Without a clean stop (database dump of this stop, no `export.failed`) there is no archive and no update; AIO is started again. If the update fails, AIO is started and the update tried once more.

**Before you switch it on, make a trial and restore it yourself:**

1. In the AIO interface: switch the daily backup off (delete its time) and leave "additional backup directories" empty.
2. `sudo axiom aio backup --own` (stops and updates Nextcloud; the first run reads all data once, which can take hours, with Nextcloud running again where there is a snapshot).
3. `sudo axiom restore list` shows the new `…-nextcloud-aio`.
4. **On another machine or a virtual machine**, never on the server: install a fresh AIO, give it a copy of the backup folder (`<backup mount>/<folder>`, or the Pi's copy after its next pull) and the Borg passphrase, and restore that date in the AIO interface ("restore from backup"). Log in, open some files, check the Nextcloud version.
5. Only then set `AIO_OWN_BACKUP = true` in `/etc/axiom/config.toml`.

**Kept snapshots (Btrfs only, V-450).** AIO's snapshot is taken into `.axiom-kept` at the top of each file system and removed once the archive is there. If Borg fails, or the run dies (power cut), it stays; after an unclean stop one is taken before AIO starts again (as after a power cut: the database replays its log). Of repeated failures the first and the newest stay; the state before a restore stays 3 days at least. `sudo axiom status` shows them as `kept-aio-snapshot`; `/var/lib/axiom/aio-kept-snapshots` lists per line time, kind, subvolume, the part inside it and where that belongs.

To go back to one, after an update broke something (the AIO interface cannot restore it): stop AIO there, then for each line of that time `sudo rsync -aHAXx --numeric-ids --delete <part inside>/ <where it belongs>/`, and start AIO **without** an update (`sudo axiom start aio`). A kept snapshot lies on the same disks as the data: it is no backup against a dead disk.

Back: set it to `false`; the night uses AIO's daily backup again. Kept snapshots go with its next confirmed backup.

## Back after a broken update (root on Btrfs)

With `/` on the Btrfs subvolume `@`, AXIOM takes one read-only snapshot of the system every night before the updates and keeps `SNAPSHOT_KEEP_NIGHTS` of them (1 to 30, default 1, the same for the data) (the backup's snapshot of `/` is the one; the step `snapshot` takes its own only if the backup left none); Timeshift is not used and can be removed with its old snapshots (`sudo apt purge timeshift`). The snapshots lie in `@axiom-snapshots` at the top of the file system. Going back:

```sh
sudo axiom snapshot list
sudo axiom snapshot rollback 2026-12-26_03-04-05   # asks for the name once more
sudo systemctl reboot
```

Only the system goes back. What stays as it is now: subvolumes below `/`, `/home`, `/root`, `/opt/docker`, the data of Docker and containerd, `/var/log`, AXIOM's state, the backup targets outside `/etc` and `/usr`, and the paths in `rollback-keep.list`; the command lists them before it asks. Docker is stopped for it and starts again with the restart. The system as it was stays as `replaced-…` for a week and can be named for `rollback` like a snapshot. Go back and restart at once: what the running system writes in between to places that are not kept is lost. A `/boot` of its own is not turned back. If the system does not start at all, this command cannot be run: restore it from a live system (next section).

## Restore the system (root on Btrfs)

For a dead system disk and for a total loss, if `/` was the Btrfs subvolume `@`. From a live system, `axiom restore system` partitions the new disk as AXIOM recorded it every night (same file system UUIDs), brings everything back from the night's archive (`…-full`; for a day before 0.31.0 from the archive `system-disk` and those of the services), and writes initramfs and boot loader. It is tested in virtual machines (`scripts/restore-tests.py`), not on real hardware.

1. After a total loss, first do steps 1 and 3 of [Total loss of the server](#total-loss-of-the-server).
2. Boot a Debian live system of the same release, in the same mode as the server (UEFI or BIOS). In a root shell: `apt-get update && apt-get install -y borgbackup btrfs-progs dosfstools`, then put the AXIOM binary there: every backup keeps the installed one as `server-backup/axiom-binary` on the backup disk, so nothing has to be downloaded (`install -m 755 /mnt/backup/server-backup/axiom-binary ./axiom`). Without it, fetch and check a release ([installation.md](installation.md)).
3. Mount the disk with the repository, for example at `/mnt/backup`. Leave the new system disk unmounted.
4. A lost data disk is set up by hand (for example `mkfs.btrfs -d raid1 -m raid1 /dev/sda /dev/sdb`) and named with `--data`; existing data disks need nothing.
5. Restore (`lsblk` shows the disk names; everything on `--disk` is lost, it asks before):
   ```sh
   read -rs BORG_PASSPHRASE; export BORG_PASSPHRASE
   ./axiom restore system --disk /dev/nvme0n1 --repo /mnt/backup/server-backup/borg
   ./axiom restore system --disk /dev/nvme0n1 --repo /mnt/backup/server-backup/borg --data /mnt/data-raid=/dev/sda   # with a new data disk
   ```
   `--state 2026-12-20` takes the backup of another day, `--without /mnt/x` leaves a disk away for good (its `fstab` line is commented out).
6. Restart without the live system, then `sudo axiom start`, `sudo axiom check` and `sudo axiom setup --enable-timers` (AXIOM does not run by itself before that). Restore Nextcloud with `sudo axiom restore nextcloud` (with its master container running; [below](#restore-nextcloud)) or in the AIO interface. After a total loss, resume the Pi only after a good night.

What it does not do: a backup target that already has content on a data disk is left as it is (it is newer than the backup); Docker images are pulled again, and volumes come back only if they are backup targets; a root on LUKS, LVM, RAID or several devices cannot be restored; the backup must be from a version of AXIOM that records the layout.

## Total loss of the server

The server is gone (fire, theft, all disks dead), only the Pi is alive. With the root on Btrfs, steps 2, 5 and 6 are [Restore the system](#restore-the-system-root-on-btrfs). The rest of the steps follows from the design and has not been rehearsed as a whole.

**What must exist outside the server** (password manager). Check it once a year and set the date as `RECOVERY_KIT_CHECKED`, otherwise `axiom check` reminds you:

- the Borg passphrase (`BORG_PASSPHRASE`, the same as in the AIO interface)
- the Borg key: on the server, `sudo borg config <BORG_REPO> key | head -c 20` shows whether it lies in the repository (`repokey`, the normal case: some text appears). If the output is empty, it lies only in `/root/.config/borg/keys` and must be saved with `borg key export`.
- access to the Pi: SSH key, address and port, or the place where the disk is
- access to GitHub (this repository and those with your Compose stacks and scripts), to the domain provider and to the mail account

**Order** (example: `BORG_REPO` is `/mnt/data-backup/server-backup/borg`):

1. **Stop the Pi**, so that it does not fetch something empty: on the Pi `sudo axiom schedule pause storage-pull --reason "total loss"`. The last good state lies on the Pi's disk under `@snapshots/<date>/server-backup/borg` (read only); `sudo axiom status` names the newest.
2. Set up the new server: Debian, Docker, `borgbackup`, disks mounted at the old paths.
3. Copy the repository back to the path of `BORG_REPO`. Over a slow line it is faster to fetch the Pi's disk and connect it (Btrfs, mount read only).
4. Check: `sudo borg list /mnt/data-backup/server-backup/borg` (asks for the passphrase; answer the question about the new location of the repository with `y`).
5. Install AXIOM ([installation.md](installation.md)), then first get `/etc/axiom` from the archive that contains `/etc`: `sudo borg extract /mnt/data-backup/server-backup/borg::ARCHIVE etc/axiom` in an empty directory. With this configuration `axiom restore list` and `axiom restore mount` work.
6. Bring the services back: `sudo axiom restore mount` shows the newest day as one tree; copy the paths of the services from there to their place with `cp -a` while no service runs. Nextcloud: start its master container, then [`sudo axiom restore nextcloud`](#restore-nextcloud).
7. `sudo axiom restore umount`, start the Compose projects in the order of `services.toml`, `sudo axiom check`, then `sudo axiom setup --enable-timers`.
8. Only after a good night, on the Pi: `sudo axiom schedule resume storage-pull`.

## The Raspberry Pi

The Pi holds the second copy, ideally in another building. It needs no open port and never restarts on its own. Its jobs:

| Command | Job | Purpose |
|---------|-----|---------|
| `axiom storage pull` | `storage-pull` | fetch the backup from the server |
| `axiom updates run [--dry-run]` | `storage-apt` | apt updates without a restart |
| `axiom storage scrub [--dry-run]` | `storage-scrub` | check every Btrfs |
| `axiom storage balance [--dry-run]` | `storage-balance` | free chunks when a Btrfs runs out |
| `axiom storage defrag [--dry-run]` | `storage-defrag` | rewrite everything, every quarter (a Pi: once a year) |
| `axiom storage mount` | – | mount what is missing at boot |
| `axiom storage rejoin [--dry-run]` | `btrfs-rejoin` | takes up a Btrfs device that dropped out and came back |
| `axiom health accept` | – | accepts today's SMART and Btrfs values (after a warning you have checked) |
| `axiom disk-check --boot` | – | the message after a restart with the last state before it |

**`axiom storage pull`**

- Pulls the backup from the server (with a snapshot)
- Unattended it first asks the server ("is a run active? is there a newer backup?") and ends at once if there is nothing to fetch
- Runs every 5 minutes by default (`every 5m at :02`), `sudo axiom schedule storage-pull 04:30` sets a daily slot

**`axiom updates run [--dry-run]`**

- Apt updates without a restart
- Removals only for packages the same plan replaces

**`axiom storage scrub [--dry-run]`**

- Btrfs scrub of the backup disk and of every other Btrfs (also on a server), evaluation of the device counters
- A scrub that a restart cut off goes on after the boot
- After a clean scrub a balance when little space is unallocated, and every January, April, July and October one of the data chunks that are less than half full (a message only if space stays short)
- Once a quarter, after a clean scrub, `borg check --repository-only` on a throwaway snapshot of the newest good copy, without the passphrase; a damaged repository raises an alert

**`axiom storage balance [--dry-run]`**

- Does nothing until a Btrfs can make no new chunk (under 1 GiB unallocated)
- Then balances data chunks in steps (`-dusage` 0, 10, 25, 50) and says what it freed or that data must go
- After a balance that did not help the next comes a day later

**`axiom storage defrag [--dry-run]`**

- Writes every extent anew and compressed (zstd), subvolume by subvolume, snapshots left out; frees space that is allocated but in no file
- Only while 15 % and at least 20 GiB are free, and only a subvolume that holds less than what is free: snapshots keep the old blocks until they expire
- Says how much each Btrfs freed
- It runs until every subvolume was done once: before the next subvolume it stops for maintenance and goes on afterwards, also after a restart
- Snapshots keep the old blocks until they go

**`axiom storage mount`** (unit `axiom-mount.service` at boot, not on a storage node alone)

- Mounts every Btrfs of `/etc/fstab` that is missing
- After `BTRFS_DEGRADED_AFTER_SECONDS` (60) of tries with `-o degraded`

Which jobs run by default depends on the role: a job of another role is `off` and can be switched on with `sudo axiom schedule <job> <time>`. The monitor watches the Pi's disk (SMART once a day, Btrfs counters, mount; keys `pi:smart`, `pi:smart-counters`, `pi:btrfs`); rising counters report with a reminder until they are accepted with `axiom health accept`.

A good pull does not report itself: its result is in the server's nightly report (line `Offsite:`). The report waits 10 minutes for it, up to 3 hours while a pull runs; after that the result comes as its own message "AXIOM offsite copy completed". Warnings of the Pi go to the alert room; failed pulls only once they fail for half an hour, then at most daily and with an all-clear. Server and Pi should run the same version: the Pi follows the server by itself, at its next pull after the server was updated, to exactly that version. If that fails it is tried every hour and alerts from the third try. After each new copy the Pi also tells how full its backup disk is; the server forecasts it like its own disks.

On the server `axiom offsite check` checks the gate (read only); `axiom offsite serve` is the forced command of the pull user and not for use by hand. If the pull stays away, the server reports after `OFFSITE_PULL_OVERDUE_SECONDS`. If a disk has to be switched on by hand after a restart of the Pi, somebody must be there; a due restart is therefore not reported, only `axiom status` on the Pi shows it (`restart: due`). Without a new kernel or firmware it names the command for a soft restart (systemd 254 or newer), which starts all programs anew while the kernel keeps running and USB disks keep their power. Try it the first time while somebody is there.

## USB disks of a Btrfs mirror

A USB disk that drops out comes back under another name, and a mounted Btrfs does not take it up again. With `dm-multipath` below each disk (V-395) the name stays: a short dropout (30 seconds) only makes writes wait, after a longer one the disk is taken up without an unmount, and the job `btrfs-rejoin` scrubs what it missed.

1. `sudo apt install multipath-tools`
2. Write `/etc/multipath.conf`, at first **without** the two lines `wwid "NAME-OF-DISK-…"` (with them step 3 cannot name the disks by their own serial number). Every other disk stays as it is:

   ```
   defaults {
       user_friendly_names no
       find_multipaths no
       allow_usb_devices yes
       polling_interval 2
       max_polling_interval 2
       no_path_retry 15
   }
   blacklist {
       wwid ".*"
   }
   blacklist_exceptions {
       property "ID_SERIAL"
       wwid "NAME-OF-DISK-1"
       wwid "NAME-OF-DISK-2"
   }
   ```

3. `sudo axiom setup` writes two udev rules:
   - `59-axiom-multipath-usb.rules` lets udev know the name of a USB disk before multipath asks for it (without it a boot can mount the raw disks instead of the mappings); `axiom check` warns while it is missing.
   - `59-axiom-usb-serial.rules` runs `ata_id` after it: where the enclosure passes ATA through, a disk has its own name (`MODEL_SERIAL`) and keeps it in another enclosure; else the name of the **enclosure** stays (`VENDOR_MODEL_SERIAL-0:0`). It is written only when no name in `/etc/multipath.conf` changes by it: every listed name belongs to a connected disk, and `ata_id` gives no other. The links of a disk in `/dev/disk/by-id` then start with `ata-` instead of `usb-`.
4. Only now read the name of each disk of the mirror and add it as a line `wwid "…"` under `blacklist_exceptions`: `sudo udevadm trigger --settle /dev/sdX && udevadm info -q property --property=ID_SERIAL --value /dev/sdX`. A name read before the rules matches nothing afterwards. It must be unique, and the same after the disk was plugged in again. A disk that only has the name of its enclosure needs the new one in another enclosure. `axiom check` warns when a name matches no connected disk.
5. With the disks unmounted: `sudo systemctl restart multipathd`, then `sudo multipath -ll` shows one mapping per disk.
6. Use whole disks, without partitions, and only the mappings: `mkfs.btrfs -d raid1 -m raid1 /dev/mapper/NAME-1 /dev/mapper/NAME-2`. An existing Btrfs only has to be mounted anew, nothing on the disks changes.
7. In `/etc/fstab` with `UUID=` and `nofail`; in `config.toml` `BTRFS_REJOIN = true`.
8. Where `/etc/smartd.conf` names the disks of the mirror one by one, give each line `-d removable` (besides a `-d sat` it may have), then `sudo systemctl restart smartmontools`. Else `smartd` exits when one disk is missing at boot and watches none; `axiom check` warns.

The rejoin also stops, and starts again, every running container with a mount from the file system, listed or not (`axiom check` names the unlisted ones), and after the unmount looks whether the kernel let it go; if not, the report names who holds it (V-498).

A disk that was missing at boot is not taken up by the mapping alone: the job `btrfs-rejoin` stops the services for a moment and mounts again. Files with `chattr +C` have no checksum and can stay old on a disk that was away for longer. The monitor reports a USB disk that is used directly although `/etc/multipath.conf` is there.

## A disk of a Btrfs mirror is dead

The services keep running on the other disk; after a restart it is mounted `degraded`. The new disk must be at least as large as the dead one. It is tested with this text in a virtual machine (`scripts/disk-tests.py`, scenario `replace`).

1. `sudo btrfs filesystem show /mnt/data` names the missing disk: `devid N` marked `MISSING`, or `*** Some devices missing` (then the number that is not listed).
2. Connect the new disk. With USB disks on `dm-multipath`: read its name as in step 4 above, put it in place of the dead one's line in `/etc/multipath.conf`, then `sudo multipathd reconfigure`; `sudo multipath -ll` shows its mapping. `NEW` below is that mapping (`/dev/mapper/…`), else the disk (`/dev/sdX`).
3. With `DEVID` from step 1. **`wipefs` destroys what is on `NEW`: check the name twice.**

   ```
   sudo wipefs -a NEW
   sudo btrfs replace start -B -r DEVID NEW /mnt/data
   sudo btrfs filesystem resize DEVID:max /mnt/data
   sudo btrfs balance start -dconvert=raid1,soft -mconvert=raid1,soft /mnt/data
   sudo btrfs scrub start -B /mnt/data
   sudo axiom health accept
   ```

   The balance mirrors what was written while only one disk was there. `/etc/fstab` stays as it is: it names the file system, not the disk.

## Retention of the backups

AXIOM alone decides what stays: `BACKUP_KEEP_DAILY` (30) and `BACKUP_KEEP_MONTHLY` (6). The archives of AXIOM and of AIO lie in the same repository, count as one backup state and expire together (`borg delete`, then `borg compact`). To keep AIO from cleaning up on its own, set `BORG_APPEND_ONLY=true` on the master container: AIO then only adds archives and runs neither `prune` nor `compact` (AIO source, `Containers/borgbackup/backupscript.sh`, checked 2026-12-19). `axiom check` warns while this is missing and AIO's own rule (default: 7 days, weekly, monthly) keeps less than AXIOM's. On the server:

```bash
docker inspect nextcloud-aio-mastercontainer --format '{{range .Config.Env}}{{println .}}{{end}}' | grep -E 'BORG_(APPEND_ONLY|RETENTION)' || echo "nothing set"
```

```bash
docker inspect nextcloud-aio-mastercontainer --format '{{index .Config.Labels "com.docker.compose.project.config_files"}}'
```

In the Compose file shown, add under `environment` of the master container: `BORG_APPEND_ONLY: "true"`. Then in the directory of that file:

```bash
docker compose up -d nextcloud-aio-mastercontainer
```

```bash
sudo axiom check
```

## What happened just before a crash

`axiom-feed` appends one line every ten seconds (the average since the line before; an open page gets values every three seconds, showing one minute every second) to `/var/lib/axiom/seconds/now.csv` (about twelve hours, the twelve before in `earlier.csv`): time (Unix seconds), processor %, RAM used, swap used, bytes read and written per second, load, network received and sent per second, percent of time waited for processor, RAM and disks; then per container `name=processor;RAM;swap;disk;network;waiting`, and per service of the host the same as `@name=…` (the network stays empty).

```bash
sudo tail -n 120 /var/lib/axiom/seconds/now.csv
```

## Setting up the release key

`axiom self-update` installs a release only if its Ed25519 signature matches the key in `release-key.pub`, which is built into the binary; the checksum alone only proves that the file is complete. As long as no key is built in, only `sudo axiom self-update --build` works. One-time setup on your own computer (the private key leaves it only as a GitHub secret; create the environment `release` first):

```bash
openssl genpkey -algorithm ed25519 -out axiom-release.pem
# public key as 64 hex characters into the file of the repository (the line below the comments):
printf '%s\n' "$(openssl pkey -in axiom-release.pem -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')" >> release-key.pub
# private key as a secret of the environment "release":
gh secret set AXIOM_SIGNING_KEY --env release --repo OWNER/REPO < axiom-release.pem
shred -u axiom-release.pem
git add release-key.pub && git commit -m "feat(selfupdate): release key" && git push origin main
```

The environment `release` holds the signing key. In a public repository also set required reviewers (*Settings → Environments → release → Required reviewers*): then nothing is signed without your approval. Under *Deployment branches and tags* on the same page allow only `main`: the workflow stops on other branches, but somebody with write access could take that line out on a branch of their own. GitHub does not offer this for a private repository of a free account. The workflow `release` starts only by hand (`workflow_dispatch`). The first signed release is still installed by hand or with `--build`; from then on every machine checks by itself.

## Looking through a backup state

`sudo axiom restore mount [DAY] [DIRECTORY]` mounts the archives of one day (AXIOM's and AIO's) as one tree, read only and under the original paths; without arguments the newest day (`latest`) under `/mnt/axiom-stand`, for example `sudo axiom restore mount 2026-12-18 /mnt/state`. `sudo axiom restore mount --all` shows all days at once, one tree per day `/mnt/axiom-stand/<YYYY-MM-DD>/`. Every single archive is under `<DIRECTORY>.parts/repo/<archive>`; archives created later appear only after mounting again.

Afterwards run `sudo axiom restore umount [DIRECTORY]`: while something is mounted, the repository is locked for writers and the nightly run waits. `--for 2h` unmounts by itself; if a program is still in the tree then, it stays mounted. The monitor alerts two hours before the nightly run or after 24 h (`backup:restore-mount`).

## Daily snapshots

What the nightly backup reads stays afterwards as read-only snapshots for `SNAPSHOT_KEEP_NIGHTS` nights (1 to 30, default 1), to fetch a deleted or damaged file back at once. It lies at the top of the mounted file system and only root can read it: A subvolume the backup does not read is saved at the same moment if `SNAPSHOT_PATHS` names it. Deleted data keeps its space that long.

```
sudo ls /mnt/data-raid/.axiom-daily/
sudo cp -a /mnt/data-raid/.axiom-daily/2026-12-27/photos/<file> /mnt/data-raid/photos/
```

The name is the path below the mount point with `+` for `/`. A path has to be a subvolume of its own; a subvolume inside it is not part of its snapshot and has to be named too. It is no backup (same disks), and a database that was running is in it as after a power cut: restore databases from the backup. What is deleted keeps its space until the last snapshot with it is gone. The backup leaves the folder out.

## Known risks

Known, not solved, and accepted for now.

- **A file saved just before a crash can be gone on a Btrfs mirror** (V-464, a fault of btrfs, reported upstream, not fixed): a disk drops out while a program saves (`fsync`), and the power fails or the machine crashes within about 30 seconds. At the next mount btrfs may take the disk with the older state. AXIOM reports disks that disagree (V-466); check the files of those minutes or take them from the backup. The mount option `notreelog` would close it and was not taken: every `fsync` would become much slower.

## Common problems

- **A service shows far more space for one night, and less again the next (up to 0.70.2):** a helper container had mounted the backup disk while the space was measured; fixed.
- **The card after the planned restart says "Reboot failed (status 143)" (up to 0.70.2):** the restart had worked; fixed.
- **The card of the running night says "Services offline 0 s" and no bar runs (up to 0.70.2):** only the display; fixed. The log of the night and "Services offline" under "Backup" have the real times.
- **`axiom status` says "services running in …: unknown" for every project (up to 0.69.0):** the shell stood in a folder that is gone; `cd /` and ask again. Since then AXIOM leaves such a folder by itself and names the reason.
- **A dismissed finding stayed under "monitor-open-problems" although it was over (up to 0.69.0):** fixed; the next monitor run closes it. Until then `axiom monitor unmute KEY` makes the same problem heard again.
- **"AXIOM: live data" holds hundreds of MB, near its limit of 256 MB (up to 0.68.0):** after large container logs the allocator kept the freed buffers; the services give them back now.
- **The night report named findings under "Still open" that had been dismissed or muted (up to 0.61.0):** fixed; what was taken off the list is no longer named there.
- **"⛶" under "Details" closed the view instead of enlarging the chart (up to 0.59.0):** fixed; the page check now presses every button of every view.
- **Curves with holes of a minute or two while the server ran (up to 0.57.0):** a measurement that came late left a minute without a value; since then one such minute is filled, and `axiom.log` says `resources: … minute(s) without a measurement` with the seconds since the one before.
- **An upload in the home network looks like internet traffic far above the line (up to 0.57.0):** "Network to the outside" held both; there are now two cards, and the global IPv6 prefixes on the server's links count as home network (`nft list set inet axiom_count own6`).

- **After the planned restart the night shows "reboot failed with exit status 143", and `smartctl` or the kernel log are called missing:** up to 0.55.0 the night went on checking while the machine went down. `sudo axiom health run` clears the findings.

Every message about an error names its evidence file (`evidence/…`) and the incident (`incident-…`) in the state directory at the end; the incident names the evidence and the state of the machine at that time (load, free memory, uptime). If a message reached nobody, AXIOM sends it again at the next run.

**Night, services and recovery**

| Symptom | Look at / do |
|---------|--------------|
| Btrfs uses clearly more than all files add up to | See `axiom diagnose` (section "Btrfs use"): blocks overwritten in part stay allocated as a whole (databases, after `btrfs-convert`), and snapshots keep what was deleted. `sudo axiom storage defrag` rewrites them; the space comes back once the snapshots are gone |
| `axiom check` warns "unknown files" `finding-lines.json`, `monthly` or `btrfs-rejoin-stopped` (up to 0.45.0) | They are AXIOM's own files; leave them. Gone with the next version |
| A service "was never backed up" although its data lies in the archive (up to 0.41.0) | One of its `paths` in `services.toml` is missing or holds no file, for example an empty upload folder: take it out of `paths` or put it into use. From 0.42.0 the cockpit names the path. |
| A job shows "started" in `axiom schedule` but does nothing; `cron.log`: "Failed to start transient scope unit" (up to 0.41.0) | A process of an earlier run keeps its unit: `sudo systemctl stop axiom-job-NAME.scope` |
| Alert "the tick started … but it never ran" | The program did not come up: read `cron.log`; once the cause is gone, the next start by the schedule clears the alert (a reboot does too) |
| Every website shows the maintenance page while only one service is stopped (up to 0.29.0) | Fixed in 0.30.0. At once: `sudo docker exec caddy caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile` (with the name of your Caddy container). |
| A running service stood behind the maintenance page (up to 0.34.2: before a stop, or after a run that died) | Fixed: the page is only Caddy's answer for a stopped service that cannot be reached. One set with `axiom maintenance on` stays until `sudo axiom maintenance off`. |
| A message came by mail but is missing in Matrix (up to 0.34.2) | Matrix on the same server was not up yet. Now the monitor hands it on when Matrix is back. |
| All services are down while the backup runs (0.29.0, "No snapshot" or no start after the snapshot) | A night with a pull counted every group as updated; fixed in 0.30.0: `sudo axiom self-update`. The running backup starts each group again after its archive. |
| The machine does not come back after a boot; the screen shows "Kernel panic", for example after `run-init: nuking initramfs contents` | Switch it off and on. So that it restarts by itself: add `panic=30` to `GRUB_CMDLINE_LINUX` in `/etc/default/grub` and run `sudo update-grub` (Raspberry Pi: append it to the line in `/boot/firmware/cmdline.txt`). The initramfs then restarts on its own errors too instead of giving a shell. |
| "before the Btrfs at … was mounted, devid … had the same generation … and a different log" | A disk refused writes just before a power cut or crash, and the file system was mounted from the older state (V-464). Check the files saved in those minutes, or get them from the backup. The message stays until the next restart. |
| The page "Storage" shows every disk twice, once without the last four characters of the name | Disks were named by model alone before; the history of both names is one line since this version. Nothing to do. |
| "another rejoin run is at work on it" | A run by hand or of the job is rejoining or scrubbing; `sudo axiom watch` or `axiom status`. It ends by itself (V-505). |
| A boot recovery fails on a service that only runs once (up to 0.35.3) | Give it `restart: "no"`; from 0.36.0 it then counts as done when it ended with status 0 (V-504). |
| "the file system is unmounted, but the kernel still holds it: …" after a rejoin | The named process has it mounted in a mount namespace of its own (a container, a sandboxed unit). Stop it, then `sudo axiom storage rejoin`; a restart also helps. |
| "the Btrfs at … uses /dev/sdX directly and not through dm-multipath" after a boot; `journalctl -b` shows "multipath … failed to get sysfs uid" and "Device or resource busy" | The udev rule `59-axiom-multipath-usb.rules` of step 3 under "USB disks of a Btrfs mirror" is missing; `sudo axiom setup` writes it. Then restart. |
| "history database: database is locked" in the log, runs missing in the history (up to 0.31.0) | Every start wrote to the database and gave up after 5 s on a busy disk (defrag, scrub). Fixed in 0.32.0; the events lost then stay lost. |
| The map says "NaN errors" at a mirror (up to 0.32.0) | A scrub found something and the page read its error summary as a number; the disks were not affected by it. Fixed after 0.32.0; the values are under the mirror and in `btrfs scrub status` |
| "job NAME ended with exit code N (…): …" | The reason stands after the colon; without one see `job:<name>` below. A job that met an invalid `config.toml` is started again once the file is valid, within its catch-up window; after that the message says that the run is lost. A start that finds another run at work ends quietly (by hand: exit code 75) |
| "the Btrfs at M lost device N" | Check disk, cable and power. The services keep running on the other disk. It is taken up again only after an unmount: by hand, by a restart, or by itself with `BTRFS_REJOIN = true` (see `axiom storage rejoin --dry-run`). The system disk needs a restart. USB disks: with "USB disks of a Btrfs mirror" above a dropout needs no unmount. Dead: "A disk of a Btrfs mirror is dead" |
| `axiom setup` fails at `enable --now axiom-mount.service`, or `axiom storage mount/scrub/rejoin` "does not exist on this machine" | A fault of 0.19.0 on a server. Update to 0.19.1, then `sudo axiom setup --enable-timers` once more |
| Services are not up after the night | `axiom status`, then `axiom boot recover`; incident and evidence are in the state directory |
| After a boot "boot recovery is incomplete" although all services run; the log says `Service … is not running after recovery` for a helper that only runs once | Known (V-504): take that stack out of `services.toml`, then `sudo axiom boot recover` |
| The web cockpit answers 502 or "data stands still" | `sudo axiom schedule web`, `systemctl status axiom-gate.socket axiom-gate.service`; without a secret (`sudo axiom web enroll`) the second lock does not start and the page stays closed. Is the clock of the phone right, if no code is accepted? |
| Alert "AXIOM dropped an unknown service" | A service was renamed or removed while a run was unfinished, or Compose gave half an answer. Look at `docker compose ps -a` of the named project and start what is missing |
| The cockpit shows no open ports | They come from the Pi, at most a day after its update: `cat /var/lib/offsite-pull/last-ports` there says when it last tried. Both machines need 0.15.0 and `[web]` must be on |
| The cockpit says "As of …" instead of "Live", no output, no search | `systemctl status axiom-feed axiom-gate` (internet and home network only once a minute: `systemctl status axiom-count`); units of an older version: `sudo axiom setup --enable-timers`. The page goes on once a minute |
| The cockpit says a database "asks for a password that its container does not name" | AXIOM takes the access from the environment of the container: `POSTGRES_USER`, `MARIADB_ROOT_PASSWORD` or `MYSQL_ROOT_PASSWORD` (also `…_FILE`), `REDIS_PASSWORD`. A password that stands only in the `command:` of Redis can be given there as well |
| "Another AXIOM maintenance run is active" | `axiom status` shows the run; do not touch `/run/axiom/locks` by hand |
| Nextcloud is off after the nightly run, `axiom aio status` says `stopped` | `sudo axiom start aio` (without updates), then `axiom aio status` and `axiom boot recover`. AXIOM starts AIO by itself after a failed AIO step; an unverified recovery keeps its run marker, and the next check tries again (three attempts per boot, a recovery started by hand gets a new budget) |
| "AXIOM updates blocked by AIO state" with `state: unhealthy` right after the AIO backup | Usually Nextcloud was still starting. `axiom status`, `axiom boot recover`, then `docker inspect --format '{{json .State.Health}}' nextcloud-aio-apache` (and `nextcloud-aio-nextcloud`) and `axiom aio status`. AXIOM waits up to an hour for `unhealthy` after a start |
| Several open problems at once after a pause or a missed night | One cause: `run missed`; the consequences are listed below it in `axiom monitor status` and do not report on their own. The same holds for a service others `needs`, the reverse proxy, a missing mount and Docker; what still fails 15 minutes after its cause is over reports itself. A wanted delay: `sudo axiom schedule pause nightly --for 2d --reason "…"`; the age of the backups then counts from the end of the pause |
| After Ctrl+C or `systemctl stop` there is "status 127", "could not run" or an incident | An abort should end as `interrupted` (exit 128 plus signal) without incident and alert; anything else is a bug, report it with the excerpt |
| "AXIOM: a job failed without an alert" | A silent failure; the text names the command, the log the reason. A job that only did not start because another one runs does not count |
| "run duration: a run has been active for N min" | Comes only when `borg` made no progress for 30 minutes or after 12 hours: `sudo axiom status`, `sudo iostat -dxm 5 3` |
| A long Borg or AIO call runs "without anything happening" | `sudo axiom status` shows a line `progress <name>: running … · borg read … written …`, renewed every 10 minutes, with the time the same call took before. If nothing moves for 30 minutes, the alert "a long call shows no progress" comes; the call is not aborted |

**Backup**

| Symptom | Look at / do |
|---------|--------------|
| "backup:coverage": N paths in no backup target | `sudo axiom backup coverage` names paths and service (or the folder on the data disk); add each path to `services.toml` or the backup targets, or exclude it with `sudo axiom backup coverage --ignore /path "reason"`. An empty anonymous volume of an image (`VOLUME` line) is no finding as long as the volume below it is covered; if it contains a file, data lies where no backup reaches it |
| `standing:…` "stopped for N minutes" | A run holds the services stopped longer than a snapshot takes (a path not on Btrfs, a failed snapshot, or a hang): `axiom log show backup` names the cause |
| "Archive … already exists" | The archive names of one run must be unique; `sudo axiom backup run --dry-run` shows what the run makes |
| Backup, updates and pull "pause", `AXIOM Borg data verification started` in the info room | A full check is running (up to 72 h); `axiom backup check` shows it, the nightly report calls the steps "postponed". Nothing to do; the next night catches up. If it hangs, "borg is taking very long" names the limit |
| `AXIOM backup waits for a foreign process` | A `borg` started by hand holds the repository (the process is in the message); AXIOM waits, reminds after 6 h and alerts after 24 h. End it or let it finish |
| The AIO backup fails with "Did not find borg.config file in the mastercontainer volume" | `borg.config` is AIO's copy of the repository file `config`, under `/mnt/docker-aio-config/data/` in the master container; without it AIO refuses every backup |
| "AIO backup read everything again", the AIO backup took hours for little new data | Borg read all data anew, probably because its cache no longer fitted (for example after renaming the repository directory). Harmless once; if the next backup is long again, look at `docker logs nextcloud-aio-borgbackup` |
| "backup aio-borg: no confirmed AIO backup for N h" although AIO reported success | `axiom aio status` and `docker inspect` of the AIO containers; does AIO's log say "Daily backup successful"? The marker is set only after AXIOM's own confirmation |
| `axiom restore mount`: "wrong fs type, bad option, bad superblock on overlay", `dmesg` is empty | util-linux fails silently with mount options over 256 characters. AXIOM therefore uses short references; with long paths by hand: `sudo env LIBMOUNT_FORCE_MOUNT2=always mount …`, then the reason is in `dmesg` |

**Updates**

| Symptom | Look at / do |
|---------|--------------|
| Nightly report "pull: FAILED (exit status 1)" | The report names project and reason; the other projects are updated all the same. `unauthorized` for a public image is mostly a short problem at Docker Hub (a second try follows after a minute); otherwise the login in `/root/.docker/config.json` expired or the image moved: `sudo docker pull <full name>` shows it. By hand: `sudo axiom updates pull` |
| A Compose project is not updated, its container is days old | `updates` covers all running Compose projects. One that cannot be updated (relative path, missing file, several files) reports "AXIOM container update skipped projects" with the reason; repair the file or add it to `[updates] exclude`. Age: `docker ps --format 'table {{.Names}}\t{{.RunningFor}}\t{{.Image}}'` |
| A crashing new image | AXIOM goes back to the old one: without a health check a container counts as healthy only after 10 s, and one that Docker restarted three times counts as broken. By hand: `axiom updates history` |
| "AXIOM app update failed … unknown format (occ app:update --showonly)" | The message shows the start of the output; `sudo docker exec -u www-data nextcloud-aio-nextcloud php occ app:update --all --showonly` shows it all. Report the text as a fixture |
| `kernel:usb-dropout`: a disk was away and I/O failed meanwhile | Check cable, hub and power supply of the named disk; after it is back, `sudo btrfs scrub status MOUNT` shows whether the mirror was checked without errors. |
| A new AXIOM version causes problems | `sudo axiom self-update --rollback` |
| `self-update` says "No release key" or "does not match … under the release key" | No key or another one in the binary than that of the release: see [Setting up the release key](#setting-up-the-release-key); until then `sudo axiom self-update --build` |
| State format "too new" | The file was written by a newer version; only `self-update`, `diagnose` and `check` still run |

**Offsite copy and Pi**

| Symptom | Look at / do |
|---------|--------------|
| A pull breaks off after a long time (Pi: "Timeout, server … not responding") | Many routers disconnect briefly once a day and cut long transfers. Nothing to do: the next start continues after at most 5 minutes; it is reported once the pulls fail for half an hour. If it happens often: `/var/lib/offsite-pull/evidence` on the Pi, the router's log |
| "Offsite transfer refused: … is missing" or "has too broad permissions" | AXIOM creates missing export directories and releases mounts left over from a killed session by itself; if the message stays, it names the real fault (owner, mode, file instead of directory). By hand: `sudo umount /srv/axiom-offsite-export/<directory>` |
| Nightly report "The Pi runs AXIOM …, update the older one" | Update the older machine; the Pi names its version at every start, so the hint is gone after a few minutes |
| The Pi stays on an old version although the server is newer | `sudo axiom self-update --version V` there shows why; `sudo cat /var/lib/offsite-pull/self-update` shows version, time and tries. From 0.45.0 to 0.47.0 the reason was "backup.targets contains no entries": fixed in the next version, which the Pi fetches by itself |

**Monitor, schedule and configuration**

| Symptom | Look at / do |
|---------|--------------|
| The monitor is silent although something is broken | `axiom monitor status`: is there a `hold`? `axiom monitor release` |
| The monitor reports `script:<name>` | An own script has a bad `# axiom:` line, a name that cannot be used or is gone; the message says which. Gone on purpose: `sudo axiom schedule <name> default` ([rules](configuration.md#own-scripts)) |
| The monitor reports `restarts:<container>` or `oom:<container>` | `docker logs --tail 100 <container>`; out of memory: raise its `mem_limit` or find out what grew. The finding ends by itself once it has been quiet for some hours |
| The monitor reports `offsite:silent` | The Pi has not asked for 12 hours. There: `sudo axiom schedule`, `sudo tail /var/log/axiom/cron.log`, `systemctl status axiom-job-storage-pull.scope`; `sudo axiom storage pull` fetches by hand |
| The monitor reports `ports:open` | Close the port (router, firewall, `ports:` of the stack) or add it to `ports` in `[web]`. "Too old": `cat /var/lib/offsite-pull/last-ports` on the Pi |
| The monitor status says "waiting for the first backup" | A service was added to the backup and no backup has begun since. Nothing to do; if the next one leaves it out, the alert comes |
| Show the maintenance page for a site yourself | `sudo axiom maintenance on NAME` (or `all`, or the host name), later `sudo axiom maintenance off` |
| A changed Compose file shall be loaded | `sudo axiom restart NAME` (one project), `services`, `aio` (with the file of the master container) or `all` |
| The monitor reports `job:<name>` | The job ended with an error the last time (`job-result-<name>` in the state directory); the message names the reason, `axiom history` and the incidents show more; the next success clears it |
| A single error in a container log right after the nightly restart | Usually a service it needs was not up yet. A single error appears in no message; `axiom monitor log-sample` shows it |
| `axiom monitor log-sample` says "cannot read the log" | The message contains Docker's own error text |
| `[[monitor.upstream]]` never reports anything | `axiom monitor run --dry-run` must show `upstream:NAME:image`; if there is only `…:fetch`, the file cannot be fetched |
| A version is reported that is none ("2 is out") | A tag of a sub-project; set `pattern` for the component in `/etc/axiom/versions.d` |
| `No job is started: cannot read …/schedule-state` | Check the system disk (`dmesg`); then move the file away, the next tick starts anew; set pauses again |
| "History archive … database is locked" at the start of a run on a busy disk | Another run held the history. Opening is tried five times; if the warning still comes, that run only lacks its history. |
| The tick does not run | `systemctl status axiom-tick.timer`, `axiom check`, `sudo axiom schedule check` |
| "AXIOM: the configuration is invalid" | `config.toml` or `secrets.toml` cannot be used for 30 minutes; until then nothing runs. `sudo axiom check --config` names the error. The message goes through the last valid channel; an all-clear follows |
| "Network to the outside" is 0 in the views of the last minutes while something is transferred (up to 0.53.0) | The live feed counted in a network of its own; update |
| Error in `schedule.conf` | The tick then uses all defaults; `sudo axiom schedule check` shows the line |
| `config.toml: duplicate key` after adding a value | The key is already in the file, empty (`""`): remove the empty line or fill it in there |

**Data**

| Symptom | Look at / do |
|---------|--------------|
| Nextcloud trash: "Failed to remove item from trashbin", folders get stuck | Files in there do not belong to `www-data`, usually written by something that ran as root; `occ files:scan` does not change that. AXIOM reports it weekly (`health:nextcloud:owner`) with the command. Hand over only those files (`find … ! -user www-data -exec chown -h www-data:www-data {} +`), no `chown -R` over everything: that gives every file a new ctime and Borg reads everything again |
| Real secrets in a recorded test fixture | Change the values at the service at once (removing them from the repository is not enough), then redact the fixture. `tests/fixtures_no_secrets.rs` makes `make check` fail in that case |

## Major version jumps

`axiom versions notes` shows checklists for Debian, Nextcloud and other services (source: [major-upgrades.md](major-upgrades.md)). The nightly message points out major jumps of Nextcloud and jumps of any software in `/etc/axiom/versions.d` that were installed since the last night (with `notify = "major"` only major, otherwise also minor); that is a hint, not an alert.
