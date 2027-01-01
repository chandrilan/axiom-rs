#!/usr/bin/env python3
"""Btrfs mirrors on USB disks that go wrong, in a virtual machine (V-395, V-481).

A real Debian boots with AXIOM and a mirror over dm-multipath. The disks are
pulled and plugged, the power is cut, and afterwards each disk alone must hold
every file whose fsync succeeded. Further scenarios damage blocks of a disk,
use up the unallocated space, replace a dead disk by the manual and defrag
beside snapshots and a backup. `scripts/real-tests.sh` is for everything that
works without a boot and without pulling disks.

Needs root (loop mount, chroot), qemu-system-x86, qemu-utils, and /dev/kvm to
be quick.

Usage: sudo scripts/disk-tests.py AXIOM [--only NAME,NAME] [--minutes N]
                                  [--seed N] [--base IMAGE] [--work DIR]

Without --minutes every scenario runs once. With it, scenarios with random
times follow until the time is up; the seed that is printed repeats a run.
"""

import argparse
import glob
import hashlib
import os
import random
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
import urllib.request

IMAGE = "debian-13-nocloud-amd64.qcow2"
URL = "https://cloud.debian.org/images/cloud/trixie/latest/"
SERIAL = {"a": "DISKAAA1", "b": "DISKBBB2", "c": "DISKCCC3"}
MIB = {"a": 1500, "b": 1510, "c": 1600}
# `storage defrag` asks for 20 GiB free: sparse disks, grown by the guest.
LARGE = {"defrag": 25000}
# Name: whether the disk A and B are there at the first boot.
SCENARIOS = {
    "boot": "ab",
    "slow-usb": "ab",
    "short": "ab",
    "long": "ab",
    "late-b": "a",
    "late-a": "b",
    "cut": "ab",
    "cut-dropped": "ab",
    "during-scrub": "ab",
    "both": "ab",
    "both-long": "ab",
    "cut-a-dropped": "ab",
    "flap": "ab",
    "damaged": "ab",
    "full": "ab",
    "replace": "ab",
    "defrag": "ab",
}

CONFIG = """CONFIG_VERSION = 1
ROLES = ["service-node"]
HOSTNAME = "vm"
EMAIL_ADDRESS = "nobody@example.org"
MATRIX_URL = "http://127.0.0.1:8099"
MATRIX_ROOM_INFO = "!info:example.org"
MATRIX_ROOM_ALERT = "!alert:example.org"
BORG_REPO = "/mnt/data-backup/borg"
AIO_ENABLED = false
DATA_MOUNT = "/mnt/data"
BTRFS_REJOIN = true

[backup]
targets = ["/opt/docker/web"]

[healthcheck]
urls = ["http://127.0.0.1:5000/"]

[[compose]]
file = "/opt/docker/web/compose.yml"
"""

GUEST_UNIT = """[Unit]
After=axiom-mount.service multipathd.service
[Service]
Type=oneshot
ExecStart=/root/guest.sh
StandardOutput=append:/dev/ttyS1
StandardError=append:/dev/ttyS1
TimeoutStartSec=infinity
[Install]
WantedBy=multi-user.target
"""

# Stand-in for Docker, which requires the mount as on a real installation
# (V-416).
DOCKER_UNIT = """[Unit]
RequiresMountsFor=/mnt/data
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/true
[Install]
WantedBy=multi-user.target
"""

# Stand-ins: the services do not matter here, the messages are only kept.
DOCKER = '#!/bin/sh\necho "docker $*" >> /root/docker.log\n'
MAIL = '#!/bin/sh\necho "$*" >>/root/mails\ncat >>/root/mails\necho >>/root/mails\n'

QUIET = """systemd-firstboot.service polkit.service e2scrub_reap.service apparmor.service systemd-networkd-wait-online.service systemd-networkd.service
systemd-resolved.service systemd-timesyncd.service unattended-upgrades.service
systemd-growfs-root.service systemd-hwdb-update.service apt-daily.timer
apt-daily-upgrade.timer man-db.timer fstrim.timer e2scrub_all.timer dpkg-db-backup.timer""".split()

