#!/usr/bin/env bash
# Scenarios with the real programs (Docker, Compose, Borg, mounts), V-274.
#
# ONLY for a machine that is thrown away afterwards (a GitHub runner): it
# writes to /etc/axiom, mounts disks, stops Docker and fills a disk. It refuses
# to start where AXIOM is installed. Needs systemd, Docker with Compose, Borg 1
# and rsync (with rrsync). .github/workflows/real-tests.yml runs it.
#
# Nextcloud AIO itself is left out. Small containers stand in for it: scenario 2
# answers AXIOM's questions about AIO (AIO_ENABLED is on, as on a server with
# AIO), scenario 2b has AIO's volumes and a script that stops and starts them,
# and scenario 7 writes AIO's success marker by hand.
#
# Scenario 10 runs with AIO_ENABLED = false, another place for the backup disk
# and no data disk.
#
# Scenario 8 also needs sshd, btrfs-progs and tc.
#
# Usage: AXIOM_REAL_TESTS=throwaway-machine scripts/real-tests.sh PATH_TO_AXIOM [PART]
# PART splits the run over two machines (V-708): "updates" runs the scenarios
# 3 to 6, "rest" all others. Without it, all run.
set -uo pipefail

[[ "${AXIOM_REAL_TESTS:-}" == throwaway-machine ]] || {
  echo "This changes the whole machine; it runs only on a throwaway one (see the head of the file)." >&2
  exit 2
}
[[ $EUID -eq 0 ]] || { echo "Must run as root." >&2; exit 2; }
for path in /etc/axiom /var/lib/axiom /mnt/data-backup /mnt/data-raid; do
  [[ ! -e "$path" ]] || { echo "$path exists: this is no throwaway machine." >&2; exit 2; }
done
[[ -x "${1:-}" ]] || { echo "Usage: $0 PATH_TO_AXIOM" >&2; exit 2; }
install -m 0755 "$1" /usr/local/bin/axiom
PART=${2:-all}
[[ $PART == all || $PART == updates || $PART == rest ]] || { echo "No such part: $PART" >&2; exit 2; }
# wanted PART: whether its scenarios run now.
wanted() { [[ $PART == all || $PART == "$1" ]]; }

WORK=$(mktemp -d)
STACK=/opt/docker/web
IMAGE=localhost:5000/web:latest
REPO=/mnt/data-backup/server-backup/borg
export BORG_PASSPHRASE=throwaway-passphrase BORG_RELOCATED_REPO_ACCESS_IS_OK=yes
failed=0

say() { printf '\n=== %s\n' "$*"; }
ok() { printf '  ok    %s\n' "$*"; }
bad() { printf '  FAIL  %s\n' "$*"; failed=$((failed + 1)); }
# check TEXT COMMAND...: the command must succeed.
check() { local text=$1; shift; if "$@"; then ok "$text"; else bad "$text"; fi; }
# run NAME COMMAND...: keeps the output, returns the status.
run() {
  local name=$1 status; shift
  timeout 600 "$@" >"$WORK/$name.log" 2>&1; status=$?
  printf '  ran   %s (exit %s)\n' "$*" "$status"
  return "$status"
}
show() { sed 's/^/        /' "$WORK/$1.log" | tail -n "${2:-40}"; }
said() { grep -qF -- "$1" "$WORK/matrix.log"; }
quiet() { ! said "$1"; }
state() { docker inspect -f '{{.State.Status}}' web 2>/dev/null; }
runs() { for _ in $(seq 30); do [[ $(state) == running ]] && return 0; sleep 1; done; return 1; }
version() { docker exec web cat /version 2>/dev/null; }
is() { [[ "$1" == "$2" ]] || { printf '        got "%s", expected "%s"\n' "$1" "$2"; return 1; }; }
no() { ! "$@"; }
# The monitor stays quiet for ten minutes after a boot; a runner is younger.
grown() {
  local up; up=$(cut -d. -f1 /proc/uptime)
  if ((up < 610)); then echo "  wait  $((610 - up)) s for the end of the boot grace"; sleep $((610 - up)); fi
}

# --- the machine ------------------------------------------------------------
say "Setup"
truncate -s 2G "$WORK/backup.img" && mkfs.ext4 -q -m 0 "$WORK/backup.img"
mkdir -p /mnt/data-backup /mnt/data-raid "$STACK/data"
mount -o loop "$WORK/backup.img" /mnt/data-backup
mount -t tmpfs tmpfs /mnt/data-raid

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
trap 'kill $matrix 2>/dev/null' EXIT

