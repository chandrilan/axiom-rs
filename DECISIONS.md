# Decisions

The decisions in force and their reasons, by topic. Replaced and withdrawn decisions are in the Git history; rejected proposals are in `docs/proposals.md`. The number in brackets is the proposal (V-…).

## Code and build

- **Toolchain:** pinned to Rust 1.97.0, edition 2024, `unsafe` forbidden, Clippy `pedantic` with `-D warnings`. Reproducible builds and strict checks without effort.
- **Misuse becomes a compile error:** changing functions demand a proof as a type (`MaintenanceLock`, for AIO `Held`: maintenance lock plus exclusive `aio-borg`).
- **One command table (V-090):** `COMMANDS` in `src/cli/help.rs` is the only source for name, role, overview and `help`. The dispatch stays a handwritten `match`, because the arguments have different types; a test keeps the two together.
- **One list of files (V-044):** `registry::ITEMS` is the only description of all state files; a test searches the source for file names that are missing there.
- **Same way for every role:** server and Pi use the same commands, configuration, status and message paths. A special path for one role needs a reason.
- **Public repository (V-290 to V-292):** no personal values in the code, licence AGPL-3.0-or-later (passed-on versions stay free, also those that others only reach over the network; operator 2026-12-25, until 0.17.0 GPL-3.0-or-later). `tests/fixtures_no_secrets.rs` checks recordings of real machines; the workflow `secrets` runs `gitleaks` over the whole history at every push, also for documentation (V-291). GitHub's own secret scanning with push protection and Dependabot's security updates are on (operator 2026-12-25).
- **Pinned, and renewed by Dependabot (V-371):** the signature proves only that the workflow signed a file, so what builds it is fixed: actions by commit, the compiler from PyPI by hash. A pin gets old, therefore Dependabot proposes newer versions once a month (security updates at once); nothing changes without somebody looking.
- **Scenarios after every change (V-382):** minutes cost nothing for the public repository. Further extensions (other Debian versions, more machines) are proposals of their own when there is a reason.
- **Scenarios before the signature (V-373):** they take 24 minutes, so `scripts/real-tests-needed.sh` accepts an earlier run on `main` if nothing but the cockpit, the test files and the version number changed since.
- **A release on an own machine (V-376):** chosen by hand per release, for the time without Actions minutes. The signing key is then on that machine for the moment of the signature, in a file only its user can read, removed in any case (operator 2026-12-24). Never the scenarios: they change the whole machine. A public repository has no own runner: a pull request of a stranger could run code on it.
- **A new service waits for its first backup (V-370):** the monitor remembers per archive name when it first saw it, so editing the file does not postpone the alert.
- **Databases by their counters (V-366):** one `docker exec` per database and minute reads the number the database keeps anyway. Single queries would need a log of every statement, which costs much and holds contents.
- **Unused things are only named (V-356):** the page shows the command, AXIOM removes nothing: a volume without a container can belong to a service that was only taken down.
- **Usable elsewhere, without extra special cases (V-302, V-303):** one message channel out of Matrix, mail and ntfy must be complete; the mount points are settings, read once at the start in `Paths`, so that all parts of a run see the same ones. A backup disk that is not mounted always stops the backup: it must never fill the system disk.

## Dependencies

| Crate | Purpose |
|-------|---------|
| `serde`, `serde_json` | marker, history values, Matrix payload, JSON of the tools; `preserve_order` keeps event fields in the order they were written |
| `toml` | configuration, marker |
| `rusqlite` (`bundled`) | history |
| `ureq`, `rustls` (provider `ring`) | HTTP. `ring` instead of `aws-lc`: fewer build tools, easy static builds for aarch64 and musl |
| `ring` | Ed25519 signature of the releases; already in the tree through `rustls`, so no second crypto library |
| `sha2` | SHA-256 of the release file, computed before it is written to disk |
| `jiff` | time zones, daylight saving time, schedule slots |
| `rustix` | signal to a process group, `umask`, `dup`, terminal (safe instead of `libc`) |
| `signal-hook` | catch HUP, INT and TERM without `unsafe` |
| `regex` | kernel log rules and the operator's patterns |
| `flate2` (`rust_backend`) | gzip for the log rotation, no C code |
| `insta`, `tempfile`, `proptest` | tests only |

