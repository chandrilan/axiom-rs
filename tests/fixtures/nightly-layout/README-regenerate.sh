#!/usr/bin/env bash
# Runs the Bash layout over each case; prints TEXT and HTML to /tmp/layout/out/<case>.{text,html}
set -u
ROOT=/home/claude/axiom
mkdir -p /tmp/layout/out
html_escape() {
    local text=$1
    text=${text//&/\&amp;}
    text=${text//</\&lt;}
    text=${text//>/\&gt;}
    text=${text//\"/\&quot;}
    REPLY=${text//$'\n'/<br/>}
}
nightly_format_duration() {
    local total=$1
    if (( total >= 3600 )); then
        printf -v REPLY '%dh %02dm %02ds' $((total / 3600)) $((total % 3600 / 60)) $((total % 60))
    elif (( total >= 60 )); then
        printf -v REPLY '%dm %02ds' $((total / 60)) $((total % 60))
    else
        printf -v REPLY '%ds' "$total"
    fi
}
date() { echo "2026-12-10 03:04"; }
declare -A CONFIG=([HOSTNAME]=debian-server)
source "$ROOT/lib/layout.sh"
while read -r name; do
    mapfile -t meta < "/tmp/layout/$name.meta"
    status=${meta[0]}; summary=${meta[1]}; dur=${meta[2]}; NIGHTLY_FAILED=${meta[3]}; NIGHTLY_NOTE=${meta[4]:-}
    nightly_compose_message "/tmp/layout/$name.facts" "$status" "$summary" "$dur"
    printf '%s' "$NIGHTLY_MESSAGE_TEXT" > "/tmp/layout/out/$name.text"
    printf '%s' "$NIGHTLY_MESSAGE_HTML" > "/tmp/layout/out/$name.html"
done < /tmp/layout/cases.txt
