<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/axiom-lockup-dark.svg">
    <img src="assets/logo/axiom-lockup-light.svg" alt="AXIOM" height="80">
  </picture>
</p>

<p align="center">
  <b>Automated eXecution of Infrastructure Operations &amp; Maintenance</b><br>
  <b>Infrastructure that looks after itself.</b><br>
  Backup, patching, monitoring and recovery for your Docker host and its off-site replica, unattended.
</p>

<p align="center">
  <a href="https://github.com/chandrilan/axiom-rs/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/chandrilan/axiom-rs?style=flat-square&labelColor=1B1F27&color=E8743B"></a>
  <img alt="Rust" src="https://img.shields.io/badge/built_with-Rust-E8743B?style=flat-square&labelColor=1B1F27">
  <img alt="Platforms: x86_64 and aarch64" src="https://img.shields.io/badge/platform-x86__64_%7C_aarch64-E8743B?style=flat-square&labelColor=1B1F27">
  <a href="LICENSE"><img alt="License: AGPL-3.0-or-later" src="https://img.shields.io/badge/license-AGPL--3.0--or--later-E8743B?style=flat-square&labelColor=1B1F27"></a>
</p>

---

AXIOM turns the routine operations of a Debian server into one disciplined, verifiable process: every night it secures the data, patches the system, checks the result and reports it. A single static Rust binary, driven by systemd, runs the Docker Compose host and the Raspberry Pi that holds its off-site copy.

![The cockpit: services, their dependencies, disks and the off-site copy (invented data)](docs/img/cockpit-overview.jpg)

## Why AXIOM

- **Backup first, always.** apt updates require a confirmed backup, and a failed container image is rolled back automatically.
- **Built for the bad night.** Interrupted runs, reboots and aborted jobs are detected, and services are brought back.
- **An off-site copy the server cannot reach.** The Pi pulls; the server holds no credentials for it.
- **Signal, not noise.** One report per night, and alerts only when something is new or getting worse.
- **Lean by design.** One binary for x86_64 and aarch64, no interpreter, no agent stack.

> [!IMPORTANT]
> **A personal project, not a product.** AXIOM is tailored to one specific installation and is not generalized for other environments. It is public so that others can read it and borrow ideas, and it comes with no promises:
>
> - **No stability guarantee.** Behaviour, commands, configuration and state formats may change in breaking ways at any time, whenever the author's own setup calls for it, without notice period or compatibility layer.
> - **Bugs are to be expected.** It is tested for the author's machines, not for yours.
> - **No support and no roadmap.** There is no commitment to answer issues, fix bugs, accept contributions, implement requested features or take other users' needs into account.
>
> AXIOM runs as root, restarts services and machines and deletes expired backups. Review the code and try `--dry-run` before relying on it, and use it entirely at your own risk. If you need something it does not do, fork it.

## Scope

| Area | Behaviour |
|------|-----------|
| Backup | One Borg archive per night for the system and all services, the Nextcloud AIO daily backup, repository checks with restore samples. Data on Btrfs is read from a read-only snapshot, so services stop only until it exists |
| Updates | apt by policy. Container images are pulled before the backup and applied after it; on failure the image is rolled back (never data). apt updates require a confirmed backup |
| Reboot | Only when required and safe, followed by boot recovery |
| Off-site copy | The Pi pulls the repository over SSH, scrubs and monitors its disk; the server holds no credentials for it |
| Monitoring | Services, containers, endpoints and failed systemd units every ten minutes; SMART, Btrfs and kernel log. Alerts for new or worsening incidents, not repeated noise |
| Recovery | After a boot or an aborted run, restores Docker, mounts, AIO and services |
| Restore | `axiom restore` extracts files or folders from an archive into a new directory; existing data is not overwritten |
| Reporting | Matrix, mail or ntfy, with a local file as last resort; event and measurement history in SQLite |
| Web cockpit | Optional, off by default: status, traffic and capacity, served by your reverse proxy behind your login |

Further capabilities:

| Capability | Behaviour |
|------------|-----------|
| Own jobs | `*.sh` and `*.py` scripts run on the built-in scheduler, with timeout, catch-up window and failure alerts |
| Version watcher | Reports new releases of the configured software; compares image lines with upstream Compose files |
| Btrfs mirrors | Monthly scrub, device and error monitoring, optional rejoin of a returned disk, `dm-multipath` for USB disks |
| Nextcloud apps | Weekly app updates after a confirmed AIO backup |
| Dead man's switch | Optional heartbeat to an external service on every monitor run |
| Diagnostics | `axiom diagnose` (redacted export), `axiom backup coverage` (container mounts no backup target covers) |

## Operating model