`cargo deny` additionally allows the licence `CDLA-Permissive-2.0` (Mozilla root certificates in `webpki-roots`: data, not code).

## Configuration

- **Files:** `config.toml` and `secrets.toml` with real types (V-002); the schema is in the code, so the compiler checks types and mandatory fields. An empty string counts as "not set". Lists are tables in `config.toml` (V-026); `schedule.conf` and `timeshift-excludes.list` stay files of their own, because they are not lists of values.
- **Services (V-134):** `services.toml` is the only definition of a service; backup targets, start order and expected archives follow from it.
- **Roles (V-078):** `ROLES` is mandatory and has no default. The schedule reads the roles tolerantly: with a broken file all roles count, so that never less runs than necessary.
- **Nextcloud AIO is optional (V-298):** `AIO_ENABLED = false` is an explicit switch, default on. AXIOM does not guess from a missing container, because a missing master container on a server with AIO is an error. Off is a state of its own (`State::Off`), not a special case per caller. The offsite manifest then says `aio=off`; with AIO on it is unchanged, so older versions on the Pi keep reading it.


## Processes, locks and state

- **Child processes** get their own process group; on timeout SIGTERM goes to the group, later SIGKILL, so that children of `borg` or `docker` do not go on. Output is limited to 16 MiB per stream. `DOCKER_*`, `COMPOSE_*` and `BORG_*` of the caller are removed; proxy variables stay.
- **Signals:** only the first one is noted; the process runner stops the running tool first and returns 128 + signal. Nightly steps get 1800 s to finish.
- **Run marker with three states (V-207):** `active-run` knows `running`, `needs-recovery` and `done`; how a run ended is in `cause` and `exit_status`. The marker is the source of truth, not the history.
- **Storage:** SQLite only for the history; all other state stays in files. A pragmatic choice, not a ban for the future.
- **Format number (V-030):** a state newer than known is refused before every command; only `self-update`, `diagnose` and `check` still run. Within a major version changes are additive.
- **`diagnose`: redact first, then shorten,** so that a cut never leaves half a secret. Configuration values never appear, only key and type.

## Schedule

- **Own tick instead of a systemd timer per job:** AXIOM decides about catching up, deferral and daylight saving time. Jobs run in a `systemd-run --scope` (V-046): a scope runs the program itself, so the inherited job lock stays open; a transient service would not get the file descriptor. `TICK_SYSTEMD_SCOPE = false` switches it off.
- **Busy is no failure (V-310):** a start that finds its lock held ends with 75, for a job of the tick with 0 and without a result: the run that holds the lock does the work. A lock that cannot be taken at all stays a failure.
- **Invalid configuration is no failed job (V-315 to V-317):** a job that met one is started again once the file is valid, but only within its catch-up window, so that no night runs at noon; a slot lost that way is reported. An invalid file that lasts 30 minutes is reported through the last valid message channel, which is therefore kept in the state directory (`last-channel`, 0600, as secret as `secrets.toml`).
- **Repeated hour (V-074):** the second pass carries the suffix `#2` in the slot text, so that `every 1h` runs in both; daily and weekly jobs compare only the local time and run once.
- **What stays in AXIOM (V-307 to V-309):** backup, updates, reboot, recovery, offsite and monitoring, which depend on each other, and what needs careful parsing or redaction (`versions`, `diagnose`). DynDNS, the GitHub mirror and the tool review have left: a small script does each of them, and the script runner gives it alert, all-clear, time limit and deferral.
- **Own scripts instead of built-in special cases (V-268, V-304):** every `*.sh` and `*.py` in the script folders is a job; its defaults stand in its `# axiom:` header, so script and schedule cannot drift apart, and only what the operator changes is in `schedule.conf`. A script with a time is on without a further step (operator 2026-12-22): whoever can write into the folder is root anyway. `exclusive` holds the maintenance lock, `alert-after` sets the number of failures before the alert.

