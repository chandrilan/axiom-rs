# Installation

AXIOM is a single static binary without runtime dependencies (no `jq`, no Python, no Rust toolchain on the server). Each GitHub release contains:

| File | For |
|------|-----|
| `axiom-x86_64`, `.sha256`, `.sig` | server (Debian-like, x86_64) |
| `axiom-aarch64`, `.sha256`, `.sig` | Raspberry Pi |

Read [what AXIOM expects](../README.md#requirements) first.

## First installation

On any machine with `gh`:

```sh
gh release download --repo chandrilan/axiom-rs --pattern 'axiom-x86_64*'
sha256sum -c axiom-x86_64.sha256
scp axiom-x86_64 server:/tmp/axiom
```

On the server, as root:

```sh
install -m 0755 /tmp/axiom /usr/local/bin/axiom
axiom --version

axiom setup                  # /etc/axiom, /var/lib/axiom, /var/log/axiom, systemd units
```

Then fill in the two files in `/etc/axiom/` (to copy: the [smallest configuration](configuration.md#smallest-configuration)):

- `config.toml`: settings and lists
- `secrets.toml`: secrets (`BORG_PASSPHRASE`, …), mode 0600

```sh
axiom check --config         # configuration (syntax, permissions, values) and lists (targets, Compose files, URLs)
axiom check                  # is everything in place? (changes nothing)
axiom nightly --dry-run      # what would the nightly run do?

axiom setup --role service-node --enable-timers  # choose the role (setup asks on a terminal), start the timers
axiom status
```

The tick and the monitor are two systemd timers (every minute and every 10 minutes). Everything else, including the nightly run, hangs off the tick.

## Names of the subvolumes

With the system on Btrfs, AXIOM expects `/` as the subvolume `@` and `/home`, if it is a subvolume of its own, as `@home`. Under other names the own snapshots, the system in the backup and `restore system` are left out; `axiom check` says so. The Debian installer names the root `@rootfs`. To rename it on the running system (never rehearsed; have a way to boot a live system):

```bash
sudo mount -o subvolid=5 "$(findmnt -no SOURCE / | cut -d'[' -f1)" /mnt
sudo mv /mnt/@rootfs /mnt/@          # for /home under another name likewise, to @home
sudo sed -i 's/subvol=@rootfs\b/subvol=@/' /etc/fstab
sudo update-grub
sudo grub-install                    # BIOS: sudo grub-install /dev/sdX (the system disk)
sudo umount /mnt && sudo reboot
```

A system installed directly into the top level of the Btrfs has no subvolume to rename; it has to be moved into a new one from a live system.

## Compression

Mount a Btrfs of the system with `compress=zstd:1` (add it to the options of `/` and `/home` in `/etc/fstab`, then restart; `axiom storage defrag` compresses what is there already). Compressed data lies in small pieces, so that blocks overwritten in part hold little, and it saves space; it costs some metadata and processor time. `axiom health` warns while `/` is mounted without it.

## Raspberry Pi

The same binary for `aarch64`, used the same way: `apt-get install borgbackup`, `axiom setup`, `config.toml` with `ROLES = ["storage-node"]` and `OFFSITE_TARGET`, a [message channel](configuration.md#message-channels), then `axiom setup --enable-timers`. The tick starts `storage-pull` (every 5 minutes), `storage-scrub` (on the 1st at 06:00), `storage-defrag` (15 April and October) and `storage-apt` (06:00, apt updates without reboot; switch Debian's own updater off afterwards: `sudo systemctl disable --now unattended-upgrades.service apt-daily-upgrade.timer`; `axiom check` warns while one of them is on). After a reboot, `disk-check --boot` reports the last state before it. The monitor also watches the backup disk; there is no nightly run on the Pi. It needs no open ports and never reboots on its own.

## Updating

```sh
axiom self-update --check      # is there something newer?
sudo axiom self-update         # fetch the release, verify signature and SHA-256, self test, atomic swap
axiom self-update --rollback   # back to the previous binary (axiom.prev)
# after either, the version now in place runs 'axiom setup' itself
```

`self-update` runs by hand on the server (the Pi follows the server by itself), holds the maintenance lock and refuses while a nightly run is active. It logs in with `GITHUB_TOKEN` from `secrets.toml` or, if that is empty, with the token of `gh auth token`. Before anything is replaced, the signature and checksum of the release must match, `--version` must name the version of the release and the new binary must accept the existing configuration.

After the swap, `check` and `tick --dry-run` of the new version run. If they fail where the old version passed, the old binary comes back by itself and an alert says so; with a state the old version cannot read, the new one stays and the alert says that. Long-running services of the web cockpit are not checked.

Without a release: `axiom self-update --build` builds from source (`SELF_UPDATE_REPO` and `SELF_UPDATE_BUILD_USER` in the configuration, Rust under a normal user).

## Publishing a release

Raise the version in `Cargo.toml` and `CHANGELOG.md`, commit and push, then start the **release** workflow under Actions with that version. It runs `make check`, runs the scenarios with real programs first if the program changed since they last passed (about 25 minutes), builds both architectures, signs them and creates the release with the changelog section as its text. `make release VERSION=X.Y.Z` only builds a trial into `dist/`.

## Forks

`self-update` only accepts releases of the repository and key built into the binary. In a fork:

1. change `repository!` in `src/selfupdate.rs` (the cockpit also links the source there, which the AGPL asks for),
2. create your own signing key, put the public part into `release-key.pub` and the private part into the secret `AXIOM_SIGNING_KEY` of the environment `release` (steps in [operations.md](operations.md#setting-up-the-release-key)).
