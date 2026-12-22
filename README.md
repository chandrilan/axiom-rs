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

## 🧭 What it is about

A home server with Docker, Nextcloud AIO and Matrix needs constant care: backups must exist and be restorable, updates should arrive without outages, and faults must not go unnoticed. AXIOM does this automatically and reports the result in one message.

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
| 🔔 **Messages** | Matrix, then mail, then a file; secrets are removed from every message |
| 🌐 **DynDNS** | INWX, IPv4 and IPv6 independently |
| 🗄️ **History** | Events and measurements in SQLite with a storage forecast |

## 🧩 Roles

- 🖥️ **`service-node`**: the server. Runs the nightly maintenance, monitors itself and holds the Borg repository.
- 🥧 **`storage-node`**: the Raspberry Pi off site. Pulls the backups over SSH, checks the disks and scrubs. It never reboots on its own.

A machine can have both.

## 📏 Requirements and limits

AXIOM was built for **one** installation and is not generalized for arbitrary servers.

| Area | State |
|------|-------|
| System | Debian-like with apt and systemd, x86_64 or aarch64, root |
| Services | Docker Compose; backup with Borg |
| Nextcloud | **AIO is required**: without it, recovery after boot waits and counts as unconfirmed |
| Messages | Matrix is required; mail and ntfy are fallbacks only |
| DynDNS | INWX only |
| Off site | Raspberry Pi with a Btrfs disk that pulls over SSH |
| Snapshots | Timeshift (optional) |
| Updating AXIOM | `self-update` accepts only signed releases of this repository; [forks](docs/installation.md#forks) need their own key |
| Language | program output is English; parts of the documentation are still German |

## 🚀 Quick start

On the server, as root:

~~~sh
install -m 0755 axiom-x86_64 /usr/local/bin/axiom   # release binary, see docs/installation.md

axiom setup --role service-node   # or storage-node (Pi): directories, configuration, systemd units
$EDITOR /etc/axiom/config.toml /etc/axiom/secrets.toml
axiom check                       # check installation and configuration
axiom setup --enable-timers       # start scheduler and monitor
axiom status
~~~

## 📟 Daily use

~~~sh
axiom status                # boot state, runs, backups, incidents, AIO, services and schedules
axiom history show --days 1 # events of the last 24 hours
axiom nightly --dry-run     # what the nightly run would do
axiom schedule              # job schedules
axiom help                  # commands by category
axiom help backup           # details of one command
~~~

`--dry-run` shows the plan without changing anything for `backup run`, `updates run`, `reboot run [--test]`, `boot recover`, `apps update [--now]`, `aio backup`, `nightly`, `setup`, `storage pull|scrub` and `monitor run`. Start and stop by hand: `sudo axiom start|stop aio|services|all`.

## 📚 Documentation

| Document | Content |
|----------|---------|
| [docs/installation.md](docs/installation.md) | installation, updates, rollback, forks |
| [docs/konfiguration.md](docs/konfiguration.md) | configuration, lists and schedule |
| [docs/betrieb.md](docs/betrieb.md) (German) | operations manual: nightly run, messages, troubleshooting, Pi |
| [ARCHITECTURE.md](ARCHITECTURE.md) (German) | code structure |
| [DECISIONS.md](DECISIONS.md) (German) | decisions and their reasons |
| [CHANGELOG.md](CHANGELOG.md) (German) | changes per version |
| [docs/major-upgrades.md](docs/major-upgrades.md) (German) | checklists for major upgrades |
| [docs/proposals.md](docs/proposals.md) (German) | open proposals |

## 🧪 Development

~~~sh
make hooks     # once: install the pre-push hook
make check     # fmt, clippy, nextest and cargo deny
~~~

You need rustup (version in `rust-toolchain.toml`), `cargo-nextest` and `cargo-deny`.

## ⚖️ License

[GPL-3.0-or-later](LICENSE). No warranty: AXIOM runs as root, restarts services and machines and deletes old backups. Read first and try with `--dry-run`.