## Backup

- **One archive per service (V-106, V-123):** services that need each other stop, are saved and start together; the downtime is the length of their `borg create`.
- **One repository for AXIOM and AIO:** Borg deduplicates within a repository, not between them. A backup state is kept or deleted as a unit (V-141); AIO's own cleaning is off with `BORG_APPEND_ONLY` (V-142). Price: a damaged repository affects everything; `borg check` and the offsite copy protect against that.
- **Failure isolation (V-149):** a failed archive does not stop the other groups. Exception: if the repository no longer answers, the backup ends at once. After any critical error there is no prune, no compact and no success marker.
- **Full disk (V-062):** the emergency prune comes before the new archive; if the disk stays full, there is no archive.
- **Restore sample (V-063):** one file, drawn evenly from the whole archive; the day is the seed, so the same day gives the same file. The check waits for AIO before it takes the repository lock.
- **`restore mount` (V-225):** one `borg mount` of the repository, above it one overlay per day made of short references. Rejected: a tree of symbolic links (`cp -a` then copies links) and `borg mount -o versions` (every file becomes a directory).

## Updates

- **Two stages (V-080):** the pull is a step before the backup, the restart comes after it. The bridge is `image-pending.tsv`; without it nothing restarts.
- **All running Compose projects (V-215):** the list comes from what runs (container labels), not from the configuration, so that a new project cannot be forgotten. `[updates] exclude` is the only exclusion. Projects that AXIOM does not manage are never stopped, and only their running services are updated. The master project of AIO is never touched. A project that cannot be updated is reported loudly.
- **Rollback:** if a container or endpoint fails, the old image becomes the reference again. Data is never rolled back automatically. A group without a confirmed archive starts with the old image (V-212), and a night without a confirmed backup puts all containers back (V-147).
- **AXIOM's own AIO backup (V-411), off until a test restore:** AXIOM writes `<stamp>-nextcloud-aio` itself, in AIO's layout, so that AIO's interface restores it. Stop, snapshot, update at once, then Borg: one short downtime. It drives only the switches of `/daily-backup.sh` (`STOP_CONTAINERS`, `START_CONTAINERS`, `AUTOMATIC_UPDATES`), no internal interface. Images are fetched before the stop, except the database's, which AIO keeps back after an unclean stop. No clean stop means no archive and no update (the newer images are already there, so a plain start may use them). Price: AXIOM follows AIO's volumes and excludes; a weekly workflow compares them with upstream, beside the release gate.
- **AIO's snapshot waits for its archive (V-450):** it is taken into `.axiom-kept`, which no sweep touches, and recorded at once, so a failure of Borg, a crash or a power cut leaves it. After an unclean stop a crash-consistent one is taken before the start. Released by the next confirmed or made archive; at most the first and the newest set stay. Btrfs only: a copy on the backup disk would be overwritten and costs space. Restore by hand, not through AIO.
- **AIO in one pass (V-181):** the daily backup calls `/daily-backup.sh` once with backup and updates. AIO does not verify the backup before its update; AXIOM confirms it afterwards and alerts. Rejected: driving AIO's PHP entry points directly, because that is an internal interface.
- **`self-update` (V-193, V-024):** installs only a release with a valid Ed25519 signature; without a built-in key it installs none (`--build` stays possible). The old binary becomes `axiom.prev` by hard link, the new one replaces the target by `rename`; before that a self-test must pass. The signing key is a secret of the protected GitHub environment `release`.

## Offsite copy

- **The Pi counts the failures (V-188),** because only it notices an unreachable server. A pull ends at the first error, the next start continues; a scheduled, failed pull ends with 0, so that nothing else alerts before the pulls fail for half an hour (V-360: by time, so the interval can change; an answer of the server with nothing new to fetch ends the count). `OFFSITE_PULL_OVERDUE_SECONDS` is the server's net in case the Pi fails completely.
- **The Pi connects by itself,** there is no access from the server to the Pi and no permanent SSH session (V-125).
- **The nightly report waits for the copy (V-189):** 10 minutes, because the Pi asks every 5. Monitor, arriving result and next nightly run all look after a waiting report, so that it does not get lost. Failed nights and restarts never wait.
- **No message about a due restart of the Pi (V-263):** the backup disk may have to be switched on by hand. Price: kernel updates there work only after the next restart; `axiom status` shows it.

