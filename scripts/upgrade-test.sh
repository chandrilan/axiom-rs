#!/usr/bin/env bash
# V-404: an installation of the last release is updated to the new binary; its
# units, its state and its repository must go on working. ONLY for a machine
# that is thrown away afterwards (see real-tests.sh).
#
# Usage: AXIOM_REAL_TESTS=throwaway-machine scripts/upgrade-test.sh OLD NEW
set -uo pipefail
# shellcheck source=scripts/test-lib.sh
source "$(dirname "$0")/test-lib.sh"
[[ -x "${1:-}" && -x "${2:-}" ]] || { echo "Usage: $0 OLD NEW" >&2; exit 2; }
install -m 0755 "$1" /usr/local/bin/axiom
new=$(realpath "$2")

say "The last release: $(axiom version)"
disks
web_service
configure '["service-node"]'
hold_packages
check "old: setup enables the units" run old-enable axiom setup --enable-timers
check "old: the backup succeeds" run old-backup axiom backup run
check "old: the service runs" runs

say "Update to $("$new" version)"
check "the new binary installs itself" run install "$new" self-update
check "it is the installed one" cmp -s "$new" /usr/local/bin/axiom
check "the old one is kept" test -x /usr/local/bin/axiom.prev
# The step every release with new units asks for.
check "setup enables the units" run enable axiom setup --enable-timers
units_are_up
check "the configuration is still valid" run validate axiom config validate
check "the backup succeeds" run backup axiom backup run
check "the service runs" runs
check "a file of the backup of the old version comes back" run restore axiom restore get latest "${STACK#/}/data/file.txt" --to "$WORK/back"
# Failed units of the runner itself would block the updates.
# A virtual machine has no microcode: needrestart leaves its line out, and
# AXIOM does not accept that (V-415).
cat > /usr/local/sbin/needrestart <<'SH'
#!/bin/sh
out=$(/usr/sbin/needrestart "$@"); status=$?
printf '%s\n' "$out"
case "$*" in *-b*) printf '%s\n' "$out" | grep -q '^NEEDRESTART-UCSTA:' || echo 'NEEDRESTART-UCSTA: 0' ;; esac
exit $status
SH
chmod 755 /usr/local/sbin/needrestart
systemctl reset-failed
check "the nightly run succeeds" run nightly axiom nightly
check "the monitor runs" run monitor axiom monitor run

say "And back"
check "the old binary comes back" run rollback axiom self-update --rollback
check "it can still back up" run back-backup axiom backup run
finish
