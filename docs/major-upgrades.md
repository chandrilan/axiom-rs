# Major upgrades: what to check as the admin

Short on purpose: only the places where a major change usually alters something and AXIOM or the operation may be affected. Nothing here is mandatory or automatic. `axiom versions notes [AREA]` prints these lists (they are embedded in the binary). AXIOM's parsers fail loudly on unknown output; silently going on with wrong values is not intended.

## Nextcloud AIO (Nextcloud major or AIO major)

Before
- Current AIO daily backup confirmed (the gate of the update run demands it anyway).
- Read the release notes of the target version (Nextcloud and AIO); never skip a major step, always one after the other.
- Check third-party apps for compatibility with the target version.

After
- `axiom aio status` is `idle`; `occ status` shows the expected version.
- Apps: look for disabled or incompatible apps with `occ app:list` (incompatible ones are switched off).
- Look at the admin overview in Nextcloud for new security and setup warnings.
- Sample: login, sync client, Talk, office integration.
- Reverse proxy: hints of the AIO documentation for the target version (headers, `.well-known` paths).
- Where AXIOM touches it: `occ status`, `occ app:update --all --showonly`, `occ app:list --output=json`, state of the master container through `docker inspect`. If an output differs, AXIOM fails loudly; then record the fixture anew.

## Debian release (major)

AXIOM does not change the release; the nightly run only does a `dist-upgrade` within the release. The change is manual work.

Before
- Read the section "Upgrading" of the release notes.
- Fresh Timeshift snapshot and Borg backup; keep the nightly run from running in the meantime (`axiom schedule pause`).
- Third-party sources (Docker, CrowdSec): does the repository support the new release? Adapt the suite name in the sources.

After
- Configuration files: check `.dpkg-dist`/`.dpkg-new` under `/etc` (the nightly run keeps the old file when asked).
- Read `axiom versions tools check`: new versions of borg, docker, compose, needrestart, rsync, btrfs, smartctl, cscli.
- `axiom health run`: RAID, SMART, `smartd` active, mounts, Docker service.
- `axiom updates simulate`: does the parser understand the new `apt` output?
- Fixtures: record the read-only output of the tools again and compare it with `tests/fixtures/srv`; differences are new parser tests.
- The same for the Pi, at another time than the server.

## Tool major

| Tool | What to look at |
|------|-----------------|
| borg | repository format and compatibility between major lines; do not put server and Pi (offsite) on incompatible lines; read the passphrase and the list of archives once |
| docker / compose | output format of `compose ps`, `config --services`, `inspect`; behaviour when stopping and starting the managed services |
| rsync / rrsync | format of `--stats`; how `rrsync` is called on the offsite path |
| btrfs-progs, timeshift | output of the `btrfs` commands and the list of snapshots (offsite, retention) |
| smartmontools | output of `smartctl`; the baseline of the disks (`smart-baseline`) stays comparable |
| cscli (CrowdSec) | hub calls (`hub update`, `hub upgrade`) and the restart of the service |
| needrestart | output of `needrestart -b -r l` (reboot decision) |

After the change: read `axiom versions tools check`, then run the affected area once on purpose (`--dry-run` where it exists).

## Docker images of the stacks (floating `:latest` tags)

AXIOM touches the services only through Docker (`compose`, `ps`, `inspect`, image pull) and the endpoint checks. Internal changes of a service do not affect AXIOM, and an image jump that breaks a service shows up in the endpoint checks of the update run and in the monitor. Floating tags are fine.

As a reminder, in case a service no longer starts after an image update: PostgreSQL and MariaDB do not read the old data directory after a major change (dump, new volume, restore), and Authelia, Synapse, MAS and Caddy sometimes rename configuration keys (release notes, "Breaking changes").

Only Docker itself (see "Tool major") and the Matrix API for the messages matter to AXIOM: send a test message after a major change of your Matrix server (`axiom notify test info "Hello"`).

## Authelia (minor jump, e.g. 4.39 to 4.40)

Authelia follows SemVer but excludes beta features (OpenID Connect); breaking changes can therefore come in minor versions, and `latest` pulls them automatically. AXIOM reports the jump once in the nightly message.

- Read the release notes of the new minor version, section "Breaking changes".
- `authelia config validate` in the container (`docker exec authelia authelia config validate`).
- One login test for each application behind Authelia.
- Way back if there are problems: `axiom updates history` shows the old images.

## MAS (Matrix Authentication Service, minor jump)

- Read the release notes; MAS sometimes renames configuration keys.
- Log in to Matrix with a client and send a test message: `axiom notify test info "Hello"`.
- Way back: `axiom updates history`.

## lk-jwt (LiveKit JWT service, minor jump)

- Read the release notes.
- Start a call in a Matrix client and check that it connects.
- Way back: `axiom updates history`.

## External services and accounts

- **FRITZ!Box**: a FRITZ!OS update can change the SOAP answers (DynDNS reads the WAN address from them); afterwards `axiom dyndns status`.
- **INWX and the address services**: changed or discontinued interfaces show up as DynDNS errors; read the provider's mails.
- **Mail provider**: after a change, check SMTP target, login and the chain of message channels (Matrix, mail, file) with a test message.
- **GitHub**: deploy keys and the release download of `self-update`; try them after changes of the login.

## Raspberry Pi

- Pi OS release (based on Debian) like the server: release notes, tool list (`axiom versions tools check` on the Pi), watch one offsite run.
- `rsync`/`rrsync`, `btrfs` and `borg` on server and Pi must fit together (see "Tool major").
- Firmware or bootloader of the Pi: restart afterwards and `axiom disk-check --boot`.

## End of life

Not a major change, but the same occasion: a Debian release, a Nextcloud major and the PHP version in it stop getting security updates at some point. Look once or twice a year whether one of the running versions is about to end, and plan the change in time.

## AXIOM itself

- Rust toolchain and dependencies: `cargo deny` reports known vulnerabilities; raise edition and toolchain only on purpose (`rust-toolchain.toml`).
- `self-update`: the previous binary stays as a way back; after an update run a reading command (`axiom status`) before the next nightly run.
- State and configuration formats (SQLite schema, TOML): changes always with a migration and a copy of the old file.