# fetch IMAGE NAME: from the first source that gives it (V-412): each refuses
# anonymous pulls for a while at times. Afterwards only the local name is used.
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
fetch registry:2 local/registry || exit 1
fetch busybox:stable local/busybox || exit 1
# Built here, so that no Docker cleanup of an update run removes the base (V-658).
printf 'FROM local/busybox\nLABEL kept=base\n' | docker build -q -t local/busybox - >/dev/null || exit 1
docker run -d --name registry -p 127.0.0.1:5000:5000 --restart always local/registry >/dev/null || exit 1
# build VERSION COMMAND: an image that answers with its version.
build() {
  printf 'FROM local/busybox\nRUN echo %s > /version\nCMD %s\n' "$1" "$2" |
    docker build -q -t "$IMAGE" - >/dev/null && docker push -q "$IMAGE" >/dev/null
}
good='["sh","-c","trap exit TERM; while :; do sleep 1; done"]'
build one "$good" || exit 1
cat > "$STACK/compose.yml" <<YML
services:
  web:
    image: $IMAGE
    container_name: web
    restart: always
    volumes: ["$STACK/data:/data"]
YML
echo "precious" > "$STACK/data/file.txt"
docker compose -f "$STACK/compose.yml" up -d >/dev/null 2>&1

mkdir -p "$(dirname "$REPO")" && borg init -e repokey "$REPO" 2>/dev/null
axiom setup --role service-node > "$WORK/setup.log" 2>&1 || show setup
cat > /etc/axiom/config.toml <<TOML
CONFIG_VERSION = 1
ROLES = ["service-node"]
HOSTNAME = "$(hostname)"
EMAIL_ADDRESS = "nobody@example.org"
MATRIX_URL = "http://127.0.0.1:8099"
MATRIX_ROOM_INFO = "!info:example.org"
MATRIX_ROOM_ALERT = "!alert:example.org"
BORG_REPO = "$REPO"

[backup]
targets = ["$STACK"]

[healthcheck]
urls = ["http://127.0.0.1:5000/v2/"]