## Messages and monitor

- **Own system snapshots on a Btrfs root (V-397, instead of the Btrfs mode of Timeshift, V-383):** `/` as `@` decides, with no switch. The snapshots lie beside `@`, so that they stay when it is replaced. Going back turns back the system only, never data (operator 2026-12-26): what is data is copied with `--reflink` from the current `@` into the new one and nested subvolumes move over. Three are kept. Without Btrfs on `/` Timeshift stays as it was, until V-389.

- **Rejoin (V-379):** after a failed step the services start again. Mounting is tried for two minutes, through the systemd mount unit so that only one mount happens at a time (V-439), and then with `-o degraded`: the mirror exists so that one disk keeps the services running (operator 2026-12-25). `degraded` is not in `/etc/fstab`, so that a slow disk is waited for first; `axiom-mount.service` does the same at boot before Docker. Only if even that fails, the services stay stopped, because they would write into the empty folder below; the run marker stays, and the boot recovery takes over once the mount is there.
- **Idea kept, not built: rejoin without unmount (operator 2026-12-25).** Look here if dropped devices become a real problem (first: UAS, cable, enclosure, power). Btrfs refuses a returned disk under a new name while mounted (`device_list_add`, -EEXIST). A `dm-linear` mapping (offset 0 over the existing device, no data changed, removable again) below each member, set up beforehand, avoids that: when the disk is back, `dmsetup suspend --noflush NAME`, `dmsetup load NAME --table "0 SECTORS linear NEW-DEVICE 0"`, `dmsetup resume NAME`, then `btrfs scrub`. Tested in QEMU (kernel 6.8, USB disk unplugged cleanly): a writer kept running, the returned disk alone then held the right data, except a `chattr +C` file (V-391). Trap: a general `btrfs device scan` takes the raw disks; mounting with `device=` for every mapping worked in three of three tries. Untested: a real boot (own unit needed, also with a disk missing), a flaky disk. Smaller alternative without a layer: `storage rejoin` stops only what uses the file system. **Compared again 2026-12-26** (same kind of VM, raid1 of two USB disks, one unplugged while a writer ran and plugged in again; three runs each; "right" means the returned disk alone, mounted degraded, held every file):
  - `btrfs device scan` and `remount` while mounted: refused ("File exists"), the file system keeps one copy (one run).
  - `dm-linear` repointed, then scrub: files with checksum right, the `chattr +C` file wrong in 3 of 3.
  - unmount, mount, scrub, balance (V-379): the same, `+C` wrong in 3 of 3.
  - `dm-multipath` with one path per disk (V-395; one run per case, 2026-12-26): back within the queue time, nothing was missed and the `+C` file was right; away for longer, scrub repaired everything except the `+C` file; mounted `degraded` before the disk came back, it was not taken up (remount or `replace` needed). Chosen by the operator 2026-12-26 over ZFS: in the kernel, everything AXIOM does with Btrfs stays, and the layer can be taken out again without touching the data.
  - `dm-multipath` at boot (V-395, 2026-12-26, the long run of `disk tests`: 4 of 8 machines): `multipath -u` runs before udev knows `ID_SERIAL` of a USB disk, and `axiom storage mount` scanned and mounted while the mappings did not exist yet; both took the raw disks. Fixed with a udev rule in the manual (`usb_id` before the rules of multipath) and by letting systemd mount first. Scenario `slow-usb` shows it every time.
  - Long runs of `disk tests` after that fix (V-395, 2026-12-26/27): a mapping without a disk counted as returned (fixed). Files missing in `cut-dropped` were the writer of the test removing old files before its list was stored (fixed). Three boots of about 6000 ended in a panic of `run-init` in Debian's initramfs, before the system. Left: in `both-long` 8 of about 2400 runs lost the file whose fsync ran while the second disk was pulled, because the superblock of the first had not reached its disk (V-464, btrfs, the check stays).
  - `wipefs -a` and `btrfs replace` while mounted: everything right. `replace -f` without `wipefs` is refused ("is mounted"). V-393, rejected 2026-12-26: over `dm-multipath` (one run each) a power cut or a dropout of the old disk during the copy ended well, but the new disk away longer than the queue time turned the file system read only until a restart; `dm-multipath` covers a returned disk without a copy.
  - `wipefs -a`, `btrfs device add` and `device remove`: everything right; no better than replace and the device id changes.
  - `mdadm` mirror with write bitmap under a single Btrfs, `--re-add`: everything right, without unmount and only changed regions copied, but Btrfs can then only detect a bad block, not repair it from the other disk.
  - Not tested: real USB hardware, a flaky connection, power loss, a newer kernel.

