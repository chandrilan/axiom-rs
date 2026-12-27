#!/usr/bin/env bash
# V-440: a real Nextcloud AIO, backed up by AXIOM itself and restored by AIO's
# own restore container into empty volumes. ONLY for a machine that is thrown
# away afterwards (see real-tests.sh); needs about 10 GB and the network.
# .github/workflows/aio-tests.yml runs it; it holds no release.
#
# AIO_TEST_CA: a CA bundle for a machine whose network is read by a proxy.
#
# Usage: AXIOM_REAL_TESTS=throwaway-machine scripts/aio-test.sh PATH_TO_AXIOM
set -uo pipefail
# shellcheck source=scripts/test-lib.sh
source "$(dirname "$0")/test-lib.sh"
[[ -x "${1:-}" ]] || { echo "Usage: $0 PATH_TO_AXIOM" >&2; exit 2; }
install -m 0755 "$1" /usr/local/bin/axiom

MASTER=nextcloud-aio-mastercontainer
CONFIG=/mnt/docker-aio-config/data/configuration.json
CA=()
[[ -z "${AIO_TEST_CA:-}" ]] ||
  CA=(-v "$AIO_TEST_CA:/etc/ssl/certs/ca-certificates.crt:ro" -v "$AIO_TEST_CA:/etc/ssl/cert.pem:ro")

# A fresh AIO, as after its installation, with the network its interface makes.
master() {
  docker run -d --init --name $MASTER --restart no -e SKIP_DOMAIN_VALIDATION=true \
    -e APACHE_PORT=11000 "${CA[@]}" -v nextcloud_aio_mastercontainer:/mnt/docker-aio-config \
    -v /var/run/docker.sock:/var/run/docker.sock:ro \
    ghcr.io/nextcloud-releases/all-in-one:latest >/dev/null || exit 1
  docker network create nextcloud-aio >/dev/null 2>&1
  docker network connect nextcloud-aio $MASTER || exit 1
  for _ in $(seq 60); do
    [[ $(docker inspect -f '{{.State.Health.Status}}' $MASTER) == healthy ]] && return 0
    sleep 5
  done
  docker logs $MASTER | tail -n 40
  exit 1
}
config() { docker exec -u www-data $MASTER cat $CONFIG; }
# set_config JQ_FILTER: changes AIO's configuration.
set_config() {
  local new
  new=$( (config 2>/dev/null || echo '{}') | jq "$1") || exit 1
  docker exec -i -u www-data $MASTER sh -c "cat > $CONFIG" <<<"$new"
}
pull_images() {
  docker exec -u www-data $MASTER php /var/www/docker-aio/php/src/Cron/PullContainerImages.php
}
containers_up() {
  docker exec -e START_CONTAINERS=1 -e STOP_CONTAINERS=1 $MASTER /daily-backup.sh
}
occ() { docker exec -u www-data nextcloud-aio-nextcloud php /var/www/html/occ "$@"; }
online() {
  for _ in $(seq 120); do
    occ status 2>/dev/null | grep -q 'installed: true' &&
      [[ $(docker inspect -f '{{.State.Health.Status}}' nextcloud-aio-nextcloud) == healthy ]] && return 0
    sleep 5
  done
  docker ps -a --format '{{.Names}} {{.Status}}'
  docker logs --tail 40 nextcloud-aio-nextcloud
  return 1
}
# step NAME FUNCTION...: like run, which only takes programs.
step() {
  local name=$1 status; shift
  "$@" >"$WORK/$name.log" 2>&1; status=$?
  printf '  ran   %s (exit %s)\n' "$*" "$status"
  [[ $status -eq 0 ]] || tail -n 30 "$WORK/$name.log" | sed 's/^/        /'
  return "$status"
}
data() { docker volume inspect -f '{{.Mountpoint}}' nextcloud_aio_nextcloud_data; }
# Without the office suites and other parts that only cost time and space.
SMALL='{"isCollaboraEnabled":false,"isOnlyofficeEnabled":false,"isEuroofficeEnabled":false,"officeSuite":"","isTalkEnabled":false,"isImaginaryEnabled":false,"isWhiteboardEnabled":false}'

say "A Nextcloud AIO"
disks
web_service
configure '["service-node"]'
sed -i 's/^AIO_ENABLED = false$/AIO_ENABLED = true/' /etc/axiom/config.toml
master
set_config ". + $SMALL + {\"domain\":\"cloud.example.org\",\"wasStartButtonClicked\":1}"
check "its images are there" step pull pull_images
check "its containers start" step start containers_up
check "Nextcloud is installed" online
check "a user is made" run user docker exec -u www-data -e OC_PASS=Marker-Passw0rd-7Kq nextcloud-aio-nextcloud \
  php /var/www/html/occ user:add --password-from-env marker
occ user:info marker >"$WORK/user-before" 2>&1
mkdir -p "$(data)/marker/files"
head -c 5M /dev/urandom >"$(data)/marker/files/kept.bin"
chown -R 33:0 "$(data)/marker"
sum=$(md5sum <"$(data)/marker/files/kept.bin")
check "its file is known" step scan occ files:scan marker

say "AXIOM backs it up"
check "the backup succeeds" run backup axiom aio backup --own
check "Nextcloud runs again" online
archive=$(borg list --short "$REPO" | grep -- '-nextcloud-aio$' | tail -n 1)
check "there is an archive with AIO's name" test -n "$archive"

say "AIO restores it into empty volumes"
# shellcheck disable=SC2046
docker rm -f $(docker ps -aq --filter name=nextcloud-aio-) >/dev/null
# shellcheck disable=SC2046
docker volume rm $(docker volume ls -q --filter name=nextcloud_aio_) >/dev/null || exit 1
master
set_config ". + $SMALL + {\"borg_backup_host_location\":\"$(dirname "$REPO")\",\"borg_restore_password\":\"$BORG_PASSPHRASE\",\"backup-mode\":\"restore\",\"selected_restore_time\":\"\"}"
# What the button "restore" of the interface does.
docker exec -i $MASTER sh -c 'cat > /tmp/restore.php' <<'PHP'
<?php
require '/var/www/docker-aio/php/vendor/autoload.php';
$controller = \AIO\DependencyInjection::GetContainer()->get(\AIO\Controller\DockerController::class);
$start = new ReflectionMethod($controller, 'PerformRecursiveContainerStart');
$start->invoke($controller, 'nextcloud-aio-borgbackup', true);
PHP
check "the restore container starts" run restore-start docker exec -u www-data $MASTER php /tmp/restore.php
code=$(timeout 900 docker wait nextcloud-aio-borgbackup)
docker logs nextcloud-aio-borgbackup >"$WORK/restore.log" 2>&1
check "the restore succeeds" test "$code" = 0
[[ $code == 0 ]] || { grep -E '^rsync|failed|rror' "$WORK/restore.log" | head -n 30; tail -n 15 "$WORK/restore.log"; }
check "the images are there" step pull2 pull_images
check "the containers start" step start2 containers_up
check "Nextcloud answers again" online
check "the user is back" step user2 occ user:info marker
check "the file is back" test "$(md5sum <"$(data)/marker/files/kept.bin")" = "$sum"
finish