| Role | Host | Responsibility |
|------|------|----------------|
| `service-node` | server | Nightly maintenance, monitoring, Borg repository |
| `storage-node` | off-site Raspberry Pi | Pulls backups, verifies and scrubs the disk; needs no open ports and never reboots on its own |

One machine may hold both roles.

Two systemd timers drive everything: a tick every minute that starts due jobs, and the monitor every ten minutes. Jobs run in their own scope and take locks, so changing runs do not overlap. The nightly run (03:00 by default):

```mermaid
flowchart LR
    A[Recover] --> B[Pull images] --> C[Back up] --> D[Update and verify] --> E[Reboot if needed] --> F([One report])
    classDef step fill:#1B1F27,stroke:#E8743B,stroke-width:2px,color:#F4F1EA
    classDef key fill:#E8743B,stroke:#BF4A1E,stroke-width:2px,color:#1B1F27
    class A,B,D,E step
    class C,F key
```

- **Recover** an interrupted previous run, if there is one.
- **Pull** the new container images and keep the current ones for rollback.
- **Back up** every service, then Nextcloud AIO and a system snapshot (Btrfs).
- **Update** apt and Compose, verify containers and endpoints, roll back failed images.

A failed step does not stop the others.

## Safety properties

- `--dry-run` shows the plan of the main changing commands without executing it.
- An interrupted run leaves a marker; the next boot or recovery check brings services back.
- `self-update` installs only releases signed with the Ed25519 key built into the binary, checks SHA-256 and configuration compatibility, and keeps the previous binary for rollback.
- `config.toml` and `secrets.toml` are separate; known secret values are redacted from logs and messages.
- The cockpit opens no TCP port. It exposes details about the host and its visitors: put it behind a login with a second factor ([configuration](docs/configuration.md#web-cockpit-web)).

## Requirements

| Component | Requirement |
|-----------|-------------|
| OS | Debian-like with apt and systemd, x86_64 or aarch64, root |
| Services | Docker Compose |
| Backup | Borg and a separate, mounted backup disk; a data disk is optional |
| Nextcloud | AIO is supported and expected; without it set `AIO_ENABLED = false` |
| Notifications | At least one of Matrix, mail or ntfy |
| Off-site | Raspberry Pi with a Btrfs disk, pulling over SSH |
| Snapshots | own ones with a way back on a Btrfs root |

## Installation

On the server, as root, with the release binary (download and checksum: [installation](docs/installation.md)):

~~~sh
install -m 0755 axiom-x86_64 /usr/local/bin/axiom

axiom setup --role service-node   # storage-node on the Pi: directories, configuration, systemd units
$EDITOR /etc/axiom/config.toml /etc/axiom/secrets.toml   # see docs/configuration.md, "Smallest configuration"
axiom check                       # verify installation and configuration
axiom nightly --dry-run           # review the planned run
axiom setup --enable-timers       # start scheduler and monitor
axiom status
~~~

Forks need their own repository and signing key for `self-update` ([forks](docs/installation.md#forks)).

## Operation

~~~sh
axiom status                  # runs, backups, incidents, services, schedules
axiom history show --days 1   # events of the last 24 hours
sudo axiom schedule           # job schedules
axiom monitor hold 120        # silence alerts during maintenance
axiom help [category|command]
~~~

## Example report

The nightly message, with invented data:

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

## Documentation

| Document | Content |
|----------|---------|
| [docs/concepts.md](docs/concepts.md) | The ideas in a few pictures: roles, locks, run markers, snapshots |
| [docs/runs.md](docs/runs.md) | Every run step by step, with flowcharts |
| [docs/commands.md](docs/commands.md) | All commands (generated from `axiom help`) |
| [docs/installation.md](docs/installation.md) | Installation, updates, rollback, forks |
| [docs/configuration.md](docs/configuration.md) | Settings, lists, schedule |
| [docs/operations.md](docs/operations.md) | Runbook: nightly run, alerts, restore, total loss, Pi |
| [docs/major-upgrades.md](docs/major-upgrades.md) | Checklists for major upgrades |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Code structure |
| [DECISIONS.md](DECISIONS.md) | Decisions in force and their reasons |
| [CHANGELOG.md](CHANGELOG.md) | Changes per version |
| [docs/proposals.md](docs/proposals.md) | Open proposals |

## Development

~~~sh
make hooks   # once: install the pre-push hook
make check   # fmt, cockpit scripts, clippy, nextest, cargo deny
make page    # every cockpit page in headless Chrome
~~~

Requires rustup (version in `rust-toolchain.toml`), `cargo-nextest` and `cargo-deny`.

## License

[AGPL-3.0-or-later](LICENSE); versions up to 0.17.0 were published under GPL-3.0-or-later. No warranty.
