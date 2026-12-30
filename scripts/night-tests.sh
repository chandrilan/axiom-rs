#!/usr/bin/env bash
# A "bad night" with the real programs (V-480): the whole night (backup, updates
# with a new image) while jobs and the monitor run at once and the disk is kept
# busy; then each with one disturbance. After every night: no service stands
# longer than needed, no message is lost, the next night cleans up.
# Every incident of a real night adds its case here.
#
# ONLY for a machine that is thrown away afterwards, like real-tests.sh. Needs
# systemd, Docker with Compose, Borg 1, rsync, btrfs-progs, dmsetup, iptables.
# Usage: AXIOM_REAL_TESTS=throwaway-machine scripts/night-tests.sh PATH_TO_AXIOM
set -uo pipefail
here=$(dirname "$(readlink -f "$0")")
. "$here/test-lib.sh"
[[ -x "${1:-}" ]] || { echo "Usage: $0 PATH_TO_AXIOM" >&2; exit 2; }
install -m 0755 "$1" /usr/local/bin/axiom

IMAGE=localhost:5000/web:latest
STATE=/var/lib/axiom
# So long a service may stand in a night: it stands for the snapshot and for a
# new image only, not while Borg reads.
STANDS=180

# --- the machine ------------------------------------------------------------
say "Setup"
# The monitor is quiet for ten minutes after a boot.
up=$(cut -d. -f1 /proc/uptime)
((up < 610)) && { echo "  wait  $((610 - up)) s for the end of the boot grace"; sleep $((610 - up)); }

# The backup disk behind device-mapper, so that it can vanish as a USB disk does.
truncate -s 3G "$WORK/backup.img" && mkfs.ext4 -q -m 0 "$WORK/backup.img"
loop=$(losetup -f --show "$WORK/backup.img")
sectors=$(blockdev --getsz "$loop")
dmsetup create night-backup --table "0 $sectors linear $loop 0" || exit 1
mkdir -p /mnt/data-backup /mnt/data-raid /opt/docker
mount /dev/mapper/night-backup /mnt/data-backup
mount -t tmpfs tmpfs /mnt/data-raid
# The services on Btrfs: they stand only as long as a snapshot takes.
truncate -s 3G "$WORK/stacks.img" && mkfs.btrfs -q "$WORK/stacks.img" || exit 1
mount -o loop "$WORK/stacks.img" /opt/docker
btrfs subvolume create "$STACK" >/dev/null && btrfs subvolume create /opt/docker/side >/dev/null || exit 1

