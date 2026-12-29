# What the scenario scripts besides real-tests.sh share. Sourced, not run.
# ONLY for a machine that is thrown away afterwards, like real-tests.sh.
[[ "${AXIOM_REAL_TESTS:-}" == throwaway-machine ]] || {
  echo "This changes the whole machine; it runs only on a throwaway one." >&2
  exit 2
}
[[ $EUID -eq 0 ]] || { echo "Must run as root." >&2; exit 2; }
for path in /etc/axiom /var/lib/axiom /mnt/data-backup /mnt/data-raid; do
  [[ ! -e "$path" ]] || { echo "$path exists: this is no throwaway machine." >&2; exit 2; }
done

WORK=$(mktemp -d)
STACK=/opt/docker/web
REPO=/mnt/data-backup/server-backup/borg
export BORG_PASSPHRASE=throwaway-passphrase BORG_RELOCATED_REPO_ACCESS_IS_OK=yes
failed=0

say() { printf '\n=== %s\n' "$*"; }
ok() { printf '  ok    %s\n' "$*"; }
bad() { printf '  FAIL  %s\n' "$*"; failed=$((failed + 1)); }
check() { local text=$1; shift; if "$@"; then ok "$text"; else bad "$text"; fi; }
run() {
  local name=$1 status; shift
  timeout 900 "$@" >"$WORK/$name.log" 2>&1; status=$?
  printf '  ran   %s (exit %s)\n' "$*" "$status"
  [[ $status -eq 0 ]] || tail -n 30 "$WORK/$name.log" | sed 's/^/        /'
  return "$status"
}
runs() { for _ in $(seq 30); do [[ $(docker inspect -f '{{.State.Status}}' web 2>/dev/null) == running ]] && return 0; sleep 1; done; return 1; }
finish() {
  if [[ $failed -gt 0 ]]; then
    say "$failed check(s) failed"
    tail -n 200 /var/log/axiom/axiom.log
    exit 1
  fi
  say "All scenarios passed."
}

# disks: a backup disk of its own (ext4 in a file) and a data disk in memory.
disks() {
  truncate -s 2G "$WORK/backup.img" && mkfs.ext4 -q -m 0 "$WORK/backup.img"
  mkdir -p /mnt/data-backup /mnt/data-raid
  mount -o loop "$WORK/backup.img" /mnt/data-backup
  mount -t tmpfs tmpfs /mnt/data-raid
}

# web_service: one Compose project "web" with data, from a public image.
web_service() {
  local try from
  # Each registry may refuse an anonymous pull for a while (V-412).
  for try in 1 2 3 4 5; do
    for from in public.ecr.aws/docker/library mirror.gcr.io/library docker.io/library; do
      docker pull -q "$from/busybox:stable" >/dev/null &&
        docker tag "$from/busybox:stable" local/busybox && break 2
    done
    sleep $((try * 15))
  done
  mkdir -p "$STACK/data"
  echo "precious" > "$STACK/data/file.txt"
  cat > "$STACK/compose.yml" <<YML
services:
  web:
    image: local/busybox
    pull_policy: never
    container_name: web
    restart: always
    command: ["sh", "-c", "trap exit TERM; while :; do sleep 1; done"]
    volumes: ["$STACK/data:/data"]
YML
  docker compose -f "$STACK/compose.yml" up -d >/dev/null 2>&1 || exit 1
}

# stand_in: answers the health check and takes the Matrix messages.
stand_in() {
  cat > "$WORK/stand-in.py" <<'PY'
import http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers()
    def do_PUT(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        self.send_response(200); self.end_headers(); self.wfile.write(b'{"event_id":"$1"}')
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", 8099), H).serve_forever()
PY
  python3 "$WORK/stand-in.py" & stand_in_pid=$!
  trap 'kill $stand_in_pid 2>/dev/null' EXIT
}

# configure ROLES_TOML: a server without AIO that backs up "web".
configure() {
  stand_in
  mkdir -p "$(dirname "$REPO")" && borg init -e repokey "$REPO" || exit 1
  axiom setup --role service-node > "$WORK/setup.log" 2>&1 || { cat "$WORK/setup.log"; exit 1; }
  cat > /etc/axiom/config.toml <<TOML
CONFIG_VERSION = 1
ROLES = $1
HOSTNAME = "$(hostname)"
EMAIL_ADDRESS = "nobody@example.org"
MATRIX_URL = "http://127.0.0.1:8099"
MATRIX_ROOM_INFO = "!info:example.org"
MATRIX_ROOM_ALERT = "!alert:example.org"
AIO_ENABLED = false
BORG_REPO = "$REPO"

[backup]
targets = ["$STACK"]

[healthcheck]
urls = ["http://127.0.0.1:8099/"]

[[compose]]
file = "$STACK/compose.yml"
TOML
  printf 'BORG_PASSPHRASE = "%s"\nMATRIX_TOKEN = "throwaway-token"\n' "$BORG_PASSPHRASE" > /etc/axiom/secrets.toml
  chmod 600 /etc/axiom/*.toml
}

# pi_config: a filled-in config.toml of a Pi: no lists, no services.
pi_config() {
  install -d -m 0755 /etc/axiom
  cat > /etc/axiom/config.toml <<TOML
CONFIG_VERSION = 1
ROLES = ["storage-node"]
HOSTNAME = "pi"
EMAIL_ADDRESS = "nobody@example.org"
OFFSITE_TARGET = "root@127.0.0.1"
TOML
  : > /etc/axiom/secrets.toml
  chmod 600 /etc/axiom/*.toml
}

# hold_packages: an update run of the runner must neither take an hour nor
# restart Docker; a reboot must not end the job.
hold_packages() {
  apt-get update -qq
  apt list --upgradable 2>/dev/null | sed -n 's|/.*||p' | xargs -r apt-mark hold >/dev/null
  systemctl mask reboot.target >/dev/null 2>&1
}

# units_are_up: after `setup --enable-timers` every unit is there and works.
units_are_up() {
  local unit
  for unit in axiom-tick.timer axiom-monitor.timer axiom-mount.service; do
    check "$unit is enabled" systemctl is-enabled --quiet "$unit"
  done
  for unit in axiom-tick.service axiom-monitor.service axiom-mount.service; do
    check "$unit starts" run "unit-$unit" systemctl start "$unit"
  done
}
