#!/usr/bin/env bash
# V-405: every call of a real program during a backup is broken once: it fails,
# it answers only half, or AXIOM is killed right there. Stand-ins in
# /usr/local/sbin, first in AXIOM's PATH, count the calls. Afterwards always:
# the service runs, after the recovery (which the tick runs anyway) the next
# backup succeeds, and the repository is
# sound. Hangs are not injected: AXIOM's time limits are hours. ONLY for a
# machine that is thrown away afterwards (see real-tests.sh).
#
# Usage: AXIOM_REAL_TESTS=throwaway-machine scripts/fault-tests.sh PATH_TO_AXIOM
set -uo pipefail
# shellcheck source=scripts/test-lib.sh
source "$(dirname "$0")/test-lib.sh"
[[ -x "${1:-}" ]] || { echo "Usage: $0 PATH_TO_AXIOM" >&2; exit 2; }
install -m 0755 "$1" /usr/local/bin/axiom

disks
web_service
configure '["service-node"]'
check "the backup succeeds without faults" run first axiom backup run

FAULT=$WORK/fault
mkdir -p "$FAULT"
for tool in docker borg rsync mount umount findmnt df systemctl; do
  real=$(PATH=/usr/sbin:/usr/bin:/sbin:/bin command -v "$tool") || continue
  cat > "/usr/local/sbin/$tool" <<SH
#!/bin/bash
# Only calls made by AXIOM itself are counted and broken.
if [[ -e $FAULT/armed && \$(cat /proc/\$PPID/comm) == axiom ]]; then
  n=\$(( \$(cat $FAULT/count) + 1 )); echo \$n > $FAULT/count
  if [[ \$n == \$(cat $FAULT/at) ]]; then
    rm $FAULT/armed
    echo "$tool \$*" > $FAULT/hit
    case \$(cat $FAULT/mode) in
      fail) echo "injected fault" >&2; exit 1 ;;
      half) out=\$($real "\$@"); printf '%s' "\${out:0:\$(( \${#out} / 2 ))}"; exit 0 ;;
      kill) kill -KILL \$PPID; exit 1 ;;
    esac
  fi
fi
exec $real "\$@"
SH
  chmod 755 "/usr/local/sbin/$tool"
done

# arm MODE AT
arm() { echo "$1" > "$FAULT/mode"; echo "$2" > "$FAULT/at"; echo 0 > "$FAULT/count"; rm -f "$FAULT/hit"; : > "$FAULT/armed"; }

arm fail 0
check "a counted backup succeeds" run count axiom backup run
rm -f "$FAULT/armed"
calls=$(cat "$FAULT/count")
say "$calls calls of real programs in one backup"
check "the calls are counted" test "$calls" -gt 3

for mode in fail half kill; do
  for n in $(seq "$calls"); do
    arm "$mode" "$n"
    timeout 900 axiom backup run > "$WORK/faulted.log" 2>&1; status=$?
    rm -f "$FAULT/armed"
    hit=$(cat "$FAULT/hit" 2>/dev/null || echo "not reached")
    say "$mode at call $n (exit $status): ${hit:0:150}"
    [[ $status -eq 124 ]] && bad "AXIOM hangs"
    # What the tick does within ten minutes (the job recovery-check).
    check "the recovery succeeds" run recover axiom boot recover
    check "the service runs" runs
    # A case that stays broken is counted, then the marker goes, so that it
    # does not fail every case after it.
    check "the next backup succeeds" run next axiom backup run || rm -f /var/lib/axiom/active-run
    check "the repository is sound" run borg-check borg check "$REPO"
    # Do not let one broken state fail every case after it.
    docker compose -f "$STACK/compose.yml" up -d >/dev/null 2>&1
  done
done
finish