[[compose]]
file = "$STACK/compose.yml"
TOML
printf 'BORG_PASSPHRASE = "%s"\nMATRIX_TOKEN = "throwaway-token"\n' "$BORG_PASSPHRASE" > /etc/axiom/secrets.toml
chmod 600 /etc/axiom/*.toml
check "the configuration is valid" run validate axiom check --config || show validate

# The waits for the broken images below are most of the run: shorter pauses
# between the rounds, the same rounds and the same rules.
export AXIOM_SETTLE_SECONDS=3

if wanted rest; then
# --- 1 ------------------------------------------------------------------------
say "1. Backup and restore with real Borg"
check "the backup succeeds" run backup1 axiom backup run
check "the service runs again" runs
check "a file comes back" run restore axiom restore get latest "${STACK#/}/data/file.txt" --to "$WORK/back"
check "its content is the same" cmp -s "$STACK/data/file.txt" "$WORK/back${STACK}/data/file.txt"

# --- 2 ------------------------------------------------------------------------
say "2. The backup is killed in the middle (power cut)"
# aio NAME SCRIPT [ARGS...]: a container that AXIOM takes for a part of AIO.
aio() {
  local name=$1 script=$2; shift 2
  docker run -d --name "nextcloud-aio-$name" "$@" local/busybox \
    sh -c "$script; trap exit TERM; while :; do sleep 1; done" >/dev/null || exit 1
}
aio mastercontainer 'mkdir -p /mnt/docker-aio-config/data && echo "{\"wasStartButtonClicked\": 1}" > /mnt/docker-aio-config/data/configuration.json'
aio nextcloud 'printf "#!/bin/sh\necho \"  - maintenance: false\"\n" > /bin/php && chmod 755 /bin/php'
aio apache : --health-cmd true --health-interval 1s
size() { du -sb "$REPO/data" | cut -f1; }
archives() { borg list --short "$REPO" | wc -l; }
# The system of the runner is not on Btrfs: the services stand while Borg reads.
head -c 600M /dev/urandom > "$STACK/data/big.bin"
before=$(archives); start=$(size)
axiom backup run > "$WORK/killed.log" 2>&1 & pid=$!
# Borg is frozen as soon as it has written a part, then both are killed.
for _ in $(seq 1200); do
  (($(size) > start + 30000000)) && break
  sleep 0.05
done
pkill -STOP -f 'borg.* create '
kill -KILL "$pid"; pkill -KILL -f 'borg.* create '; wait "$pid" 2>/dev/null
check "the archive was not finished" is "$(archives)" "$before"
check "the service was stopped for the backup" no is "$(state)" running
check "the recovery succeeds" run recover axiom boot recover || show recover
check "the service runs again" runs
rm -f "$STACK/data/big.bin"
check "the next backup succeeds, without help" run backup2 axiom backup run || show backup2
check "the repository is sound" run check2 borg check "$REPO" || show check2
docker rm -f nextcloud-aio-mastercontainer nextcloud-aio-nextcloud nextcloud-aio-apache >/dev/null

# --- 2b -----------------------------------------------------------------------
say "2b. AXIOM backs up AIO itself, and a restore as AIO does it (V-411)"
# The stand-in's script asks the host, which stops and starts the containers
# as AIO would; volumes, Borg, the copy and the restore are real.
volume() { docker volume inspect -f '{{.Mountpoint}}' "nextcloud_aio_$1"; }
docker rm -f nextcloud-aio-mastercontainer nextcloud-aio-nextcloud nextcloud-aio-apache >/dev/null 2>&1
for name in apache database database_dump elasticsearch mastercontainer nextcloud nextcloud_data; do
  docker volume create "nextcloud_aio_$name" >/dev/null || exit 1
done
mkdir -p "$(volume mastercontainer)/data" "$(volume nextcloud)/config" "$WORK/aio"
echo '{"domain": "cloud.example", "wasStartButtonClicked": 1}' > "$(volume mastercontainer)/data/configuration.json"
echo '<?php' > "$(volume nextcloud)/config/config.php"
echo caddy > "$(volume apache)/file"
echo 17 > "$(volume database)/PG_VERSION"
touch "$(volume nextcloud_data)/.ncdata"
head -c 20M /dev/urandom > "$(volume nextcloud_data)/photo.bin"
chown 33:0 "$(volume nextcloud_data)/photo.bin"
echo secret > "$(volume nextcloud)/config/owned"; chown 33:33 "$(volume nextcloud)/config/owned"
cat > "$WORK/aio/daily-backup.sh" <<'SH'
#!/bin/sh
mode=update
[ "${STOP_CONTAINERS:-}" = 1 ] && mode=stop
[ "${START_CONTAINERS:-}" = 1 ] && mode=start
echo "$mode" > /ask/request
while [ -f /ask/request ]; do sleep 1; done
echo "Daily backup script has finished"
SH
chmod 755 "$WORK/aio/daily-backup.sh"
aio mastercontainer : -v nextcloud_aio_mastercontainer:/mnt/docker-aio-config \
  -v "$WORK/aio":/ask -v "$WORK/aio/daily-backup.sh":/daily-backup.sh:ro
aio nextcloud 'printf "#!/bin/sh\necho \"  - maintenance: false\"\n" > /bin/php && chmod 755 /bin/php' \
  -v nextcloud_aio_nextcloud_data:/mnt/ncdata
aio apache : --health-cmd true --health-interval 1s
aio database :
(
  while :; do
    if mode=$(cat "$WORK/aio/request" 2>/dev/null) && [[ -n $mode ]]; then
      echo "$mode" >> "$WORK/aio/asked"
      if [[ $mode == stop ]]; then
        docker stop nextcloud-aio-apache nextcloud-aio-nextcloud nextcloud-aio-database >/dev/null
        echo "-- dump of $(date +%s)" > "$(volume database_dump)/database-dump.sql"
      else
        docker start nextcloud-aio-database nextcloud-aio-nextcloud nextcloud-aio-apache >/dev/null
      fi
      rm -f "$WORK/aio/request"
    fi
    sleep 1
  done
) & aio_host=$!
sed -i '/^BORG_REPO/a AIO_OWN_BACKUP = true' /etc/axiom/config.toml
sleep 3
check "the backup with AIO succeeds" run backup-aio axiom backup run || show backup-aio 60
check "AIO was stopped, then updated" is "$(tr '\n' ' ' < "$WORK/aio/asked")" "stop update "
check "Nextcloud runs again" is "$(docker inspect -f '{{.State.Status}}' nextcloud-aio-nextcloud)" running
check "AIO's marker is written" test -s /var/lib/axiom/last-successful-aio-backup
archive=$(borg list --short "$REPO" | grep -- '-nextcloud-aio$' | tail -n 1)
check "there is an archive with AIO's name" test -n "$archive"
# As AIO restores from a remote repository: extract, then compare.
mkdir -p "$WORK/aio-restore"
check "the archive can be extracted" run extract-aio sh -c 'cd "$1" && borg extract "$2::$3"' sh "$WORK/aio-restore" "$REPO" "$archive"
for name in apache database database_dump elasticsearch mastercontainer nextcloud nextcloud_data; do
  check "the volume $name comes back as it was" diff -r "$(volume "$name")" "$WORK/aio-restore/nextcloud_aio_volumes/nextcloud_aio_$name"
done
check "with its owners" is "$(stat -c %u:%g "$WORK/aio-restore/nextcloud_aio_volumes/nextcloud_aio_nextcloud/config/owned")" 33:33
kill "$aio_host"; wait "$aio_host" 2>/dev/null
sed -i '/^AIO_OWN_BACKUP/d' /etc/axiom/config.toml
rm -f /var/lib/axiom/last-successful-aio-backup
docker rm -f nextcloud-aio-mastercontainer nextcloud-aio-nextcloud nextcloud-aio-apache nextcloud-aio-database >/dev/null
fi

if wanted updates; then
# --- 3 ------------------------------------------------------------------------
say "3. A new image that does not start is put back"
build two '["sh","-c","exit 1"]'
check "the pull succeeds" run pull axiom updates pull || show pull
check "the backup of the night succeeds" run backup3 axiom backup run || show backup3
sleep 5
# Failed units of the runner itself would block the updates.
systemctl reset-failed
check "the broken image is running" no is "$(state)" running
check "the update run ends as failed" no run update axiom updates run --only containers
check "the old image runs again" runs || show update 60
check "and it is the old version" is "$(version)" one
check "one alert says so" said "AXIOM container update rolled back"

# 3b: not at once, but after a few seconds; the update run follows at once, so
# the container still reads "running" at the first look.
say "3b. A new image that crashes after a few seconds is put back"
build slow '["sh","-c","sleep 5; exit 1"]'
check "the pull succeeds" run pull3b axiom updates pull || show pull3b
check "the backup of the night succeeds" run backup3b axiom backup run || show backup3b
check "the update run ends as failed" no run update3b axiom updates run --only containers
check "the old image runs again" runs || show update3b 60
check "and it is the old version" is "$(version)" one

# 3c: later than the ten seconds of 3b; only Docker's restart counter shows it
# (V-282).
say "3c. A new image that crashes after a while is put back"
build late '["sh","-c","sleep 15; exit 1"]'
check "the pull succeeds" run pull3c axiom updates pull || show pull3c
check "the backup of the night succeeds" run backup3c axiom backup run || show backup3c
sleep 60
systemctl reset-failed
printf '  restarts so far: %s\n' "$(docker inspect -f '{{.RestartCount}}' web)"
check "the update run ends as failed" no run update3c axiom updates run --only containers
check "the old image runs again" runs || show update3c 60
check "and it is the old version" is "$(version)" one

say "4. A new image that works stays"
build three "$good"
check "the pull succeeds" run pull4 axiom updates pull || show pull4
check "the backup of the night succeeds" run backup4 axiom backup run || show backup4
# V-491: a failed unit beside the services holds nothing up.
systemd-run -q --unit=axiom-test-beside false; sleep 1
check "the unit beside the services is failed" systemctl is-failed --quiet axiom-test-beside
check "the update run succeeds" run update4 axiom updates run --only containers || show update4 60
systemctl reset-failed axiom-test-beside
check "the new version runs" is "$(version)" three

# --- 4b -----------------------------------------------------------------------
say "4b. A pull that brings nothing new: a service with a snapshot runs while Borg reads (V-469)"
truncate -s 2G "$WORK/snap.img" && mkfs.btrfs -q "$WORK/snap.img"
mkdir -p /mnt/snap && mount -o loop "$WORK/snap.img" /mnt/snap
btrfs subvolume create /mnt/snap/two >/dev/null && mkdir /mnt/snap/two/data
cat > /mnt/snap/two/compose.yml <<YML
services:
  side:
    image: $IMAGE
    container_name: side
    restart: always
    volumes: ["/mnt/snap/two/data:/data"]
YML
check "the second service starts" run up4b docker compose -f /mnt/snap/two/compose.yml up -d || show up4b
cp /etc/axiom/config.toml "$WORK/config.one"
# Two services: without them all targets are one group, and one of them off
# Btrfs keeps all of them standing.
sed -i '/^targets = /d; /^\[\[compose\]\]$/d; /^file = /d' /etc/axiom/config.toml
cat >> /etc/axiom/config.toml <<TOML

[[service]]
name = "web"
compose = "$STACK/compose.yml"
paths = ["$STACK"]

[[service]]
name = "side"
compose = "/mnt/snap/two/compose.yml"
paths = ["/mnt/snap/two"]
TOML
check "the configuration with two services is valid" run validate4b axiom check --config || show validate4b
head -c 600M /dev/urandom > /mnt/snap/two/data/big.bin
check "the pull succeeds" run pull4b axiom updates pull || show pull4b
start=$(du -sb "$REPO/data" | cut -f1)
axiom backup run > "$WORK/backup4b.log" 2>&1 & pid=$!
for _ in $(seq 2400); do
  (($(du -sb "$REPO/data" | cut -f1) > start + 30000000)) && break
  sleep 0.05
done
pkill -STOP -f 'borg.* create '
check "Borg is still reading" pgrep -f 'borg.* create ' >/dev/null
side=$(docker inspect -f '{{.State.Status}}' side 2>/dev/null)
check "the service with a snapshot runs meanwhile" is "$side" running
pkill -CONT -f 'borg.* create '
wait "$pid"; status=$?
check "the backup succeeds" is "$status" 0
# `check` reports success to the shell either way: ask again.
[[ $side == running ]] || show backup4b 80
docker compose -f /mnt/snap/two/compose.yml down >/dev/null 2>&1
cp "$WORK/config.one" /etc/axiom/config.toml
rm -f /mnt/snap/two/data/big.bin
umount /mnt/snap

# --- 5 ------------------------------------------------------------------------
say "5. The backup disk is full"
: > "$WORK/matrix.log"
started=$(docker inspect -f '{{.State.StartedAt}}' web)
fallocate -l "$(($(df --output=avail -B1 /mnt/data-backup | tail -1) * 98 / 100))" /mnt/data-backup/filler
check "the backup is refused" no run full axiom backup run
check "the service was never stopped" is "$(docker inspect -f '{{.State.StartedAt}}' web)" "$started"
check "an alert says why" said "backup disk full" || show full
rm -f /mnt/data-backup/filler
check "with space again the backup succeeds" run backup5 axiom backup run || show backup5

# --- 6 ------------------------------------------------------------------------
say "6. Docker is down"
grown
systemctl stop docker.socket docker
sleep 2
: > "$WORK/matrix.log"
run monitor1 axiom monitor run; run monitor2 axiom monitor run
run monitorstate axiom monitor status; show monitorstate
check "the alert names Docker" said "docker daemon"
check "the containers are no problems of their own" quiet "• Container"
check "the stacks are no problems of their own" quiet "• Stack"
systemctl start docker
check "the service is back with Docker" runs

say "Messages of scenario 6"
cut -c1-600 "$WORK/matrix.log"
fi

if wanted rest; then
# --- 7 ------------------------------------------------------------------------
say "7. An offsite session is killed in the middle"
EXPORT=/srv/axiom-offsite-export
head -c 30M /dev/urandom > "$STACK/data/offsite.bin"
check "the backup succeeds" run backup7 axiom backup run || show backup7
install -d -m 0700 "$EXPORT"
# aio_marker: AIO's success marker, written by hand (no AIO here).
aio_marker() {
  printf 'format=1\ntimestamp=%s\nhostname=%s\nrun_id=stand-in\n' "$(date +%s)" "$(hostname)" \
    > /var/lib/axiom/last-successful-aio-backup
  chmod 600 /var/lib/axiom/last-successful-aio-backup
}
aio_marker
# Instead of sshd: what the forced command of the Pi's key would run.
cat > "$WORK/remote-shell" <<'SH'
#!/bin/sh
shift # the target
SUDO_USER=backup-puller SSH_ORIGINAL_COMMAND="$*" exec /usr/local/bin/axiom offsite serve
SH
chmod 755 "$WORK/remote-shell"
# pull [RSYNC OPTIONS...]: what the Pi does.
pull() { rsync -a --partial --delete-after -e "$WORK/remote-shell" "$@" server:/ "$WORK/pi/"; }
exported() { mountpoint -q "$EXPORT/server-backup"; }
pull --bwlimit=500 > "$WORK/pull-killed.log" 2>&1 & pid=$!
for _ in $(seq 300); do
  [[ -n "$(find "$WORK/pi" -type f -size +0 2>/dev/null | head -1)" ]] && exported && break
  sleep 0.1
done
pkill -KILL -f 'axiom offsite serve'; pkill -KILL -f 'rrsync -ro'; pkill -KILL -f 'rsync --server --sender'
wait "$pid" 2>/dev/null
check "the killed session left its export mounted" exported || show pull-killed
pull > "$WORK/pull.log" 2>&1; status=$?
check "the next pull succeeds" is "$status" 0 || show pull
check "nothing stays exported" no exported
check "the copy is a sound repository" run check7 borg check "$WORK/pi/server-backup/borg" || show check7
# --- 8 ------------------------------------------------------------------------
say "8. The pull from the side of the Pi (Btrfs, sshd), broken off once"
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
sed -i -e 's/^ROLES = .*/ROLES = ["service-node", "storage-node"]/' \
  -e "/^BORG_REPO/a OFFSITE_TARGET = \"root@127.0.0.1\"\nOFFSITE_PORT = \"22\"\nOFFSITE_KEY = \"$WORK/key\"\nPULL_KEEP_DAILY = 1\nPULL_KEEP_WEEKLY = 0\nPULL_KEEP_MONTHLY = 0" \
  /etc/axiom/config.toml
