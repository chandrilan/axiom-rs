#!/usr/bin/env python3
"""A server is lost and comes back from its backup, in virtual machines (V-398).

A real Debian on a Btrfs root makes a backup with AXIOM. A live system then
restores it with `axiom restore system` onto an empty disk, and that disk has
to start by the firmware alone, with everything on it. Once from Borg after a
total loss, once from Borg with the data disk left, and once from the copy on
the data disk (V-421). Before that the running server goes back to a system
snapshot (V-397).

A second server has more subvolumes, as a converted installation does (V-455):
`@docker`, `@containerd`, `@axiom`, `@log`, `@swap`. It goes back to a snapshot
and is restored after a total loss and from the copy.

Needs root (loop mount, chroot), qemu-system-x86, qemu-utils, ovmf, fdisk,
and /dev/kvm to be quick (without it an hour or more).

Usage: sudo scripts/restore-tests.py AXIOM [--work DIR]
"""

import argparse
import importlib.util
import os
import shutil
import struct
import subprocess
import sys
import threading
import time

sys.dont_write_bytecode = True
_spec = importlib.util.spec_from_file_location("disks", os.path.join(os.path.dirname(__file__), "disk-tests.py"))
disks = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(disks)
sh = disks.sh

FIRMWARE = "/usr/share/OVMF/OVMF_CODE_4M.fd"
VARIABLES = "/usr/share/OVMF/OVMF_VARS_4M.fd"
PACKAGES = "btrfs-progs borgbackup dosfstools fdisk rsync grub2-common grub-efi-amd64-bin"

CONFIG = """CONFIG_VERSION = 1
ROLES = ["service-node"]
HOSTNAME = "vm"
EMAIL_ADDRESS = "nobody@example.org"
MATRIX_URL = "http://127.0.0.1:8099"
MATRIX_ROOM_INFO = "!info:example.org"
MATRIX_ROOM_ALERT = "!alert:example.org"
BORG_REPO = "/mnt/data-backup/server-backup/borg"
AIO_ENABLED = false

[backup]
targets = ["/opt/docker/web", "/mnt/data-raid/photos", "/etc", "/root"]

[healthcheck]
urls = ["http://127.0.0.1:5000/"]

[[compose]]
file = "/opt/docker/web/compose.yml"
"""

UNIT = """[Unit]
After=local-fs.target swap.target
RequiresMountsFor=/mnt/data-backup /mnt/data-raid
[Service]
Type=oneshot
ExecStart=/root/guest.sh
StandardOutput=append:/dev/ttyS1
StandardError=append:/dev/ttyS1
TimeoutStartSec=infinity
[Install]
WantedBy=multi-user.target
"""

# What a converted installation mounts beside `@` and `@home` (V-455).
MORE = {
    "@docker": "/var/lib/docker",
    "@containerd": "/var/lib/containerd",
    "@axiom": "/var/lib/axiom",
    "@log": "/var/log",
    "@swap": "/swap",
}