GUEST = r"""#!/bin/bash
# Speaks to the host over the second serial port: OK, FAIL, NOTE, and HOST with
# what the host is to do.
word() { sed -n "s/.*\b$1=\([^ ]*\).*/\1/p" /proc/cmdline; }
SCENARIO=$(word scenario) PHASE=$(word phase) RANDOM=$(word seed)
M=/mnt/data STATE=/var/lib/axiom/btrfs-rejoin LOG=/root/written
A=/dev/mapper/QEMU_QEMU_HARDDISK_DISKAAA1-0:0 B=/dev/mapper/QEMU_QEMU_HARDDISK_DISKBBB2-0:0
C=/dev/mapper/QEMU_QEMU_HARDDISK_DISKCCC3-0:0
mkdir -p /var/lib/axiom; touch $LOG

note() { echo "NOTE [$(cut -d. -f1 /proc/uptime)s] $*"; }
ok() { echo "OK $*"; }
bad() { echo "FAIL $*"; }
check() { local text=$1; shift; if "$@"; then ok "$text"; else bad "$text"; fi; }
no() { ! "$@"; }
disks() { ls /sys/block | grep -c '^sd'; }
until_true() { local n=$1; shift; for _ in $(seq $((n * 4))); do "$@" && return 0; sleep .25; done; return 1; }
count_is() { [ "$(disks)" = "$1" ]; }
filled() { [ -n "$(ls /sys/block/$(basename "$(readlink -f "$1")")/slaves 2>/dev/null)" ]; }
host() { echo "HOST $*"; }
# When what happened, on the system disk: for a file that is missing later.
stamp() { echo "$* $(cut -d' ' -f1 /proc/uptime)" >>/root/times; }
pull() { local n; n=$(($(disks) - 1)); stamp pull "$1"; host unplug "$1"; until_true 30 count_is $n || bad "disk $1 did not go"; }
plug() { local n; n=$(($(disks) + 1)); stamp plug "$1"; host plug "$1"; until_true 30 count_is $n || bad "disk $1 did not come"; }
plug_wait() { plug "$1"; if [ "$1" = a ]; then until_true 60 filled $A; else until_true 60 filled $B; fi || bad "the mapping of $1 stayed empty"; }
next() { sync; echo "HOST reboot"; systemctl poweroff --no-block; exit 0; }
done_() { stop_writer; echo DONE; sync; systemctl poweroff --no-block; exit 0; }

# A file counts only once its fsync succeeded and its sum is on the system disk.
# Only the newest files stay. The shorter list is on the disk before the first
# file goes: a power cut in between must not leave a removed file in it.
trim() {
  head -n -60 $LOG | cut -d' ' -f2 >/run/old
  tail -n 60 $LOG >$LOG.new; sync $LOG.new; mv $LOG.new $LOG; sync "$(dirname $LOG)"
  xargs -r rm -f </run/old
}
writer() {
  rm -f /run/stop /run/stopped /run/errors
  (n=$(($(wc -l <$LOG) + 1)); worst=0
  while [ ! -f /run/stop ]; do
    f=$M/f$PHASE-$n at=$(cut -d. -f1 /proc/uptime)
    head -c $((RANDOM * 12 + 4096)) /dev/urandom >/run/part; sum=$(md5sum </run/part | cut -c1-32)
    if dd if=/run/part of=$f bs=64k conv=fsync status=none 2>>/run/errors; then stamp "$f" from "$at" to; echo "$sum $f" >>$LOG; sync $LOG /root/times
    else echo "write of $f" >>/run/errors; sleep 1; fi
    took=$(($(cut -d. -f1 /proc/uptime) - at)); [ $took -gt $worst ] && worst=$took; echo $worst >/run/worst
    n=$((n + 1)); [ $((n % 150)) = 0 ] && trim
    sleep .1
  done; touch /run/stopped) &
}
stop_writer() { [ -e /run/worst ] || return 0; touch /run/stop; until_true 120 test -e /run/stopped || bad "the writer hangs"; }
no_errors() { check "no write failed (longest $(cat /run/worst) s)" test ! -s /run/errors; [ -s /run/errors ] && head -n 3 /run/errors | sed 's/^/NOTE /'; }
overwrite() { for f in plain nocow; do dd if=/dev/urandom of=$M/$f bs=1M count=16 conv=notrunc status=none 2>/dev/null; done; sync -f $M/plain 2>/dev/null; }
right() {
  local f sum k=0 wrong=0
  while read -r sum f; do
    k=$((k + 1))
    [ "$( { md5sum <"$1/${f#$M/}"; } 2>/dev/null | cut -c1-32)" = "$sum" ] && continue
    wrong=$((wrong + 1)); [ $wrong -gt 3 ] && continue
    note "wrong: $f, line $k of $(wc -l <$LOG): $(stat -c '%s bytes' "$1/${f#$M/}" 2>&1); $(grep "^$f " /root/times | tail -n 1)"
  done <$LOG
  [ $wrong = 0 ] || note "$wrong wrong; $(grep -E '^(pull|plug) ' /root/times | tail -n 6 | tr '\n' ';')"
  return $((wrong > 0))
}
counters() { btrfs device stats $M | awk '{n += $2} END {exit n > 0}'; }
whole() { axiom storage rejoin --dry-run 2>&1 | grep -q "all devices are there"; }
mirrored() { no grep -qs . <(ls -d /sys/fs/btrfs/*-*/allocation/{data,metadata,system}/single 2>/dev/null); }
mounted() { [ "$(findmnt -no FSTYPE $M)" = btrfs ]; }

# The job as the tick starts it, without the minute of waiting.
rejoin() {
  local code
  axiom storage rejoin >/run/rejoin 2>&1; code=$?
  if grep -q "stayed for a minute" /run/rejoin; then sed -i 's/since=.*/since=1/' $STATE; axiom storage rejoin >/run/rejoin 2>&1; code=$?; fi
  check "the rejoin succeeds" test $code = 0
  [ $code = 0 ] || sed 's/^/NOTE /' /run/rejoin
  check "all devices are there and nothing is left to do" whole
  check "the error counters are at 0" counters
  check "everything is mirrored" mirrored
}

# The monitor is quiet for ten minutes after a boot: tell it the machine is
# older. Its messages end up in /root/mails: there is no Matrix here.
monitor() {
  echo "99999.00 99999.00" >/run/uptime; mount --bind /run/uptime /proc/uptime
  : >/root/mails; axiom monitor run >/run/monitor 2>&1; umount /proc/uptime
}
told() { grep -qF -- "$1" /root/mails; }
# FILES: that many files of 8 MiB, written and noted as the writer does.
files() {
  local f i
  for i in $(seq $1); do
    f=$M/g$PHASE-$(wc -l <$LOG)-$i; dd if=/dev/urandom of=$f bs=1M count=8 status=none 2>/dev/null || { rm -f $f; return 1; }
    echo "$(md5sum <$f | cut -c1-32) $f" >>$LOG
  done; sync
}
unallocated() { btrfs device usage -b $M | awk '/Unallocated:/ {n += $2} END {print n}'; }
# The block of the manual under "A disk of a Btrfs mirror is dead".
by_the_manual() {
  sed -e 's/^ *sudo //' -e "s#NEW#$1#g" -e "s#DEVID#$2#g" -e "s#/mnt/data#$M#g" /root/manual.sh >/run/manual.sh
  note "the manual: $(tr '\n' ';' </run/manual.sh)"
  bash -e /run/manual.sh >/run/manual 2>&1 || { sed 's/^/NOTE /' /run/manual; return 1; }
}

# Each disk alone. With "nocow" also the file without checksums.
alone() {
  stop_writer; sync; umount $M || { bad "umount"; return; }
  local disk sums=()
  for disk in ${DISKS:-$A $B}; do
    # Another mount of this file system (systemd, seen once in about 1500 runs)
    # can run in the same moment and makes this one busy: try again.
    local try mounted=
    for try in 1 2 3 4 5; do
      btrfs device scan --forget >/dev/null 2>&1
      mount -o ro,degraded,device=$disk $disk /mnt/one && { mounted=1; break; }
      sleep 2
    done
    if [ -z "$mounted" ]; then bad "${disk: -12} cannot be mounted alone"; continue; fi
    check "${disk: -12} alone has all $(wc -l <$LOG) files" right /mnt/one
    sums+=("$(cd /mnt/one && md5sum plain $1 | md5sum)")
    umount /mnt/one
  done
  check "the overwritten file is the same on both${1:+, also without checksums}" test "${sums[0]}" = "${sums[1]}"
}
start() {
  if mounted; then ok "the file system is mounted"; else bad "the file system is mounted"; why; fi
  if [ "$(findmnt -rno TARGET -M $M | wc -l)" = 1 ]; then ok "it is mounted only once"; else bad "it is mounted only once"; why; fi
  if grep -q "path /dev/sd" <(btrfs filesystem show $M); then bad "it uses the mappings"; why; else ok "it uses the mappings"; fi
  # Without the name udev takes the raw disk for an ordinary one, and Btrfs may
  # be mounted on it before multipathd has its mapping.
  if journalctl -b --no-pager | grep -q "multipath\[[0-9]*\]: sd.*failed to get sysfs uid"; then bad "udev knows the disk when multipath asks"; why; else ok "udev knows the disk when multipath asks"; fi
}
# How the raw disks came to be used instead of the mappings.
why() {
  { echo "mounted: $(findmnt -rno SOURCE,FSTYPE,OPTIONS -M $M | tr '\n' ';')"; btrfs filesystem show $M; multipathd show maps; cat /etc/multipath/wwids
    udevadm info -q property /dev/sda | grep -E "MPATH|MULTIPATH|SYSTEMD_READY|ID_FS_TYPE"
    journalctl -b -o short-monotonic --no-pager | grep -E "multipath|mnt-data|axiom|[Bb][Tt][Rr][Ff][Ss]|sd [0-9]|\[sd[a-z]\]" | grep -v audit | tail -n 30; } 2>&1 | sed 's/^/NOTE /'
}

case $SCENARIO-$PHASE in
setup-1)
  until_true 60 test -e $A && until_true 60 test -e $B || { multipath -ll; bad "no mappings"; }
  mkfs.btrfs -q -f -d raid1 -m raid1 $A $B || bad mkfs
  echo "UUID=$(blkid -s UUID -o value $A) $M btrfs defaults,nofail,x-systemd.device-timeout=20s 0 0" >>/etc/fstab
  mount $A $M; touch $M/nocow; chattr +C $M/nocow; overwrite; umount $M
  check "the configuration is valid" axiom check --config
  done_ ;;
boot-[123])
  check "no disagreement of the disks is reported" no compgen -G "/run/axiom/superblocks-*"
  start; check "axiom-mount.service succeeded" no systemctl is-failed -q axiom-mount.service
  check "all devices are there" whole
  [ $PHASE = 3 ] || next; alone nocow; done_ ;;
slow-usb-1) start; check "all devices are there" whole; alone nocow; done_ ;;
short-1)
  start; writer; sleep 2; pull b; overwrite & sleep $((RANDOM % 12)); plug_wait b; wait %2; sleep 3
  no_errors; check "nothing was missed" counters; alone nocow; done_ ;;
long-1)
  start; writer; sleep 2; pull b; overwrite; sleep $((35 + RANDOM % 20))
  axiom storage rejoin --dry-run >/run/dry 2>&1
  if grep -q "are gone and 0 are back" /run/dry; then ok "AXIOM sees that the disk is gone"; else bad "AXIOM sees that the disk is gone"; { cat /run/dry; multipathd show maps; multipathd show paths; ls /sys/block/dm-*/slaves; btrfs filesystem show $M; } 2>&1 | sed 's/^/NOTE /'; fi
  plug_wait b; sleep 3; rejoin; no_errors; check "the services were not stopped" no grep -qs " stop\| down" /root/docker.log
  alone; done_ ;;
late-[ab]-1)
  D=${SCENARIO#late-}; start; check "it is mounted degraded" grep -q degraded <(findmnt -no OPTIONS $M)
  check "Docker runs although it requires the mount" until_true 60 systemctl is-active -q docker.service
  writer; overwrite; sleep 3; plug_wait $D; sleep 3; stop_writer; rejoin
  check "it is no longer degraded" no grep -q degraded <(findmnt -no OPTIONS $M)
  start; alone; done_ ;;
cut-1) start; writer; sleep $((5 + RANDOM % 15)); overwrite & sleep .$((RANDOM % 9)); host cut; sleep 1000 ;;
cut-2) start; check "all devices are there" whole; check "every synced file is there" right $M; axiom storage rejoin >/dev/null 2>&1; alone; done_ ;;
cut-dropped-1) start; writer; sleep 2; pull b; overwrite; sleep $((35 + RANDOM % 20)); overwrite; host plugged-cut b; sleep 1000 ;;
cut-dropped-2) start; check "every synced file is there" right $M; rejoin; alone; done_ ;;
during-scrub-1)
  start; for i in $(seq 8); do head -c 60M /dev/urandom >$M/big$i; done; writer; pull b; overwrite; sleep 40; plug_wait b; sleep 3
  (sleep .$((RANDOM % 9)); pull $([ $((RANDOM % 2)) = 0 ] && echo a || echo b) ) >/dev/ttyS1 & sleep .1; rejoin >/run/first & 
  sleep 6; D=b; filled $A || D=a; plug_wait $D; wait %2 %3; sleep 3; rejoin; no_errors; alone; done_ ;;
both-1) start; writer; sleep 2; pull a; pull b; sleep $((RANDOM % 8)); plug_wait a; plug_wait b; sleep 3; no_errors; check "nothing was missed" counters; alone nocow; done_ ;;
both-long-1) start; writer; sleep 2; pull a; pull b; sleep 45; plug_wait a; plug_wait b; sleep 5; host cut; sleep 1000 ;;
both-long-2) start; check "every synced file is there" right $M; rejoin; alone; done_ ;;
cut-a-dropped-1)
  # The fsync of V-464: devid 1 refuses it, devid 2 takes it, no commit follows.
  start; mount -o remount,commit=300 $M; echo old >$M/last; sync -f $M; pull a
  check "the fsync succeeds" dd if=/etc/os-release of=$M/last conv=fsync status=none
  host plugged-cut a; sleep 1000 ;;
cut-a-dropped-2)
  check "the disagreement of the disks is reported" compgen -G "/run/axiom/superblocks-*"
  start; note "the fsynced file is $(cmp -s /etc/os-release $M/last && echo there || echo "lost (V-464)")"; done_ ;;
flap-1)
  start; writer
  for i in $(seq 6); do
    D=$([ $((RANDOM % 2)) = 0 ] && echo a || echo b); T=$((RANDOM % 50)); note "round $i: $D away for $T s"
    pull $D; overwrite & sleep $T; plug_wait $D; wait %2; sleep 3; sed -i '/checked=/d' $STATE 2>/dev/null; rejoin
  done; no_errors; alone; done_ ;;
damaged-1)
  # Blocks of disk B overwritten behind the back of Btrfs (V-481).
  start; files 40; monitor; check "the monitor is quiet about the counters" no told "error counters"
  umount $M; dd if=/dev/urandom of=$B bs=1M seek=140 count=250 conv=notrunc,fsync status=none; mount $M || bad mount
  : >/root/mails; axiom storage scrub >/run/scrub 2>&1; check "the scrub succeeds" test $? = 0
  sed 's/^/NOTE /' /run/scrub
  check "the message names the corrected errors" told "errors were corrected"
  monitor; check "the monitor reports the counters" told "error counters of the Btrfs at $M rose"
  axiom health accept >/run/accept 2>&1; check "health accept succeeds" test $? = 0
  monitor; check "then the monitor is quiet about them" no told "error counters"
  : >/root/mails; axiom storage scrub >/run/scrub 2>&1; check "a second scrub finds nothing" no told "errors were corrected"
  check "every file is right" right $M; alone; done_ ;;
full-1)
  # No new chunk can be made until `storage balance` frees one (V-481).
  start; btrfs filesystem resize 1:700m $M; btrfs filesystem resize 2:700m $M
  files 200; sync
  i=0; : >/run/keep
  while read -r sum f; do i=$((i + 1)); if [ $((i % 4)) = 0 ]; then echo "$sum $f" >>/run/keep; else rm -f "$f"; fi; done <$LOG
  cp /run/keep $LOG; sync
  note "unallocated: $(unallocated) B"; btrfs filesystem usage -b $M | sed 's/^/NOTE /'
  monitor; check "the monitor says that no new chunk can be made" told "can make no new chunk"
  check "a new chunk cannot be made" test "$(unallocated)" -lt 150000000
  : >/root/mails; axiom storage balance >/run/balance 2>&1; check "storage balance succeeds" test $? = 0
  sed 's/^/NOTE /' /run/balance
  check "it says that new chunks can be made again" told "it can make new chunks again"
  check "there is room for chunks again" test "$(unallocated)" -gt 200000000
  monitor; check "the monitor is quiet about it" no told "can make no new chunk"
  check "writing works" files 10; check "every file is right" right $M; alone; done_ ;;
replace-1) start; writer; sleep 5; pull b; sleep 40; stop_writer; sync; next ;;
replace-2)
  # Disk B is dead: the machine starts degraded and goes on (V-481).
  until_true 90 mounted; check "it is mounted degraded" grep -q degraded <(findmnt -no OPTIONS $M)
  writer; sleep 8; stop_writer
  monitor; check "the monitor says that a disk is gone" told "lost device"
  plug c; udevadm settle
  sed -i 's/QEMU_QEMU_HARDDISK_DISKBBB2-0:0/QEMU_QEMU_HARDDISK_DISKCCC3-0:0/' /etc/multipath.conf
  multipathd reconfigure >/dev/null; until_true 60 filled $C || bad "no mapping for the new disk"
  devid=$(btrfs filesystem show $M | awk '/devid/ && /MISSING/ {print $2}'); devid=${devid:-2}
  check "the manual works" by_the_manual $C $devid
  check "it uses the mappings" no grep -q "path /dev/sd" <(btrfs filesystem show $M)
  # The job notes the degraded mount: it balances and scrubs once more.
  rejoin
  monitor; check "the monitor is quiet about the disks" no told "Btrfs at $M"
  check "every synced file is there" right $M; next ;;
replace-3)
  # The next boot needs nothing from anyone.
  start; check "it is not degraded" no grep -q degraded <(findmnt -no OPTIONS $M)
  check "all devices are there" whole
  DISKS="$A $C" alone; done_ ;;
defrag-1)
  hostname vm
  # Defrag beside snapshots and a backup (V-481). The wrappers only hold the
  # real programs where the test wants them to overlap.
  btrfs filesystem resize 1:max $M; btrfs filesystem resize 2:max $M
  btrfs subvolume create $M/files >/dev/null; btrfs subvolume create $M/more >/dev/null
  # Small extents: each block of its own.
  for d in files more; do
    for i in $(seq 4); do for j in $(seq 40); do dd if=/dev/urandom of=$M/$d/f$i bs=64k seek=$((j * 2)) count=1 conv=notrunc,fsync status=none; done; done
  done; sync
  find $M/files $M/more -type f -print0 | xargs -0 md5sum >/root/before
  btrfs subvolume snapshot -r $M/files $M/snap >/dev/null
  mkfs.ext4 -q /dev/vdb && mkdir -p /mnt/data-backup && mount /dev/vdb /mnt/data-backup || bad "the backup disk"
  sed -i -e 's#^targets = .*#targets = ["/mnt/data/files"]#' -e 's#^BORG_REPO = .*#BORG_REPO = "/mnt/data-backup/server/borg"#' /etc/axiom/config.toml
  axiom check --config >/run/config 2>&1 || sed 's/^/NOTE /' /run/config
  mkdir -p /mnt/data-backup/server; BORG_PASSPHRASE=throwaway borg init -e repokey /mnt/data-backup/server/borg >/dev/null 2>&1 || bad "borg init"
  cat >/usr/local/sbin/ionice <<'SH'
#!/bin/sh
case "$*" in *defragment*) touch /run/in-defrag; while [ -e /run/hold-defrag ]; do sleep 1; done ;; esac
exec /usr/bin/ionice "$@"
SH
  cat >/usr/local/sbin/borg <<'SH'
#!/bin/sh
/usr/bin/borg "$@"; status=$?
case " $* " in *" create "*) touch /run/backed-up; while [ -e /run/hold-borg ]; do sleep 1; done ;; esac
exit $status
SH
  chmod 755 /usr/local/sbin/ionice /usr/local/sbin/borg
  # A backup that runs: defrag waits for it.
  touch /run/hold-borg; axiom backup run >/run/backup 2>&1 & backup=$!
  until_true 240 test -e /run/backed-up || { bad "no backup"; sed 's/^/NOTE /' /run/backup; }
  axiom storage defrag >/run/waits 2>&1; check "beside a backup defrag waits" grep -q "storage-defrag: not now" /run/waits
  rm /run/hold-borg; wait $backup; check "the backup succeeds" test $? = 0; tail -n 5 /run/backup | sed 's/^/NOTE /'
  # A defrag that runs when a backup starts: it ends its folder, then stops.
  rm -f /run/backed-up; touch /run/hold-defrag /run/hold-borg
  axiom storage defrag >/run/first 2>&1 & defrag=$!
  until_true 60 test -e /run/in-defrag || bad "defrag does not start"
  axiom backup run >/run/backup2 2>&1 & backup=$!
  sleep 5; rm /run/hold-defrag; wait $defrag; sed 's/^/NOTE /' /run/first
  check "defrag stops for the backup" grep -q "storage defrag: stopped" /run/first
  check "the unfinished pass is noted" test -s /var/lib/axiom/defrag-left
  rm /run/hold-borg; wait $backup; check "the backup beside the defrag succeeds" test $? = 0
  axiom storage defrag >/run/second 2>&1; check "defrag goes on and ends" test $? = 0; sed 's/^/NOTE /' /run/second
  check "nothing is left of the pass" no test -e /var/lib/axiom/defrag-left
  check "no file changed" md5sum --quiet -c /root/before
  check "the snapshot is as it was" test "$(cd $M/snap && md5sum f* )" = "$(sed -n "s#  $M/files/#  #p" /root/before)"
  check "the repository is sound" env BORG_PASSPHRASE=throwaway borg check /mnt/data-backup/server/borg
  check "the error counters are at 0" counters; done_ ;;
*) bad "no scenario $SCENARIO-$PHASE"; done_ ;;
esac
"""