- **Snapshot for the backup (V-096):** Borg reads the snapshots bound over the original paths in a private mount namespace (`unshare`, util-linux, no new dependency), so the paths in the archives do not change. A group stays stopped while Borg reads if a path of it is not on Btrfs, a snapshot fails or an update was pulled for it (V-212: no new image before its archive). The copy with `rsync` for a system disk without Btrfs and the switch `BACKUP_SNAPSHOT` are gone (V-389). The system disk is an archive of its own (`system-disk`), made before any service stops; the archives per service stay, because retention, manifest, monitor and restore rest on them.
- **Restore of the system (V-398, 2026-12-26):** `axiom restore system` runs on a live system without a configuration. What it needs is a record written before the system archive (`/var/lib/axiom/system-layout.json`: partition table, file system UUIDs, subvolumes, swap files, the other entries of `fstab`), so the new disk gets the old UUIDs and `fstab` stays right. Only a root on `@`, as only there is a system archive. Only the named system disk is partitioned (operator: data disks are set up by hand); a backup target with content on a data disk is left alone, so the same command serves a dead system disk and a total loss. The system is extracted from Borg and not rebuilt from a fresh Debian (operator: way (a)). AXIOM's timers are disabled in the restored system until the operator has looked. Nested subvolumes are made after the extraction, because `borg extract` replaces an empty folder. Tested with `scripts/restore-tests.py` in virtual machines (workflow `restore tests`), not on hardware.
- **Second copy of the system (V-421, 2026-12-26):** after a successful `backup run`, with the services back, own snapshots of the system (not those of the backup, which are gone by then) go with `btrfs send` to `.axiom-system` on `DATA_MOUNT`; the last snapshot stays on the system disk as the base of the next difference and holds up to one night of changes. What the system archive leaves out is emptied before. A failure is a warning, the backup stands. No switch: without Btrfs on `/` or on the data disk nothing happens.
- **Two faults of the snapshot backup on a Btrfs root (2026-12-26, found by that test):** with `/root` as a target the snapshot lay read-only over Borg's cache and `create` failed; the live cache and configuration of Borg are now bound back on top. A subvolume with an active swap file made the system snapshot fail; it is left out.
- **Btrfs is found, not configured (V-378):** every mounted Btrfs is watched, whether it is the data disk or the system disk, so nothing waits for a migration. Missing members and profiles are read from `/sys/fs/btrfs`, the counters from `btrfs device stats`. This replaces the daily reading of the Pi.

