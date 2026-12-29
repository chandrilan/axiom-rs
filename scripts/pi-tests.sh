#!/usr/bin/env bash
# V-410: what the Pi needs, with the aarch64 binary: units, the pull of the
# server's copy over SSH, read-only snapshots on Btrfs, scrub, apt and the
# monitor. The server's side of the pull runs on the same machine. ONLY for a
# machine that is thrown away afterwards (see real-tests.sh).
#
# Usage: AXIOM_REAL_TESTS=throwaway-machine scripts/pi-tests.sh PATH_TO_AXIOM
set -uo pipefail
# shellcheck source=scripts/test-lib.sh
source "$(dirname "$0")/test-lib.sh"
[[ -x "${1:-}" ]] || { echo "Usage: $0 PATH_TO_AXIOM" >&2; exit 2; }
install -m 0755 "$1" /usr/local/bin/axiom

say "Setup on $(uname -m)"
disks
web_service
# V-636: a Pi has no lists. 'check --config' is what self-update asks a new
# program before it installs it.
axiom setup --role storage-node >"$WORK/pi-setup.log" 2>&1 || cat "$WORK/pi-setup.log"
check "a Pi as setup leaves it passes the check of self-update" run pi-config axiom check --config
rm -f /etc/axiom/config.toml
configure '["service-node", "storage-node"]'
hold_packages
truncate -s 2G "$WORK/pi.img" && mkfs.btrfs -q "$WORK/pi.img"
mkdir -p /mnt/backup && mount -o loop "$WORK/pi.img" /mnt/backup
btrfs subvolume create /mnt/backup/@backup >/dev/null && mkdir /mnt/backup/@snapshots
ssh-keygen -q -t ed25519 -N '' -f "$WORK/key"
install -d -m 0700 /root/.ssh
printf 'command="SUDO_USER=backup-puller /usr/local/bin/axiom offsite serve",restrict %s\n' \
  "$(cat "$WORK/key.pub")" >> /root/.ssh/authorized_keys
chmod 600 /root/.ssh/authorized_keys
systemctl start ssh
ssh-keyscan -t ed25519 127.0.0.1 >> /root/.ssh/known_hosts 2>/dev/null
sed -i "/^BORG_REPO/a OFFSITE_TARGET = \"root@127.0.0.1\"\nOFFSITE_PORT = \"22\"\nOFFSITE_KEY = \"$WORK/key\"" /etc/axiom/config.toml
check "the configuration is valid" run validate axiom check --config
check "setup enables the units" run enable axiom setup --enable-timers
units_are_up

say "The copy"
install -d -m 0700 /srv/axiom-offsite-export
check "the server backs up" run backup axiom backup run
check "the Pi pulls" run pull axiom storage pull
snapshot=$(find /mnt/backup/@snapshots -mindepth 1 -maxdepth 1 | head -n 1)
check "it leaves a snapshot" test -n "$snapshot"
check "which is read-only" test "$(btrfs property get -ts "$snapshot" ro)" = ro=true
check "its repository is sound" run borg-check borg check /mnt/backup/@backup/server-backup/borg
check "the scrub succeeds" run scrub axiom storage scrub
check "there is nothing to rejoin" run rejoin axiom storage rejoin

say "The rest of its jobs"
# Failed units of the runner itself would block the updates.
systemctl reset-failed
check "apt" run apt axiom updates run --only system
check "the monitor runs" run monitor axiom monitor run
check "the tick plans" run tick axiom tick --dry-run
finish