check "the configuration is valid with both roles" run validate8 axiom check --config || show validate8
snapshots() { find /mnt/backup/@snapshots -mindepth 1 -maxdepth 1 -printf '%f\n' | sort; }
count() { snapshots | wc -l; }
check "the first pull succeeds" run pi1 axiom storage pull || show pi1 80
check "it leaves one snapshot" is "$(count)" 1
first=$(snapshots)
check "which is read-only" is "$(btrfs property get -ts "/mnt/backup/@snapshots/$first" ro)" ro=true
check "its repository is sound" run check8 borg check /mnt/backup/@backup/server-backup/borg || show check8
head -c 100M /dev/urandom > "$STACK/data/more.bin"
check "the server backs up again" run backup8 axiom backup run || show backup8
aio_marker # the Pi fetches only what is newer than its last pull
tc qdisc add dev lo root tbf rate 40mbit burst 64kb latency 400ms
axiom storage pull > "$WORK/pi2.log" 2>&1 & pid=$!
for _ in $(seq 300); do pgrep -f 'rsync --server --sender' >/dev/null && break; sleep 0.1; done
sleep 5
pkill -KILL -f 'rsync --server --sender'
wait "$pid"; status=$?
tc qdisc del dev lo root
check "the broken pull does not report success" no is "$status" 0 || show pi2
check "and makes no snapshot" is "$(snapshots)" "$first"
check "the next pull succeeds" run pi3 axiom storage pull || show pi3 80
check "the older snapshot of the day is removed" is "$(count)" 1
check "and a newer one is kept" no is "$(snapshots)" "$first"
check "its repository is sound" run check8b borg check /mnt/backup/@backup/server-backup/borg || show check8b