- **An alert is the exception (V-157, V-233 to V-236):** only if data is at risk, a service is down or somebody must act. `Level::Alert` carries a reason (`Why`) that the compiler demands; `ActionNeeded` demands the command. What repairs itself is a line in the nightly report and becomes an alert only when it repeats.
- **Repetition:** data and services daily, needed action weekly. Reminders of the monitor only for data at risk.
- **One night, one message:** collected alerts are in `night-alerts` in the state directory, so that a crash does not lose them. At once come only a service that does not start and what cannot wait. Price: a failed backup is reported at the end of the night.
- **A relapse within 6 h is the same problem (V-226).** Price: if something fails again shortly after a repair, there is no second message.
- **"Reported" is set only after delivery (V-116).** `Recorder::raise` is the one way: evidence, incident, message.
- **Health in the monitor (V-133):** `health run` evaluates, the monitor reports and gives the all-clear.
- **Log check (V-034, V-288):** off until `[monitor] log_containers` names containers. `FATAL`, `CRITICAL` and an error that comes five times a day report at once, a single error is reported nowhere (V-319), warnings never. `axiom monitor log-sample` shows what the logs contain, so that `log_ignore` is based on facts.
- **No rules per check (V-269):** `[[monitor.check]]` was removed, nobody used it.

## Web cockpit

