#!/usr/bin/env bash
# Scenarios with the real programs (Docker, Compose, Borg, mounts), V-274.
#
# ONLY for a machine that is thrown away afterwards (a GitHub runner): it
# writes to /etc/axiom, mounts disks, stops Docker and fills a disk. It refuses
# to start where AXIOM is installed. Needs systemd, Docker with Compose, Borg 1
# and rsync (with rrsync). .github/workflows/real-tests.yml runs it.
#
# Nextcloud AIO is left out. Two places stand in for it: scenario 2 runs small
# containers that answer AXIOM's questions about AIO (boot recovery requires
# AIO), and scenario 7 writes AIO's success marker by hand.
#
# Usage: AXIOM_REAL_TESTS=throwaway-machine scripts/real-tests.sh PATH_TO_AXIOM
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

# fetch IMAGE NAME: from public.ecr.aws, which refuses anonymous pulls for a
# moment at times; afterwards only the local name is used.
fetch() {
  local try
  for try in 1 2 3 4 5 6 7 8; do
    docker pull -q "public.ecr.aws/docker/library/$1" >/dev/null && break
    sleep $((try * 15))
  done
  docker tag "public.ecr.aws/docker/library/$1" "$2"
}
fetch registry:2 local/registry || exit 1
fetch busybox:stable local/busybox || exit 1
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
check "the configuration is valid" run validate axiom config validate || show validate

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

say "4. A new image that works stays"
build three "$good"
check "the pull succeeds" run pull4 axiom updates pull || show pull4
check "the backup of the night succeeds" run backup4 axiom backup run || show backup4
check "the update run succeeds" run update4 axiom updates run --only containers || show update4 60
check "the new version runs" is "$(version)" three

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
# The monitor stays quiet for ten minutes after a boot; a runner is younger.
up=$(cut -d. -f1 /proc/uptime)
if ((up < 610)); then echo "  wait  $((610 - up)) s for the end of the boot grace"; sleep $((610 - up)); fi
systemctl stop docker.socket docker
sleep 2
: > "$WORK/matrix.log"
run monitor1 axiom monitor run; run monitor2 axiom monitor run
run monitorstate axiom monitor status; show monitorstate
check "the alert names Docker" said "docker daemon"
check "the containers are no problems of their own" quiet "  - container"
check "the stacks are no problems of their own" quiet "  - stack"
systemctl start docker
check "the service is back with Docker" runs

say "Messages of scenario 6"
cut -c1-600 "$WORK/matrix.log"

# --- 7 ------------------------------------------------------------------------
say "7. An offsite session is killed in the middle"
EXPORT=/srv/axiom-offsite-export
head -c 30M /dev/urandom > "$STACK/data/offsite.bin"
check "the backup succeeds" run backup7 axiom backup run || show backup7
install -d -m 0700 "$EXPORT"
printf 'format=1\ntimestamp=%s\nhostname=%s\nrun_id=stand-in\n' "$(date +%s)" "$(hostname)" \
  > /var/lib/axiom/last-successful-aio-backup
chmod 600 /var/lib/axiom/last-successful-aio-backup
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
if [[ $failed -gt 0 ]]; then
  say "$failed check(s) failed; the end of every log"
  for log in "$WORK"/*.log; do printf -- '--- %s\n' "$(basename "$log")"; tail -n 25 "$log"; done
  echo "--- axiom.log"; tail -n 400 /var/log/axiom/axiom.log
  exit 1
fi
say "All scenarios passed."