cat > "$WORK/matrix.py" <<'PY'
import http.server, json, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_PUT(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        with open(sys.argv[1], "a") as f:
            f.write("MESSAGE " + body["body"].replace("\n", " | ") + "\n")
        self.send_response(200); self.end_headers(); self.wfile.write(b'{"event_id":"$1"}')
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", 8099), H).serve_forever()
PY
: > "$WORK/matrix.log"
python3 "$WORK/matrix.py" "$WORK/matrix.log" & matrix=$!
# The health check asks a local service: a network that drops leaves it there.
python3 -m http.server --bind 127.0.0.1 --directory "$WORK" 8098 >/dev/null 2>&1 & web_up=$!

fetch() {
  local try from
  for try in 1 2 3 4 5; do
    for from in public.ecr.aws/docker/library mirror.gcr.io/library docker.io/library; do
      docker pull -q "$from/$1" >/dev/null && docker tag "$from/$1" "$2" && return 0
    done
    sleep $((try * 15))
  done
  return 1
}
fetch registry:2 local/registry && fetch busybox:stable local/busybox || exit 1
# Built here, so that no Docker cleanup of an update run removes the base (V-658).
printf 'FROM local/busybox\nLABEL kept=base\n' | docker build -q -t local/busybox - >/dev/null || exit 1
docker run -d --name registry -p 127.0.0.1:5000:5000 --restart always local/registry >/dev/null || exit 1
good='["sh","-c","trap exit TERM; while :; do sleep 1; done"]'
# build VERSION: a new image in the registry, so that the night has an update.
build() {
  printf 'FROM local/busybox\nRUN echo %s > /version\nCMD %s\n' "$1" "$good" |
    docker build -q -t "$IMAGE" - >/dev/null && docker push -q "$IMAGE" >/dev/null
}
build 0 || exit 1
for name in web side; do
  dir=/opt/docker/$name
  mkdir -p "$dir/data"
  cat > "$dir/compose.yml" <<YML
services:
  $name:
    image: $IMAGE
    container_name: $name
    restart: always
    volumes: ["$dir/data:/data"]
YML
  echo "precious $name" > "$dir/data/file.txt"
  docker compose -f "$dir/compose.yml" up -d >/dev/null 2>&1 || exit 1
done

mkdir -p "$(dirname "$REPO")" && borg init -e repokey "$REPO" 2>/dev/null || exit 1
axiom setup --role service-node > "$WORK/setup.log" 2>&1 || { cat "$WORK/setup.log"; exit 1; }
cat > /etc/axiom/config.toml <<TOML
CONFIG_VERSION = 1
ROLES = ["service-node"]
HOSTNAME = "$(hostname)"
EMAIL_ADDRESS = "nobody@example.org"
MATRIX_URL = "http://127.0.0.1:8099"
MATRIX_ROOM_INFO = "!info:example.org"
MATRIX_ROOM_ALERT = "!alert:example.org"
AIO_ENABLED = false
BORG_REPO = "$REPO"

[healthcheck]
urls = ["http://127.0.0.1:8098/"]

[[service]]
name = "web"
compose = "$STACK/compose.yml"
paths = ["$STACK"]

[[service]]
name = "side"
compose = "/opt/docker/side/compose.yml"
paths = ["/opt/docker/side"]
TOML
printf 'BORG_PASSPHRASE = "%s"\nMATRIX_TOKEN = "throwaway-token"\n' "$BORG_PASSPHRASE" > /etc/axiom/secrets.toml
chmod 600 /etc/axiom/*.toml
hold_packages
check "the configuration is valid" run validate axiom check --config

# --- what a night is made of ------------------------------------------------
busy_pids=()
# The disk and the processors are kept busy.
busy() {
  (while :; do dd if=/dev/urandom of="$WORK/busy.bin" bs=1M count=600 conv=fdatasync status=none 2>/dev/null; done) & busy_pids+=($!)
  (while :; do cat "$WORK/stacks.img" >/dev/null 2>&1; done) & busy_pids+=($!)
  for _ in $(seq $(($(nproc) / 2))); do (while :; do :; done) & busy_pids+=($!); done
}
calm() { kill "${busy_pids[@]}" 2>/dev/null; wait "${busy_pids[@]}" 2>/dev/null; busy_pids=(); pkill -f "of=$WORK/busy.bin"; rm -f "$WORK/busy.bin"; }
# The monitor and the other jobs, over and over, while the night runs.
beside() {
  while [[ -e $WORK/night.on ]]; do
    for job in "monitor run" "storage balance" "status" "history" "health run" "backup coverage" "storage scrub" "boot recover"; do
      [[ -e $WORK/night.on ]] || break
      # shellcheck disable=SC2086
      timeout 600 axiom $job >>"$WORK/beside.log" 2>&1
    done
    sleep 3
  done
}
night_pid=
# night_starts NAME: the new image, the busy disk, the night and its companions.
night_starts() {
  night=$1; version=$((${version:-0} + 1))
  build "$version" || bad "the image of the night cannot be built"
  head -c 300M /dev/urandom > "$STACK/data/big.bin"
  : > "$WORK/matrix.log"; : > "$WORK/beside.log"
  docker events --filter container=web --filter container=side --filter event=die --filter event=start \
    --format '{{.TimeNano}} {{.Actor.Attributes.name}} {{.Action}}' >"$WORK/$night.events" & events=$!
  # A unit of the runner that failed would block the updates.
  systemctl reset-failed
  busy
  touch "$WORK/night.on"
  beside & beside_pid=$!
  setsid axiom nightly >"$WORK/$night.log" 2>&1 & night_pid=$!
}
# Until Borg is writing; it is frozen there, so that the disturbance falls into it.
borg_frozen() {
  for _ in $(seq 3000); do
    pkill -STOP -f 'borg.* create ' && return 0
    kill -0 "$night_pid" 2>/dev/null || break
    sleep 0.1
  done
  bad "Borg never ran in the night $night"; return 1
}
borg_goes_on() { pkill -CONT -f 'borg.* create '; }
night_ends() {
  wait "$night_pid"; night_status=$?
  printf '  ran   axiom nightly (exit %s)\n' "$night_status"
  rm -f "$WORK/night.on"; wait "$beside_pid"
  calm
}
# The longest time a service stood, in seconds; one that stays down counts until now.
longest() {
  awk -v now="$(date +%s%N)" '
    $3 == "die" && !($2 in down) { down[$2] = $1 }
    $3 == "start" && ($2 in down) { t = $1 - down[$2]; if (t > max) max = t; delete down[$2] }
    END { for (n in down) { t = now - down[n]; if (t > max) max = t }; printf "%d", max / 1e9 }' "$1"
}
both_run() {
  local name
  for name in web side; do
    for _ in $(seq 60); do [[ $(docker inspect -f '{{.State.Status}}' "$name" 2>/dev/null) == running ]] && break; sleep 1; done
    [[ $(docker inspect -f '{{.State.Status}}' "$name" 2>/dev/null) == running ]] || return 1
  done
}
# Everything AXIOM could not deliver goes out once the way is there again.
all_delivered() {
  axiom monitor run >>"$WORK/after.log" 2>&1
  [[ -z $(ls -A "$STATE/undelivered" 2>/dev/null) ]]
}
said() { grep -qF -- "$1" "$WORK/matrix.log"; }
quiet_log() { ! grep -qE 'database is locked|panicked at' "$WORK/$night.log" "$WORK/beside.log" /var/log/axiom/axiom.log; }
# after NAME: what holds after every night, whatever happened in it.
after() {
  kill "$events" 2>/dev/null; wait "$events" 2>/dev/null
  : >"$WORK/after.log"
  check "$night: both services run" both_run
  local stood
  stood=$(longest "$WORK/$night.events")
  check "$night: no service stood longer than $STANDS s (longest $stood s)" test "$stood" -le $STANDS
  check "$night: no run is left unfinished" test ! -e "$STATE/active-run"
  check "$night: every message was delivered" all_delivered
  check "$night: no lost history, no crash" quiet_log
}
# The newest archive; their number says nothing, as pruning keeps one a day.
newest() { borg list --last 1 --format '{id}' "$REPO"; }
# The night after, without any disturbance: it needs no help.
next_night() {
  local before
  before=$(newest)
  night_starts "$1-next"; night_ends
  check "$night: the night succeeds" test "$night_status" = 0
  check "$night: it wrote an archive" test "$(newest)" != "$before"
  check "$night: it reported" said "AXIOM nightly run"
  check "$night: the new image runs" test "$(docker exec web cat /version 2>/dev/null)" = "$version"
  after
  [[ $failed -eq ${failed_before:-0} ]] || { tail -n 60 "$WORK/$night.log"; tail -n 40 "$WORK/beside.log"; }
  failed_before=$failed
}
report() { [[ $failed -eq ${failed_before:-0} ]] || { echo "--- $night"; tail -n 60 "$WORK/$night.log"; tail -n 40 "$WORK/beside.log"; cut -c1-400 "$WORK/matrix.log"; }; failed_before=$failed; }

# --- the nights -------------------------------------------------------------
say "1. A whole night while the disk is busy"
night_starts busy; night_ends
check "$night: the night succeeds" test "$night_status" = 0
check "$night: it reported" said "AXIOM nightly run"
check "$night: the new image runs" test "$(docker exec web cat /version 2>/dev/null)" = "$version"
after; report
next_night busy

say "2. Docker restarts while Borg reads"
night_starts docker
borg_frozen && { systemctl restart docker; borg_goes_on; }
night_ends
after; report
next_night docker

say "3. The network drops: no registry, no Matrix"
night_starts network
if borg_frozen; then
  iptables -I OUTPUT -p tcp -d 127.0.0.1 -m multiport --dports 5000,8099 -j DROP
  borg_goes_on
fi
night_ends
iptables -D OUTPUT -p tcp -d 127.0.0.1 -m multiport --dports 5000,8099 -j DROP
check "$night: the report was kept, not lost" test -n "$(ls -A $STATE/undelivered 2>/dev/null)"
after
check "$night: the report arrives afterwards" said "AXIOM nightly run"
report
next_night network

say "4. The backup disk vanishes while Borg writes"
night_starts vanish
if borg_frozen; then
  dmsetup suspend --noflush night-backup && dmsetup load night-backup --table "0 $sectors error" && dmsetup resume night-backup
  borg_goes_on
fi
night_ends
check "$night: the night does not report success" test "$night_status" != 0
after
check "$night: a message says that the backup failed" said "backup failed"
report
# What the operator does: the disk is back, unmounted, checked and mounted.
umount /mnt/data-backup || { bad "the vanished disk cannot be unmounted"; umount -l /mnt/data-backup; }
dmsetup suspend night-backup && dmsetup load night-backup --table "0 $sectors linear $loop 0" && dmsetup resume night-backup
e2fsck -fy /dev/mapper/night-backup >/dev/null 2>&1
mount /dev/mapper/night-backup /mnt/data-backup || bad "the disk cannot be mounted again"
next_night vanish

say "5. The backup disk fills while Borg writes"
night_starts full
if borg_frozen; then
  fallocate -l "$(df --output=avail -B1 /mnt/data-backup | tail -1)" /mnt/data-backup/filler
  borg_goes_on
fi
night_ends
check "$night: the night does not report success" test "$night_status" != 0
after
check "$night: a message says that the backup failed" said "backup failed"
report
rm -f /mnt/data-backup/filler
next_night full

say "6. The night is killed while Borg reads (power cut)"
night_starts killed
if borg_frozen; then
  kill -KILL -- "-$night_pid"; pkill -KILL -f 'borg.* create '
fi
night_ends
# The tick starts the recovery; its job ran beside the night already.
check "$night: the recovery succeeds" run recover axiom boot recover
after; report
next_night killed

check "the repository is sound" run borgcheck borg check "$REPO"
kill "$matrix" "$web_up" 2>/dev/null
finish
