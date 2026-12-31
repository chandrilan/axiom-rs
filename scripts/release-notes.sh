#!/bin/sh
# V-690: the notes of a release, to standard output. They hold every section of
# the changelog from VERSION down to, but without, the last published release.
# Fails while "## Unreleased" has entries: what is on `main` is in the program,
# so it has to be in the notes.
#
# usage: scripts/release-notes.sh VERSION LAST [CHANGELOG]
#        LAST is the version published last, empty if there is none.
set -eu
version=$1
last=$2
log=${3:-CHANGELOG.md}

awk '/^## /{p=($2=="Unreleased"); next} p && /^- /{n=1} END{exit n}' "$log" || {
  echo "$log has entries under \"Unreleased\": move them into the section of $version" >&2
  exit 1
}
notes=$(awk -v v="$version" -v last="$last" '
  /^## /{ if ($2 == v) p = 1; else if ($2 == last || last == "") { if (p) end = 1; p = 0 } }
  p
  END { if (last != "" && !end) exit 1 }
' "$log") || {
  echo "$log has no sections from $version down to ${last:-the end}" >&2
  exit 1
}
[ "$(printf '%s\n' "$notes" | grep -c '^- ')" -gt 0 ] || {
  echo "$log has no section for $version" >&2
  exit 1
}
printf '%s\n' "$notes"
