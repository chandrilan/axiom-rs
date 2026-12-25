<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/axiom-lockup-dark.svg">
    <img src="assets/logo/axiom-lockup-light.svg" alt="AXIOM" height="80">
  </picture>
</p>

<p align="center">
  <b>Automated eXecution of Infrastructure Operations &amp; Maintenance</b><br>
  Maintenance for a home server and its off-site Raspberry Pi that you no longer have to babysit:<br>
  back up, update, reboot, monitor, and then one calm, readable message.
</p>

<p align="center">
  💾 backup before every update · ⏪ automatic rollback of failed container updates<br>
  🏝️ second copy at another site, pulled by the Pi · ✅ backups verified by sample restores<br>
  🩹 self-recovery after a reboot or an aborted run · 🔔 one summary instead of many alerts
</p>

<p align="center">
  🦀 Rust · 📦 one binary for x86_64 and aarch64 · ⚡ no interpreter, no runtime
</p>

---

## 🌅 What you get in the morning

Example with invented data:

~~~text
AXIOM nightly run · 2 container update(s)

Containers · 2 of 9 updated
■ immich · ghcr.io/immich-app/immich-server:release
■ vaultwarden · vaultwarden/server:alpine
0 failed · 2 old images kept
apt: 2 packages (curl, openssl)

Backup: 412.80 GB (1.24 GB new) · 4 min 12 s
Offsite: 1.26 GB new · 14m 10s · 17 snapshots · disk 40% used
Steps: backup 4 min 12 s · updates 5 min 20 s · reboot 3 s
myserver · 2026-11-02 03:10 · took 9 min 41 s
~~~

In Matrix the same message has colours and bold text.

## 🧭 What it is about

A home server with Docker needs constant care: backups must exist and be restorable, updates should arrive without outages, and faults must not go unnoticed. AXIOM does this automatically and reports the result in one message.

## 🛠️ What AXIOM does

| Area | Description |
|------|-------------|
| 🌙 **Nightly run** | At 03:00: backup, Timeshift, updates, Nextcloud apps, reboot decision and one report in the morning |
| 📦 **Backup** | Borg backups per service (stopped meanwhile, then started in order), the Nextcloud AIO daily backup, repository checks with sample restores |
| ♻️ **Restore** | `axiom restore` puts single files or folders from an archive into a new folder; existing files stay untouched |
| 🏝️ **Off-site Pi** | Second copy at another site, pulled over SSH, with scrubs and disk monitoring |
| ⬆️ **Updates** | apt by policy; containers in two stages (pull before the backup, restart after it, rollback on failure); reboots only when needed and safe |
| ⏱️ **Scheduling** | Own scheduler with catch-up windows, pauses and deferral; one systemd timer starts it every minute |
| 📊 **Monitoring** | Services, containers, endpoints, systemd failures every ten minutes; SMART, RAID, kernel log; alerts only for new or worse incidents |
| 🩹 **Recovery** | After every boot or aborted run, brings back Docker, mounts, AIO and services |
| 🔔 **Messages** | Matrix, mail or ntfy, and a file if nothing works; secrets are removed from every message |
| 🕸️ **Web cockpit** | Optional page behind your own proxy and login: a live map of all services, traffic from the Caddy logs, nights to replay, storage forecast |
| 🗄️ **History** | Events and measurements in SQLite with a storage forecast |

## 🧩 Roles

- 🖥️ **`service-node`**: the server. Runs the nightly maintenance, monitors itself and holds the Borg repository.
- 🥧 **`storage-node`**: the Raspberry Pi off site. Pulls the backups over SSH, checks the disks and scrubs. It never reboots on its own.

A machine can have both.

## 📏 Requirements and limits

> [!NOTE]
> **A private hobby project, without support.** It is published as it is, for reading, learning and copying. Nobody promises answers, fixes, new features or compatible updates. Issues are welcome, but may stay unanswered. Use it at your own risk.

AXIOM was built for **one** installation and is not generalized for arbitrary servers.

| Area | State |
|------|-------|
| System | Debian-like with apt and systemd, x86_64 or aarch64, root |
| Services | Docker Compose; backup with Borg |
| Nextcloud | AIO is supported and expected; without Nextcloud set `AIO_ENABLED = false` |
| Disks | a separate, mounted backup disk; a data disk is optional |
| Messages | at least one of Matrix, mail and ntfy |
| Off site | Raspberry Pi with a Btrfs disk that pulls over SSH |
| Snapshots | Timeshift (optional) |
| Updating AXIOM | `self-update` accepts only signed releases of this repository; [forks](docs/installation.md#forks) need their own key |
| Language | program output and documentation are English |

## 🚀 Quick start

On the server, as root:

~~~sh
install -m 0755 axiom-x86_64 /usr/local/bin/axiom   # release binary, see docs/installation.md

axiom setup --role service-node   # or storage-node (Pi): directories, configuration, systemd units
$EDITOR /etc/axiom/config.toml /etc/axiom/secrets.toml   # to copy: docs/configuration.md, "Smallest configuration"
axiom check                       # check installation and configuration
axiom setup --enable-timers       # start scheduler and monitor
axiom status
~~~

## 📟 Daily use

~~~sh
axiom status                # boot state, runs, backups, incidents, AIO, services and schedules
axiom history show --days 1 # events of the last 24 hours
axiom nightly --dry-run     # what the nightly run would do
sudo axiom schedule              # job schedules
axiom help                  # commands by category
axiom help backup           # details of one command
~~~

`--dry-run` shows the plan without changing anything for `backup run`, `updates run`, `reboot run [--test]`, `boot recover`, `apps update [--now]`, `aio backup`, `nightly`, `setup`, `storage pull|scrub` and `monitor run`. Start and stop by hand: `sudo axiom start|stop aio|services|all`.

## 📚 Documentation

| Document | Content |
|----------|---------|
| [docs/installation.md](docs/installation.md) | installation, updates, rollback, forks |
| [docs/configuration.md](docs/configuration.md) | configuration, lists and schedule |
| [docs/operations.md](docs/operations.md) | operations manual: nightly run, messages, troubleshooting, Pi |
| [ARCHITECTURE.md](ARCHITECTURE.md) | code structure |
| [DECISIONS.md](DECISIONS.md) | decisions in force and their reasons |
| [CHANGELOG.md](CHANGELOG.md) | changes per version |
| [docs/major-upgrades.md](docs/major-upgrades.md) | checklists for major upgrades |
| [docs/proposals.md](docs/proposals.md) | open proposals |

## 🧪 Development

~~~sh
make hooks     # once: install the pre-push hook
make check     # fmt, scripts of the cockpit, clippy, nextest and cargo deny
make page      # every page of the cockpit in a headless Chrome
~~~

You need rustup (version in `rust-toolchain.toml`), `cargo-nextest` and `cargo-deny`.

## ⚖️ License

[AGPL-3.0-or-later](LICENSE); versions up to 0.17.0 were published under GPL-3.0-or-later. No warranty and no support: AXIOM runs as root, restarts services and machines and deletes old backups. Read first and try with `--dry-run`.