# The role of a machine is the serial number of its mainboard; `.more` behind it
# names the server with more subvolumes.
GUEST = r"""#!/bin/bash
ROLE=$(cat /sys/class/dmi/id/product_serial)
MORE=
case $ROLE in *.more) ROLE=${ROLE%.more} MORE="@MORE@" ;; esac
export BORG_PASSPHRASE=throwaway PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
ok() { echo "OK $*"; }
bad() { echo "FAIL $*"; }
check() { local text=$1; shift; if "$@"; then ok "$text"; else bad "$text"; fi; }
no() { ! "$@"; }
note() { echo "NOTE [$(cut -d. -f1 /proc/uptime)s] $*"; }
show() { sed 's/^/NOTE /'; }
# run TEXT COMMAND...: shows the output only when it fails.
run() { local text=$1; shift; if "$@" >/tmp/run.log 2>&1; then ok "$text"; else bad "$text"; tail -n 30 /tmp/run.log | show; fi; }
# Every subvolume of MORE is mounted where it belongs.
subvolumes() { local part; for part in $MORE; do findmnt -no SOURCE ${part#*:} | grep -q "\[/${part%:*}\]" || return 1; done; }
done_() { echo DONE; sync; systemctl poweroff --no-block; exit 0; }
PART_ESP=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
PART_LINUX=0FC63DAF-8483-4772-8E79-3D69D8477DE4
DATA=/mnt/data-raid BACKUP=/mnt/data-backup SUMS=/mnt/data-backup/sums

# Files whose content must come back.
files() { find /etc/marker /root/marker /var/lib/axiom/marker /home/someone /opt/docker/web /var/lib/marker /var/lib/machines-test $DATA/photos -type f -print0 | sort -z | xargs -0 md5sum; }

case $ROLE in
build)
  # A server with a Btrfs root on /dev/vdb, from this system.
  note "partitioning"
  printf 'label: gpt\nsize=256M, type=%s\ntype=%s\n' $PART_ESP $PART_LINUX | sfdisk -q /dev/vdb || bad sfdisk
  udevadm settle
  mkfs.vfat /dev/vdb1 >/dev/null && mkfs.btrfs -q -f /dev/vdb2 && mkfs.ext4 -q -F /dev/vdc && mkfs.btrfs -q -f /dev/vdd || bad mkfs
  udevadm settle
  mkdir -p /mnt/new && mount /dev/vdb2 /mnt/new && btrfs subvolume create /mnt/new/@ >/dev/null && btrfs subvolume create /mnt/new/@home >/dev/null && umount /mnt/new
  mount -o subvol=@ /dev/vdb2 /mnt/new && mkdir /mnt/new/home && mount -o subvol=@home /dev/vdb2 /mnt/new/home
  mount -o subvolid=5 /dev/vdb2 /mnt/top --mkdir
  for part in $MORE; do
    btrfs subvolume create /mnt/top/${part%:*} >/dev/null && mount --mkdir -o subvol=${part%:*} /dev/vdb2 /mnt/new${part#*:} || bad "the subvolume ${part%:*}"
  done
  umount /mnt/top
  # As AXIOM makes its folder; a new subvolume is open to all.
  [ -z "$MORE" ] || chmod 700 /mnt/new/var/lib/axiom
  note "copying the system"
  run "the system is copied" cp -ax / /mnt/new/
  rm -rf /mnt/new/mnt/new
  mkdir -p /mnt/new/boot/efi /mnt/new$DATA /mnt/new$BACKUP
  mount /dev/vdb1 /mnt/new/boot/efi
  id() { blkid -s UUID -o value "$1"; }
  cat >/mnt/new/etc/fstab <<FSTAB
UUID=$(id /dev/vdb2) / btrfs defaults,subvol=@ 0 0
UUID=$(id /dev/vdb2) /home btrfs defaults,subvol=@home 0 0
UUID=$(id /dev/vdb1) /boot/efi vfat umask=0077 0 1
UUID=$(id /dev/vdc) $BACKUP ext4 defaults,nofail 0 2
UUID=$(id /dev/vdd) $DATA btrfs defaults,nofail 0 0
FSTAB
  for part in $MORE; do echo "UUID=$(id /dev/vdb2) ${part#*:} btrfs defaults,subvol=${part%:*} 0 0" >>/mnt/new/etc/fstab; done
  for d in dev sys; do mount --rbind /$d /mnt/new/$d; mount --make-rslave /mnt/new/$d; done
  mount -t proc proc /mnt/new/proc; mount -t tmpfs tmpfs /mnt/new/run
  note "boot loader"
  run "initramfs" chroot /mnt/new update-initramfs -u -k all
  run "grub" chroot /mnt/new grub-install --target=x86_64-efi --efi-directory=/boot/efi --removable --no-nvram
  run "grub.cfg" chroot /mnt/new update-grub
  umount -R /mnt/new
  done_ ;;
server)
  # The life of the server before it is lost.
  check "it runs on the subvolume @" grep -q '\[/@\]' <(findmnt -no SOURCE /)
  check "the disks are mounted" bash -c "findmnt -n $DATA >/dev/null && findmnt -n $BACKUP >/dev/null"
  check "the subvolumes of this server are mounted" subvolumes
  { [ -n "$MORE" ] || btrfs subvolume create /swap >/dev/null; } && btrfs filesystem mkswapfile --size 64m /swap/file >/dev/null && swapon /swap/file && echo "/swap/file none swap sw 0 0" >>/etc/fstab || bad swapfile
  btrfs subvolume create /var/lib/machines-test >/dev/null
  mkdir -p /etc/axiom /home/someone /opt/docker/web/data $DATA/photos /var/log/own/deep /var/lib/axiom
  chown 33:33 /var/log/own
  for f in /etc/marker /root/marker /var/lib/axiom/marker /home/someone/a /opt/docker/web/compose.yml /opt/docker/web/data/b /var/lib/marker /var/lib/machines-test/c $DATA/photos/d; do head -c 200000 /dev/urandom >$f; done
  chown -R 1234:1234 /home/someone
  printf 'services:\n  web:\n    image: x\n' >/opt/docker/web/compose.yml
  files >$SUMS
  systemctl enable -q axiom-tick.timer axiom-monitor.timer
  run "axiom setup" axiom setup
  mkdir -p $BACKUP/server-backup; run "borg init" borg init --encryption=repokey $BACKUP/server-backup/borg
  run "the configuration is valid" axiom check --config
  run "the backup" axiom backup run
  check "there is a copy of the system on the data disk" ls $DATA/.axiom-system/*/manifest.json
  echo more >/etc/marker.second && sleep 1
  run "a second backup" axiom backup run
  check "two copies are kept" test "$(ls $DATA/.axiom-system/*/manifest.json | wc -l)" = 2
  check "one snapshot stays for the difference" test "$(ls /.axiom-copy/*/manifest.json | wc -l)" = 1
  check "only the difference was sent" no grep -rq "sending all of it" /var/log/axiom
  check "the copy succeeded" no grep -rq "copy of the system on the data disk failed" /var/log/axiom
  cat /tmp/run.log | show; grep -rh -i -E "system" /var/lib/axiom/incident* /var/log/axiom | grep -v "added settings" | tail -n 20 | show
  run "the record is written" test -s /var/lib/axiom/system-layout.json
  borg list --short $BACKUP/server-backup/borg | show
  check "there is an archive of the system" grep -q -- -system-disk <(borg list --short $BACKUP/server-backup/borg)
  # What happens after the backup: on the data disk it must survive.
  echo newer >$DATA/photos/after-the-backup
  done_ ;;
rollback)
  # The way back after a broken update (V-397).
  echo old >/etc/marker.system
  run "a system snapshot" axiom snapshot create
  NAME=$(axiom snapshot list | sed -n 's/^  \([0-9].*\)/\1/p' | tail -n 1)
  check "it is listed" test -n "$NAME"
  echo new >/etc/marker.system
  mkdir -p /var/lib/docker
  echo new >/opt/docker/web/data/after; echo new >/var/lib/docker/after; echo new >/var/lib/machines-test/after
  if axiom snapshot rollback "$NAME" <<<"$NAME" >/tmp/back.log 2>&1; then ok "going back succeeds"; else bad "going back succeeds"; fi
  show </tmp/back.log
  done_ ;;
check-rollback)
  check "it runs on the subvolume @" grep -q '\[/@\]' <(findmnt -no SOURCE /)
  check "the system is the old one" grep -q old /etc/marker.system
  check "the subvolumes of this server are mounted" subvolumes
  check "data of a service is kept" grep -q new /opt/docker/web/data/after
  check "data of Docker is kept" grep -q new /var/lib/docker/after
  check "the nested subvolume is one still" btrfs subvolume show /var/lib/machines-test
  check "with what was written to it" grep -q new /var/lib/machines-test/after
  check "the swap file is in use" grep -q /swap/file /proc/swaps
  check "every file of before is back" diff <(files | grep -v /after) $SUMS
  check "the replaced system is listed" grep -q replaced- <(axiom snapshot list)
  run "the next snapshot" axiom snapshot create
  run "the next backup" axiom backup run
  check "its copy of the system succeeds" no grep -rq "copy of the system on the data disk failed" /var/log/axiom
  check "and sends only the difference" no grep -rq "sending all of it" /var/log/axiom
  done_ ;;
total|disk-only|from-copy)
  # The live system. /dev/vdb is the empty disk, /dev/vdc holds the backup.
  mkdir -p /mnt/repo && mount /dev/vdc /mnt/repo || bad "the backup disk"
  extra=() from=(--repo /mnt/repo/server-backup/borg)
  if [ $ROLE = total ]; then
    mkfs.btrfs -q -f /dev/vdd || bad mkfs
    extra=(--data $DATA=/dev/vdd)
  fi
  if [ $ROLE = from-copy ]; then
    unset BORG_PASSPHRASE
    mkdir -p /mnt/copy && mount /dev/vdd /mnt/copy || bad "the data disk"
    from=(--copy /mnt/copy)
  fi
  note "restoring"
  if echo wrong | axiom restore system --disk /dev/vdb "${from[@]}" "${extra[@]}" >/tmp/no.log 2>&1; then bad "a wrong answer is refused"; else ok "a wrong answer is refused"; fi
  check "and nothing was written" no blkid /dev/vdb
  check "the live system disk is refused" grep -q "is mounted" <(axiom restore system --disk /dev/vda "${from[@]}" "${extra[@]}" --yes 2>&1)
  check "the backup disk is refused" grep -q "is mounted\|backup lies on it\|it holds" <(axiom restore system --disk /dev/vdc "${from[@]}" "${extra[@]}" --yes 2>&1)
  echo /dev/vdb | axiom restore system --disk /dev/vdb "${from[@]}" "${extra[@]}" 2>&1 | tee /tmp/restore.log | show
  check "the restore succeeds" test "${PIPESTATUS[1]}" = 0
  check "nothing is left mounted" no grep -q axiom-restore /proc/mounts
  done_ ;;
check-total|check-disk-only|check-from-copy)
  # The restored disk, started by the firmware alone.
  check "it runs on the subvolume @" grep -q '\[/@\]' <(findmnt -no SOURCE /)
  check "/home is the subvolume @home" grep -q '\[/@home\]' <(findmnt -no SOURCE /home)
  check "the subvolumes of this server are mounted" subvolumes
  [ -z "$MORE" ] || check "Docker's folders keep their mode" test "$(stat -c %a /var/lib/docker /var/lib/containerd | tr '\n' ' ')" = "710 711 "
  check "the data disk is mounted" findmnt -n $DATA
  check "the backup disk is mounted" findmnt -n $BACKUP
  check "the EFI partition is mounted" findmnt -n /boot/efi
  check "the swap file is in use" grep -q /swap/file /proc/swaps
  check "the nested subvolume is one again" btrfs subvolume show /var/lib/machines-test
  check "every file is back" diff <(files | grep -v after-the-backup) $SUMS
  check "owners are kept" test "$(stat -c %u /home/someone/a)" = 1234
  check "the folders below /var/log are there" test "$(stat -c %u /var/log/own)" = 33 -a -d /var/log/own/deep
  check "AXIOM does not run by itself yet" no systemctl is-enabled -q axiom-tick.timer
  if [ $ROLE != check-total ]; then
    check "what the data disk held is untouched" grep -q newer $DATA/photos/after-the-backup
  else
    check "the new data disk holds the backup" test ! -e $DATA/photos/after-the-backup
  fi
  systemctl --failed --no-legend | show
  run "the next backup runs" axiom backup run
  grep -rh "copy of the system\|sending only" /var/log/axiom | cut -c1-600 | show
  check "and its copy of the system succeeds" no grep -rq "copy of the system on the data disk failed" /var/log/axiom
  done_ ;;
*) bad "no role $ROLE"; done_ ;;
esac
"""