def sh(*command, **kwargs):
    return subprocess.run(command, check=True, **kwargs)


def fetch(work):
    """The Debian image, checked against the sums beside it."""
    path = os.path.join(work, IMAGE)
    if not os.path.exists(path):
        print(f"fetching {URL}{IMAGE}", flush=True)
        urllib.request.urlretrieve(URL + IMAGE, path + ".part")
        with open(path + ".part", "rb") as file:
            found = hashlib.file_digest(file, "sha512").hexdigest()
        with urllib.request.urlopen(URL + "SHA512SUMS") as answer:
            sums = answer.read().decode()
        if f"{found}  {IMAGE}" not in sums:
            sys.exit("The sum of the Debian image is wrong.")
        os.rename(path + ".part", path)
    raw = os.path.join(work, "debian.img")
    sh("qemu-img", "convert", "-O", "raw", path, raw)
    return raw


class Mounted:
    """The first partition of an image, mounted."""

    def __init__(self, image, work):
        self.image, self.dir = image, os.path.join(work, "root")

    def __enter__(self):
        with open(self.image, "rb") as file:
            file.seek(1024)  # GPT entries: the root file system is the first.
            start = struct.unpack("<Q", file.read(128)[32:40])[0] * 512
        os.makedirs(self.dir, exist_ok=True)
        sh("mount", "-o", f"loop,offset={start}", self.image, self.dir)
        return self

    def __exit__(self, *_):
        os.sync()
        sh("umount", "-R", self.dir)
        for _ in range(20):
            held = subprocess.run(["losetup", "-j", self.image], capture_output=True, text=True, check=True).stdout
            if not held:
                return
            time.sleep(0.5)
        sys.exit(f"The image is still in use after the unmount, the machine would see an old state: {held}")

    def write(self, path, text, mode=0o644):
        full = os.path.join(self.dir, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8") as file:
            file.write(text)
        os.chmod(full, mode)

    def programs(self):
        for name in ("proc", "sys", "dev"):
            sh("mount", "--rbind", f"/{name}", f"{self.dir}/{name}")
            sh("mount", "--make-rslave", f"{self.dir}/{name}")
        resolv = f"{self.dir}/etc/resolv.conf"
        os.rename(resolv, resolv + ".kept")
        shutil.copy("/etc/resolv.conf", resolv)
        self.write("usr/sbin/policy-rc.d", "#!/bin/sh\nexit 101\n", 0o755)
        env = {**os.environ, "DEBIAN_FRONTEND": "noninteractive"}
        sh("chroot", self.dir, "apt-get", "update", "-qq", env=env)
        install = "apt-get install -y -qq --no-install-recommends multipath-tools btrfs-progs borgbackup"
        sh("chroot", self.dir, *install.split(), env=env, stdout=subprocess.DEVNULL)
        os.remove(f"{self.dir}/usr/sbin/policy-rc.d")
        os.rename(resolv + ".kept", resolv)


def multipath_conf():
    """The one of the manual, with the names of the disks here."""
    manual = os.path.join(os.path.dirname(__file__), "../docs/operations.md")
    with open(manual, encoding="utf-8") as file:
        block = re.search(r"/etc/multipath\.conf.*?```\n(.*?)```", file.read(), re.S)
    text = block.group(1)
    for place, serial in (("1", "DISKAAA1"), ("2", "DISKBBB2")):
        text = text.replace(f"NAME-OF-DISK-{place}", f"QEMU_QEMU_HARDDISK_{serial}-0:0")
    return text


def udev_rules():
    """Those `axiom setup` writes."""
    for name in ("59-axiom-multipath-usb.rules", "65-axiom-btrfs-superblocks.rules"):
        with open(os.path.join(os.path.dirname(__file__), "../assets/udev", name), encoding="utf-8") as file:
            yield name, file.read()


def replace_commands():
    """The commands of the manual for a dead disk."""
    manual = os.path.join(os.path.dirname(__file__), "../docs/operations.md")
    with open(manual, encoding="utf-8") as file:
        block = re.search(r"## A disk of a Btrfs mirror is dead.*?```\n(.*?)```", file.read(), re.S)
    return block.group(1)


def mount_unit():
    source = os.path.join(os.path.dirname(__file__), "../src/units.rs")
    with open(source, encoding="utf-8") as file:
        return re.search(r'const MOUNT: &str = "(.*?)";', file.read(), re.S).group(1)


def install(image, work, axiom, packages):
    with Mounted(image, work) as root:
        if packages:
            root.programs()
        shutil.copy(axiom, f"{root.dir}/usr/local/bin/axiom")
        os.chmod(f"{root.dir}/usr/local/bin/axiom", 0o755)
        # Without it systemd takes this for the first boot: it asks questions
        # and undoes the masks below.
        root.write("etc/machine-id", "0123456789abcdef0123456789abcdef\n", 0o444)
        root.write("etc/multipath.conf", multipath_conf())
        for name, rule in udev_rules():
            root.write(f"etc/udev/rules.d/{name}", rule)
        root.write("etc/axiom/config.toml", CONFIG, 0o600)
        root.write("etc/axiom/secrets.toml", 'BORG_PASSPHRASE = "throwaway"\nMATRIX_TOKEN = "throwaway"\n', 0o600)
        root.write("opt/docker/web/compose.yml", "services:\n  web:\n    image: x\n")
        root.write("usr/local/bin/docker", DOCKER, 0o755)
        root.write("usr/bin/mail", MAIL, 0o755)
        root.write("etc/systemd/system/axiom-mount.service", mount_unit())
        root.write("etc/systemd/system/guest.service", GUEST_UNIT)
        root.write("etc/systemd/system/docker.service", DOCKER_UNIT)
        root.write("root/guest.sh", GUEST, 0o755)
        root.write("root/manual.sh", replace_commands())
        for name in ("mnt/data", "mnt/one"):
            os.makedirs(f"{root.dir}/{name}", exist_ok=True)
        for unit in QUIET:
            target = f"{root.dir}/etc/systemd/system/{unit}"
            if not os.path.lexists(target):
                os.symlink("/dev/null", target)
        sh("chroot", root.dir, "systemctl", "enable", "-q", "guest.service", "axiom-mount.service", "docker.service")
        shutil.copy(glob.glob(f"{root.dir}/boot/vmlinuz-*")[0], f"{work}/vmlinuz")
        shutil.copy(glob.glob(f"{root.dir}/boot/initrd.img-*")[0], f"{work}/initrd")


class Machine:
    """One scenario: its own disks, as many boots as it asks for."""

    def __init__(self, work, name, scenario, seed, limit):
        self.work, self.name, self.scenario = work, name, scenario
        self.seed, self.limit = seed, limit
        self.fails, self.oks, self.plugs = [], 0, 0
        self.cuts = []
        self.there = set(SCENARIOS.get(scenario, "ab"))
        self.socket = f"/tmp/axiom-disk-{os.getpid()}-{name}"

    def path(self, end):
        return os.path.join(self.work, f"{self.name}{end}")

    def monitor(self, *lines):
        with socket.socket(socket.AF_UNIX) as link:
            link.connect(self.socket)
            time.sleep(0.1)
            for line in lines:
                link.sendall((line + "\n").encode())
                time.sleep(0.3)

    def drive(self, disk):
        self.plugs += 1
        ident = f"{disk}{self.plugs}"
        self.ids[disk] = ident
        return (
            f"if=none,id=d{ident},file={self.path(disk)}.img,format=raw,cache=unsafe",
            f"usb-storage,bus=x.0,drive=d{ident},id=u{ident},serial={SERIAL[disk]}",
        )

    def boot(self, phase, log):
        """Returns "reboot", "cut" or "done"; None if the machine just ended."""
        self.ids = {}
        accel = "kvm" if os.access("/dev/kvm", os.W_OK) else "tcg,thread=multi"
        words = f"root=/dev/vda1 rw console=ttyS0 scenario={self.scenario} phase={phase} seed={self.seed + phase}"
        if self.scenario == "slow-usb":
            # The disks appear when multipathd runs already, as on fast machines.
            words += " usb-storage.delay_use=16"
        command = f"qemu-system-x86_64 -m 1536 -smp 2 -accel {accel} -cpu max -display none -no-reboot -nic none".split()
        command += ["-kernel", f"{self.work}/vmlinuz", "-initrd", f"{self.work}/initrd", "-append", words]
        command += ["-drive", f"if=virtio,file={self.path('.qcow2')},format=qcow2,cache=unsafe"]
        command += ["-monitor", f"unix:{self.socket},server,nowait", "-device", "qemu-xhci,id=x"]
        command += ["-serial", f"file:{self.path('')}-{phase}.console", "-serial", "stdio"]
        if self.scenario == "defrag":
            command += ["-drive", f"if=virtio,file={self.path('backup.img')},format=raw,cache=unsafe"]
        for disk in sorted(self.there):
            drive, device = self.drive(disk)
            command += ["-drive", drive, "-device", device]
        machine = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        timer = threading.Timer(self.limit, machine.kill)
        timer.start()
        result = None
        for raw in machine.stdout:
            line = raw.decode(errors="replace").strip()
            log.write(line + "\n")
            log.flush()
            word, _, rest = line.partition(" ")
            if word == "OK":
                self.oks += 1
            elif word == "FAIL":
                self.fails.append(f"phase {phase}: {rest}")
            elif word == "DONE":
                result = "done"
            elif word == "HOST":
                result = self.act(machine, *rest.split()) or result
        machine.wait()
        timer.cancel()
        return result

    def act(self, machine, verb, disk=None):
        if verb == "unplug":
            self.there.discard(disk)
            self.monitor(f"device_del u{self.ids[disk]}")
        elif verb == "plug":
            self.there.add(disk)
            drive, device = self.drive(disk)
            self.monitor(f"drive_add 0 {drive}", f"device_add {device}")
        elif verb == "reboot":
            return "reboot"
        elif verb in ("cut", "plugged-cut"):
            if disk:
                self.there.add(disk)
            machine.kill()
            machine.wait()
            self.superblocks()
            return "cut"
        return None

    def superblocks(self):
        """What each disk says at the power cut: which one wins the next mount."""
        for disk in "ab":
            with open(self.path(f"{disk}.img"), "rb") as file:
                file.seek(65536 + 72)
                generation, _, _, log_root = struct.unpack("<4Q", file.read(32))
            self.cuts.append(f"disk {disk}: generation {generation}, log_root {log_root}")

    def kernel(self):
        """What the kernel of each boot said about the disks, also of one that was cut."""
        words = re.compile(r"BTRFS|multipath|I/O error|\] sd |Buffer|Kernel panic|init:|rror")
        for path in sorted(glob.glob(self.path("-*.console"))):
            with open(path, encoding="utf-8", errors="replace") as file:
                lines = [line.rstrip() for line in file if words.search(line)]
            print(f"      == {os.path.basename(path)}")
            print("".join(f"      {line[:200]}\n" for line in lines[-40:]), end="")

    def run(self, clean=None):
        if clean:
            for end in (".qcow2", "a.img", "b.img"):
                sh("cp", "--sparse=always", clean.path(end), self.path(end))
            if size := LARGE.get(self.scenario):
                for disk in "ab":
                    os.truncate(self.path(f"{disk}.img"), size << 20)
                with open(self.path("backup.img"), "wb") as file:
                    file.truncate(1 << 30)
            if self.scenario == "replace":
                with open(self.path("c.img"), "wb") as file:
                    file.truncate(MIB["c"] << 20)
        started = time.time()
        with open(self.path(".log"), "w", encoding="utf-8") as log:
            for phase in range(1, 9):
                result = self.boot(phase, log)
                if result == "done":
                    break
                if result is None:
                    self.fails.append(f"phase {phase}: the machine ended or hung without a result")
                    with open(self.path(f"-{phase}.console"), encoding="utf-8", errors="replace") as file:
                        log.write("the last lines of the console:\n" + "".join(file.readlines()[-45:]))
                    break
        if self.fails:
            print(f"FAIL  {self.scenario} (seed {self.seed}): {'; '.join(self.fails)}")
            self.kernel()
            print("".join(f"      at the cut, {line}\n" for line in self.cuts), end="")
            with open(self.path(".log"), encoding="utf-8") as log:
                print("".join(f"      {line}" for line in log.readlines()[-60:]), flush=True)
        else:
            print(f"ok    {self.scenario} (seed {self.seed}): {self.oks} checks, {time.time() - started:.0f} s", flush=True)
            for end in (".qcow2", "a.img", "b.img", "c.img", "backup.img"):
                if clean and os.path.exists(self.path(end)):
                    os.remove(self.path(end))
        return not self.fails


def main():
    parser = argparse.ArgumentParser(usage=__doc__)
    parser.add_argument("axiom")
    parser.add_argument("--only", default="")
    parser.add_argument("--minutes", type=float, default=0)
    parser.add_argument("--seed", type=int, default=random.randrange(1, 30000))
    parser.add_argument("--base", help="a raw image that has the programs already")
    parser.add_argument("--work", default="target/disk-tests")
    options = parser.parse_args()
    if os.geteuid() != 0:
        sys.exit("Must run as root (loop mount and chroot).")
    # In a mount namespace of its own: elsewhere a service of the host keeps a
    # copy of the mount, and what was written does not reach the image in time.
    if "AXIOM_DISK_TESTS" not in os.environ:
        os.environ.update(AXIOM_DISK_TESTS="1", PYTHONUNBUFFERED="1")
        own = ["unshare", "--mount", "--propagation", "private", sys.executable]
        os.execvp("unshare", own + sys.argv)
    names = [n for n in options.only.split(",") if n] or list(SCENARIOS)
    if unknown := set(names) - set(SCENARIOS):
        sys.exit(f"Unknown: {', '.join(unknown)}. There are: {', '.join(SCENARIOS)}")
    work = os.path.abspath(options.work)
    os.makedirs(work, exist_ok=True)
    end = time.time() + options.minutes * 60
    system = os.path.join(work, "system.img")
    sh("cp", "--sparse=always", options.base or fetch(work), system)
    install(system, work, options.axiom, packages=not options.base)

    clean = Machine(work, "clean", "setup", 1, 400)
    sh("qemu-img", "create", "-q", "-f", "qcow2", "-b", system, "-F", "raw", clean.path(".qcow2"))
    for disk, size in ((d, MIB[d]) for d in "ab"):
        with open(clean.path(f"{disk}.img"), "wb") as file:
            file.truncate(size << 20)
    if not clean.run():
        sys.exit(1)
    chance = random.Random(options.seed)
    print(f"seed {options.seed}", flush=True)
    failed = [n for n in names if not Machine(work, n, n, options.seed, 1500).run(clean)]
    count = len(names)
    while time.time() < end:
        name, seed = chance.choice([n for n in names if n != "boot"] or names), chance.randrange(1, 30000)
        count += 1
        if not Machine(work, f"{count}-{name}", name, seed, 1500).run(clean):
            failed.append(f"{name} (seed {seed})")
    print(f"{count} runs, {len(failed)} failed{': ' if failed else ''}{', '.join(failed)}")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