- **Files instead of a web server (V-324):** a root job writes a snapshot, the proxy serves it. So nothing with root rights can be reached from the network. Price: the data is up to a minute old. The snapshot is built from named fields, never from raw files; the page loads nothing from elsewhere and puts data into the page only as text.
- **A second lock of our own (V-328),** because the session of the login may last for months and cannot be shorter for one page. The service runs as a user of its own without network; systemd gives it the socket as standard input, so that no `unsafe` is needed. A session ends after a fixed time, also when it is used. The key of a passkey comes in the form browsers offer (SPKI), so no CBOR parser is needed; ES256, and RS256 for computers whose TPM knows nothing else (V-331).
- **The page is the only place with two languages (V-329).** The English text in the code is the key, `assets/web/lang.js` holds the German one; a missing translation shows English.
- **What runs at a time is a job of `axiom schedule`; what must always answer is a systemd service (V-332).** So the cockpit is the job `web` and only the second lock has units. The job runs without a scope of its own, which would fill the journal every minute.
- **Home is a network, not "private address" (V-334):** devices at home use public IPv6 addresses, containers private ones.
- **The map follows from the networks of Docker,** not from a list that gets old. A database in the network of its user is recognized by its image.
- **Nothing in `web.db` is deleted (V-336, operator 2026-12-23),** also single requests with their address. Days and hours are summed up in tables of their own, so that the long view stays fast. The form of the database only gets additions. What follows a `?` and what looks like a token in a path is dropped before storing. Requests blocked by the firewall never reach the proxy and are missing.
- **Packed days instead of thinned out ones (V-352):** with differences, lists of texts and deflate a year of full detail takes less than thinned out rows would, so nothing has to be merged into weeks. Sums per five minutes go with the rows, because the packed requests give them again. No new dependency (`flate2` was there).
- **Addresses of strangers are shortened after 90 days (V-350, operator 2026-12-23):** to /24, and /32 for IPv6, because a longer part there names a household. Country and provider can still be found from that, so no place has to be stored. Own devices keep theirs. Older copies in the backup keep whole addresses until they are pruned.
- **Old access logs by file, not by line (V-351):** a rotated file was read either as a whole while it was live, or never. So its lines are looked up in `web.db` (time, network, status, bytes; not what the program judged, which changes with versions), and only a file most of whose lines are missing is read. Identical requests within a file stay. Where a request came from is judged by the networks of today, because those of then are not known.
- **The login on the map comes from `caddy adapt` (V-353),** not from requests that were sent to it: those show only what somebody without a session asked for. The configuration may hold secrets; only names of containers are kept.
- **Forecast of the disks (V-445):** a line fitted over up to a year since the last cleanup, and the last 30 days where they end sooner. The alert uses the sooner end, so a calm history hides no surge.
- **Who owns a shared folder (V-446, V-447):** on the data disk a folder that several services use and that carries none of their names is a row of its own. Names beside main folders only on the system disk (not `/home`, `/root`), in shared folders and at the top of the backup disk, from 50 MB on.
- **The look of 2.0 (V-441, V-442):** a new dress, not a new house: pages, names and places stay, so that nobody has to learn them again (operator 2026-12-26). On a narrow screen the map is long and the page scrolls through it, rather than hiding names.
- **WebGL by hand instead of a library (V-340):** about 300 lines, so nothing foreign gets into the page. The labels stay buttons of the page (keyboard, screen reader). Where only software could draw the scene, or a device cannot follow, the flat map appears by itself.
- **Countries from the registries' lists (V-340):** the whole list is fetched, so nobody learns which address was looked up. Shapes: Natural Earth, public domain (`world.json`).
- **Connections to the outside from the kernel's table (V-340),** `/proc/net/nf_conntrack`; where the kernel does not offer it, the open TCP connections of each container (`/proc/PID/net/tcp`) stand in, and the page says so. Only service, kind, country and number are kept, no address.
- **Live in two halves (V-343, V-354):** the root service `axiom-feed` only writes files to `/run/axiom` and takes no connection; the second lock, without rights and network, reads them and answers. So nothing a browser sends reaches a process of root. It is no third service, because the second lock already knows who is unlocked, and the Caddyfile needs no change.
- **Seconds per container (V-401):** the feed reads the cgroup files of the containers that the job `web` names each minute, appends them to the same CSV line (`name=cpu;mem;swap;io;net;psi`) and holds the last hour in memory. The page gets that hour from the second lock out of a file in RAM, not as a file of the page: rewriting it every minute would have been about 1 GB of writes a day. Without the second lock there is no feed; the short ranges then show the values of each minute.
- **Host in the split (V-403):** the band is the server minus all containers, so it also holds what belongs to no program (kernel). Its programs are those whose cgroup is none of a running container (`h.` beside `p.`); by the cgroup and not by the name, because the same name runs on both sides. Disk and network have no such band: containers and server are counted in different places there.
- **Live logs (V-384):** the only thing a browser can make root do is to show the last 300 lines of a container. The second lock leaves an empty file named like the container in its runtime folder; the feed takes the name only (checked: never a path or an option), runs `docker logs` while the wish is renewed and removes the lines afterwards. No socket to root, no new right for the second lock. The lines are not redacted: they are the operator's own logs, seen only behind both locks.
- **The search reads packed files, not `web.db` (V-343):** one file per day in `web-search/`, about 0.1 MB, so the second lock never opens the database. A day whose addresses were shortened gets another file name; the file with the whole addresses goes away.
- **The output of a job goes to memory only (V-354),** `/run/axiom/output/<job>`, one file per job, through the redactor of the log. Nothing is passed on before the secrets are known.
- **The end of a run is estimated from usual times (V-354):** Borg does not say how much is left. For the fetch by the Pi the size of the files changed since the last fetch stands for the total.
- **Time away as two events (V-345),** `svc` with `stop` and `start`, joined when they are read: a restart of the machine may lie between them, and another process then starts the services. A stop without an end is not shown.
- **The second copy is as old as the backup in it (V-345),** not as its fetch: it holds what was in the repository when the last complete session began (`started_at` in `last-offsite-pull`).
- **Time of a restore (V-345):** compressed size of the newest archives, divided by the rate of the last full check (size of the repository by its duration), which also reads and unpacks everything. Before the first full check 100 MB/s are assumed, and the page says so.
- **Databases are asked inside their container (V-342):** `docker exec` with a fixed script that uses the name and password the container has in its environment. So AXIOM needs no access of its own, and no secret stands on a command line or in an output. PostgreSQL is asked in a read-only session. An error becomes one of three words, because its text may hold anything.
- **Open ports are looked at from the Pi (V-346),** the only machine outside. The server names the ports it listens on when it tells the Pi its state; the Pi answers with a request of its own (`axiom-ports`), not with the result of the pull: the nightly report waits for that, and the slow check would hold it up. Slow, because a fast scan makes CrowdSec block the Pi, and with it the second copy.
- **The second lock reports changes through the journal (V-346):** it has no right to write anywhere else. The job `web`, as root, reads only lines of its unit and puts them into the history as `web`.
- **The space is measured by a walk of its own (V-341),** not with `du`: one pass per disk gives every folder that belongs to a service and the rest, files with several names once. Below the main folder of a service nothing is named or kept (V-359): names of users and albums stand there. It is a job of its own (`web-space`), because it takes minutes and the cockpit is written every minute; it reads only when the disks are idle (`ionice -c 3`).
- **Who owns a folder (V-341):** whoever writes to it (a mount that is not read-only, or `paths` of the service), else the project whose Compose file lies above it, else whoever reads it. Two writers share it, and a shared folder counts for none of them alone. Common folders such as `/opt` or a whole disk belong to nobody.
- **Without an answer of Docker no measurement is kept (V-341):** half a sum would look like a loss and the next night like a jump.
- **Load per service from the cgroup (V-341),** `io.stat` of version 2, and the disk as a whole from `/proc/diskstats`; the difference is the system. What the kernel answers from the memory is no load.
- **Causes come from `services.toml` (V-347):** `needs`, the paths of a service and the name of the reverse proxy say which failure explains which others; nothing is configured for it. Two checks that would explain each other both report. A consequence never goes unsaid: if it still fails 15 minutes after its cause is over, it gets a message of its own.
- **What followed an update is only a coincidence in time (V-347):** the page names what failed within 24 hours after it and marks the same service, but claims no cause.
- **A container fell over (V-344)** when Docker counts one more restart of its own or the kernel one more `oom_kill` in its cgroup, seen once a minute. An update makes the container anew and a stop is no restart, so neither counts.
- **Open packages from `apt-get -s dist-upgrade` (V-344),** with the parser of the updates, only when the lists or the installed packages changed. Nothing is fetched and no lock is taken; the lists are as old as the last night.
- **Power from the RAPL counter (V-344),** only of the processor (`package`, on some boards `psys` for the whole board). The page says what is missing instead of guessing the rest.
- **Answer times in classes:** twelve counters per five minutes instead of every value; the shown times are interpolated.
- **A database of its own (`web.db`),** so that a problem with it never touches the history. The backup gets a copy made by SQLite (`web.db.copy`, `history.db.copy`), because a file that changes while Borg reads it may be unusable.
- **Two fonts in the program** (Familjen Grotesk, Instrument Sans; SIL Open Font License, `assets/web/FONTS-LICENSE.txt`), 50 KB, so that the page needs no foreign server.
- **Not built (operator 2026-12-26, V-388):** logos of the services, slow queries, hiding versions, single devices at home, the Borg disk per series.