class Failed(Exception):
    pass


def prepare(work, axiom):
    """The image that is the live system, and the source of the server."""
    image = disks.fetch(work)
    sh("truncate", "-s", "6G", image)
    sh("sfdisk", "-q", "--no-reread", "-N", "1", image, input=", +\n", text=True)
    with open(image, "rb") as file:
        file.seek(1024)
        start, end = struct.unpack("<QQ", file.read(128)[32:48])
    loop = subprocess.run(
        ["losetup", "-f", "--show", "-o", str(start * 512), "--sizelimit", str((end - start + 1) * 512), image],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    try:
        subprocess.run(["e2fsck", "-fy", loop], check=False, stdout=subprocess.DEVNULL)
        sh("resize2fs", loop, stdout=subprocess.DEVNULL)
    finally:
        sh("losetup", "-d", loop)
    # On a busy machine the device goes a moment later, and the mount below
    # refuses to overlap it.
    for _ in range(60):
        if not subprocess.run(["losetup", "-j", image], capture_output=True, text=True, check=True).stdout:
            break
        time.sleep(0.5)
    with disks.Mounted(image, work) as root:
        for name in ("proc", "sys", "dev"):
            sh("mount", "--rbind", f"/{name}", f"{root.dir}/{name}")
            sh("mount", "--make-rslave", f"{root.dir}/{name}")
        resolv = f"{root.dir}/etc/resolv.conf"
        os.rename(resolv, resolv + ".kept")
        shutil.copy("/etc/resolv.conf", resolv)
        root.write("usr/sbin/policy-rc.d", "#!/bin/sh\nexit 101\n", 0o755)
        env = {**os.environ, "DEBIAN_FRONTEND": "noninteractive"}
        sh("chroot", root.dir, "apt-get", "update", "-qq", env=env)
        sh("chroot", root.dir, *f"apt-get install -y -qq --no-install-recommends {PACKAGES}".split(), env=env)
        os.remove(f"{root.dir}/usr/sbin/policy-rc.d")
        os.rename(resolv + ".kept", resolv)
        shutil.copy(axiom, f"{root.dir}/usr/local/bin/axiom")
        os.chmod(f"{root.dir}/usr/local/bin/axiom", 0o755)
        root.write("etc/machine-id", "0123456789abcdef0123456789abcdef\n", 0o444)
        root.write("etc/hostname", "vm\n")
        root.write("etc/axiom/config.toml", CONFIG, 0o600)
        root.write("etc/axiom/secrets.toml", 'BORG_PASSPHRASE = "throwaway"\nMATRIX_TOKEN = "throwaway"\n', 0o600)
        for name in ("tick", "monitor"):
            root.write(f"etc/systemd/system/axiom-{name}.service", "[Service]\nType=oneshot\nExecStart=/bin/true\n")
            root.write(f"etc/systemd/system/axiom-{name}.timer", "[Timer]\nOnActiveSec=1d\n[Install]\nWantedBy=timers.target\n")
        root.write("usr/local/bin/docker", disks.DOCKER, 0o755)
        root.write("usr/bin/mail", disks.MAIL, 0o755)
        root.write("etc/systemd/system/guest.service", UNIT)
        root.write("root/guest.sh", GUEST.replace("@MORE@", " ".join(f"{k}:{v}" for k, v in MORE.items())), 0o755)
        for unit in disks.QUIET:
            target = f"{root.dir}/etc/systemd/system/{unit}"
            if not os.path.lexists(target):
                os.symlink("/dev/null", target)
        sh("chroot", root.dir, "systemctl", "enable", "-q", "guest.service")
        for kind, name in (("vmlinuz-*", "vmlinuz"), ("initrd.img-*", "initrd")):
            found = sorted(disks.glob.glob(f"{root.dir}/boot/{kind}"))[-1]
            shutil.copy(found, os.path.join(work, name))
    return image


def boot(work, role, drives, live=None, limit=3600):
    """One machine until it powers off. `live` is the image whose system is
    started directly; without it the firmware has to find one on the first
    drive."""
    variables = os.path.join(work, f"{role}.vars")
    shutil.copy(VARIABLES, variables)
    accel = "kvm" if os.access("/dev/kvm", os.W_OK) else "tcg,thread=multi"
    command = f"qemu-system-x86_64 -machine q35 -m 3072 -smp 4 -accel {accel} -cpu max -display none -no-reboot -nic none".split()
    command += ["-drive", f"if=pflash,format=raw,readonly=on,file={FIRMWARE}"]
    command += ["-drive", f"if=pflash,format=raw,file={variables}"]
    command += ["-smbios", f"type=1,serial={role}"]
    if live:
        command += ["-kernel", f"{work}/vmlinuz", "-initrd", f"{work}/initrd", "-append", "root=/dev/vda1 rw console=ttyS0"]
        drives = [live, *drives]
    for drive in drives:
        command += ["-drive", f"if=virtio,format={'qcow2' if drive.endswith('.qcow2') else 'raw'},cache=unsafe,file={drive}"]
    console = os.path.join(work, f"{role}.console")
    command += ["-serial", f"file:{console}", "-serial", "stdio"]
    started = time.time()
    print(f"--- {role}", flush=True)
    machine = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    timer = threading.Timer(limit, machine.kill)
    timer.start()
    fails, finished = [], False
    for raw in machine.stdout:
        line = raw.decode(errors="replace").rstrip()
        print(f"    {line}", flush=True)
        if line.startswith("FAIL "):
            fails.append(line[5:])
        finished = finished or line == "DONE"
    machine.wait()
    timer.cancel()
    print(f"    ({time.time() - started:.0f} s)", flush=True)
    if not finished:
        with open(console, encoding="utf-8", errors="replace") as file:
            print("".join(file.readlines()[-60:]))
        fails.append("the machine ended or hung without a result")
    if fails:
        raise Failed(f"{role}: {'; '.join(fails)}")


def main():
    parser = argparse.ArgumentParser(usage=__doc__)
    parser.add_argument("axiom")
    parser.add_argument("--work", default="target/restore-tests")
    options = parser.parse_args()
    if os.geteuid() != 0:
        sys.exit("Must run as root (loop mount and chroot).")
    if "AXIOM_RESTORE_TESTS" not in os.environ:
        os.environ.update(AXIOM_RESTORE_TESTS="1", PYTHONUNBUFFERED="1")
        own = ["unshare", "--mount", "--propagation", "private", sys.executable]
        os.execvp("unshare", own + sys.argv)
    work = os.path.abspath(options.work)
    os.makedirs(work, exist_ok=True)
    base = prepare(work, os.path.abspath(options.axiom))

    def path(name):
        return os.path.join(work, name)

    def empty(name, size):
        if os.path.exists(path(name)):
            os.remove(path(name))
        sh("truncate", "-s", size, path(name))
        return path(name)

    def live():
        """A fresh overlay, so that the image stays as it was built."""
        overlay = path("live.qcow2")
        sh("qemu-img", "create", "-q", "-f", "qcow2", "-b", base, "-F", "raw", overlay)
        return overlay

    def copy(source, name):
        sh("cp", "--sparse=always", source, path(name))
        return path(name)

    def server_and_losses(more):
        """A server, its way back to a snapshot and its losses."""

        def run(role, drives, **options):
            boot(work, role + more, drives, **options)

        server, backup, data = empty("server.img", "6G"), empty("backup.img", "3G"), empty("data.img", "4G")
        run("build", [server, backup, data], live=live())
        run("server", [server, backup, data])
        # The way back to a snapshot, on copies.
        disks_of = [copy(server, "rollback.img"), copy(backup, "backup-rollback.img"), copy(data, "data-rollback.img")]
        run("rollback", disks_of)
        run("check-rollback", disks_of)
        # The system disk and the data disk are gone, the backup disk is left.
        target, new_data = empty("total.img", "7G"), empty("new-data.img", "4G")
        kept = copy(backup, "backup-total.img")
        run("total", [target, kept, new_data], live=live())
        run("check-total", [target, kept, new_data])
        # Only the system disk is gone. The way through Borg is the same as
        # above, so the second server leaves it out.
        if not more:
            target = empty("disk-only.img", "7G")
            kept, old_data = copy(backup, "backup-disk.img"), copy(data, "data-disk.img")
            run("disk-only", [target, kept, old_data], live=live())
            run("check-disk-only", [target, kept, old_data])
        # The same from the copy on the data disk, without the repository.
        target = empty("from-copy.img", "7G")
        kept, old_data = copy(backup, "backup-copy.img"), copy(data, "data-copy.img")
        run("from-copy", [target, kept, old_data], live=live())
        run("check-from-copy", [target, kept, old_data])

    try:
        server_and_losses("")
        server_and_losses(".more")
    except Failed as failed:
        print(f"FAIL  {failed}")
        sys.exit(1)
    print("ok    both servers came back")


if __name__ == "__main__":
    main()