# --- 9 ------------------------------------------------------------------------
# V-281: what AXIOM asks of other programs and services, against the real ones.
# A stand-in of the tests accepts any argument; Docker refused "--since 7d".
say "9. Questions to real programs and services"
printf 'services:\n  database:\n    image: ghcr.io/immich-app/postgres:0-old\n' > "$WORK/immich.yml"
cat >> /etc/axiom/config.toml <<TOML

[monitor]
log_containers = ["web", "noisy"]

[[monitor.upstream]]
name = "immich"
repo = "immich-app/immich"
asset = "docker-compose.yml"
compose = "$WORK/immich.yml"
service = "database"
TOML
# V-288, V-319: one single error is no finding and is kept nowhere.
docker run -d --name noisy local/busybox sh -c 'echo "ERROR not ready yet"; trap exit TERM; while :; do sleep 1; done' >/dev/null
mkdir -p /etc/axiom/versions.d
cp "$(dirname "$0")"/../src/versions/examples/*.toml /etc/axiom/versions.d/
grown
run sample axiom monitor log-sample 7d
check "log-sample reads the log" no grep -q "cannot read the log" "$WORK/sample.log" || show sample
run monitor9 axiom monitor run
run status9 axiom monitor status
check "the log check reads the log" no grep -q "container log cannot be read" "$WORK/status9.log" || show status9
check "a single error is no finding" no grep -q "log noisy" "$WORK/status9.log" || show status9
check "the release file of Immich was compared" \
  grep -q '^image=ghcr.io/immich-app/postgres:' /var/lib/axiom/upstream-immich || show monitor9
for name in debian element-web immich livekit postgres synapse; do
  check "the newest version of $name was found" \
    grep -Eq "^latest\.$name(/[^=]*)?=" /var/lib/axiom/versions-cache
done
cat /var/lib/axiom/versions-cache | grep '^latest\.' | sed 's/^/        /'
check "no excerpt is a menu" no grep -qiE '^excerpt\..*(skip to content|navigation menu|sign in)' /var/lib/axiom/versions-cache
grep '^excerpt\.' /var/lib/axiom/versions-cache | cut -c1-200 | sed 's/^/        /'
run health9 axiom check
check "the kernel log was read" no grep -q "kernel log could not be read" "$WORK/health9.log" || show health9

# --- 10 -----------------------------------------------------------------------
# V-299: no container of AIO, no marker of AIO; nothing may wait for them.
say "10. A server without Nextcloud AIO and without a data disk"
check "both disks can be unmounted" umount /mnt/data-raid /mnt/data-backup
mkdir -p /srv/backup-disk && mount -o loop "$WORK/backup.img" /srv/backup-disk
REPO=/srv/backup-disk/server-backup/borg
sed -i -e "s|^BORG_REPO = .*|BORG_REPO = \"$REPO\"|" \
  -e '/^BORG_REPO/a AIO_ENABLED = false\nBACKUP_MOUNT = "/srv/backup-disk"\nDATA_MOUNT = "off"' /etc/axiom/config.toml
rm -f /var/lib/axiom/last-successful-aio-backup
check "the configuration is valid" run validate10 axiom check --config || show validate10
head -c 600M /dev/urandom > "$STACK/data/big.bin"
start=$(size)
axiom backup run > "$WORK/killed10.log" 2>&1 & pid=$!
for _ in $(seq 1200); do
  (($(size) > start + 30000000)) && break
  sleep 0.05
done
pkill -STOP -f 'borg.* create '
kill -KILL "$pid"; pkill -KILL -f 'borg.* create '; wait "$pid" 2>/dev/null
rm -f "$STACK/data/big.bin"
check "the service was stopped for the backup" no is "$(state)" running
began=$SECONDS
check "the recovery succeeds" run recover10 axiom boot recover || show recover10
check "and does not wait for AIO" test $((SECONDS - began)) -lt 180
check "the service runs again" runs
check "no run marker is left" no test -e /var/lib/axiom/active-run
head -c 5M /dev/urandom > "$STACK/data/without-aio.bin"
check "the next backup succeeds" run backup10 axiom backup run || show backup10
newest=$(snapshots | tail -1)
check "the pull succeeds with only the local backup" run pi10 axiom storage pull || show pi10 80
check "and leaves a new snapshot" no is "$(snapshots | tail -1)" "$newest"
check "its repository is sound" run check10 borg check /mnt/backup/@backup/server-backup/borg || show check10

# --- 10b ----------------------------------------------------------------------
say "10b. The maintenance page: only where a service is stopped and cannot be reached (V-415)"
fetch caddy:2-alpine local/caddy || exit 1
cp /etc/axiom/config.toml "$WORK/config.ten"
mkdir -p /opt/docker/caddy /opt/docker/shop
docker network create edge >/dev/null
cat > /opt/docker/caddy/compose.yml <<YML
services:
  caddy:
    image: local/caddy
    container_name: caddy
    restart: always
    ports: ["127.0.0.1:8088:80"]
    volumes: ["/opt/docker/caddy:/etc/caddy:ro"]
    networks: [edge]
networks: {edge: {external: true}}
YML
cat > /opt/docker/caddy/Caddyfile <<'CADDY'
{
	auto_https off
}
http://cockpit.test {
	respond "cockpit"
}
http://shop.test {
	reverse_proxy shop:8000
}
http://other.test {
	reverse_proxy other:8000
}
CADDY
cat > /opt/docker/shop/compose.yml <<YML
services:
  shop:
    image: local/busybox
    restart: always
    command: ["sh", "-c", "mkdir -p /w && echo shop > /w/index.html && trap exit TERM; httpd -f -p 8000 -h /w & wait"]
    networks: [edge]
networks: {edge: {external: true}}
YML
cat >> /etc/axiom/config.toml <<TOML

[web]
enabled = true
host = "cockpit.test"

[[compose]]
file = "/opt/docker/caddy/compose.yml"

[[compose]]
file = "/opt/docker/shop/compose.yml"
TOML
docker compose -f /opt/docker/caddy/compose.yml up -d >/dev/null 2>&1
docker compose -f /opt/docker/shop/compose.yml up -d >/dev/null 2>&1
# page SITE: status and text as a visitor gets them.
page() { curl -s --noproxy '*' -w ' %{http_code}' -H "Host: $1" http://127.0.0.1:8088/ | tr '\n' ' '; }
# gets SITE STATUS WORD: within a few seconds.
gets() {
  for _ in $(seq 20); do
    [[ $(page "$1") == *"$3"*" $2" ]] && return 0
    sleep 0.5
  done
  printf '        got "%s"\n' "$(page "$1" | head -c 200)"; return 1
}
check "the running service answers" gets shop.test 200 shop
check "'stop shop' succeeds" run stop10b axiom stop shop || show stop10b
check "the stopped service shows the page" gets shop.test 503 Maintenance
check "a site that is merely broken does not" gets other.test 502 ''
check "the proxy restarts" run restart10b docker restart caddy
check "the tick tells it again" run tick10b axiom tick
check "the page is back" gets shop.test 503 Maintenance
docker compose -f /opt/docker/shop/compose.yml up -d >/dev/null 2>&1
check "started by other hands: no page in front of it" gets shop.test 200 shop
check "'stop shop' succeeds again" run stop10c axiom stop shop || show stop10c
check "'start shop' succeeds" run start10b axiom start shop || show start10b
check "and the service answers" gets shop.test 200 shop
docker compose -f /opt/docker/shop/compose.yml stop >/dev/null 2>&1
check "stopped by something else: no page, the error shows" gets shop.test 502 ''
docker compose -f /opt/docker/shop/compose.yml up -d >/dev/null 2>&1
check "by hand the page stands in front of a running service" run on10b axiom maintenance on shop || show on10b
check "as asked" gets shop.test 503 Maintenance
check "a run does not take it down" run backup10b axiom backup run || show backup10b
check "still there" gets shop.test 503 Maintenance
check "and off it goes" run off10b axiom maintenance off || show off10b
check "the service answers" gets shop.test 200 shop
check "a backup succeeds with the proxy" run backup10c axiom backup run || show backup10c
check "no page is left behind" gets shop.test 200 shop
docker compose -f /opt/docker/caddy/compose.yml down >/dev/null 2>&1
docker compose -f /opt/docker/shop/compose.yml down >/dev/null 2>&1
docker network rm edge >/dev/null
rm -rf /opt/docker/caddy /opt/docker/shop
cp "$WORK/config.ten" /etc/axiom/config.toml

# --- 11 -----------------------------------------------------------------------
# V-396: what the tests above do by calling a command, the machine does through
# its units; every job runs once as the command the tick starts.
say "11. The units and every job"
apt-get update -qq
apt list --upgradable 2>/dev/null | sed -n 's|/.*||p' | xargs -r apt-mark hold >/dev/null
systemctl mask reboot.target >/dev/null 2>&1
check "setup enables the units" run enable11 axiom setup --enable-timers || show enable11
for unit in axiom-tick.timer axiom-monitor.timer axiom-mount.service; do
  check "$unit is enabled" systemctl is-enabled --quiet "$unit"
done
for unit in axiom-tick.service axiom-monitor.service axiom-mount.service; do
  check "$unit starts" run "start11-$unit" systemctl start "$unit"
done
# job NAME COMMAND...: the commands of the table in src/tick/conf.rs.
# What the tick has started meanwhile holds the lock of its job: wait for it,
# or the run by hand only says that another one is active.
for _ in $(seq 300); do
  [[ -z $(systemctl list-units --no-legend --state=active,activating 'axiom-job-*') ]] && break
  sleep 1
done
job() { local name=$1; shift; check "the job $name" run "job-$name" axiom "$@" || show "job-$name"; }
job recovery-check boot recover
job borg-check backup check
job storage-pull storage pull
job storage-scrub storage scrub
job storage-defrag storage defrag
job storage-balance storage balance
job btrfs-rejoin storage rejoin
# Failed units of the runner itself would block the updates.
systemctl reset-failed
job storage-apt updates run --only system
job nightly nightly
check "the service runs" runs
fi

if [[ $failed -gt 0 ]]; then
  say "$failed check(s) failed; the end of every log"
  for log in "$WORK"/*.log; do printf -- '--- %s\n' "$(basename "$log")"; tail -n 25 "$log"; done
  echo "--- axiom.log"; tail -n 400 /var/log/axiom/axiom.log
  exit 1
fi
say "All scenarios passed."