## Reading other programs (V-027)

- **JSON where the tool offers it** (`smartctl`, `lsblk`, `borg`, `docker ps`, `ip`, `journalctl`, `systemctl --failed`, `btrfs device stats`), each with a real recording as fixture. An unknown format is a loud error.
- **Text on purpose:** single values (`findmnt -no`, `systemctl is-active`), tools without JSON (`df -P`, `needrestart -b`, `apt-get -s`, `timeshift --list`, `mdadm`, `dmesg`, parts of `btrfs`), and `docker inspect --format`, because the full JSON contains the environment of the containers and so secrets.
- **NVMe without a real recording (V-057):** the test uses the structure that `smartctl` documents. A missing field is an unknown format, not a healthy disk.
- **SMART exit 32** (a value was once over its threshold) is not an error. A USB bridge without a table gets a second call with `-d sat`.
- **`--version` prints one line** outside a terminal, because `self-update` and scripts read it.

## Tests that block a release, and tests that do not

- **Before a release (V-404, V-410):** the update from the last release and the jobs of the Pi on ARM run beside the scenarios, so a release takes no longer. The disk tests are not waited for (operator 2026-12-26).
- **Weekly (V-405, V-406):** faults at every program call and many random inputs block nothing; a red run becomes a proposal.
- **Back after an update (V-409):** only if the old version passed the same checks and can still read the state.
- **Renames in the history are migrated, not repaired when shown (V-449, operator 2026-12-27):** whoever changes how a disk, container or job is named there adds a step in `src/history/migrate.rs` with a test that starts from both names. The steps leave the schema version alone, so that a rollback still works.
