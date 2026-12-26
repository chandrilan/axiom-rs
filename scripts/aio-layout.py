#!/usr/bin/env python3
"""V-411: AXIOM writes AIO's archive itself. Compare what it assumes about
AIO's layout with AIO's current sources; a difference means that AXIOM has to
follow. Needs the network; run weekly by the workflow "real tests"."""

import json
import pathlib
import re
import sys
import urllib.request

UPSTREAM = "https://raw.githubusercontent.com/nextcloud/all-in-one/main/"
OWN = pathlib.Path(__file__).resolve().parent.parent / "src/aio/control/own.rs"


def fetch(path):
    with urllib.request.urlopen(UPSTREAM + path, timeout=60) as answer:
        return answer.read().decode()


def rust_list(source, name):
    body = re.search(rf"const {name}: \[&str; \d+\] = \[(.*?)\];", source, re.S)
    return set(re.findall(r'"([^"]+)"', body.group(1)))


def main():
    own = OWN.read_text()
    data = re.search(r'const DATA: &str = "([^"]+)"', own).group(1)
    wrong = []

    services = json.loads(fetch("php/containers.json"))["aio_services_v1"]
    borg = next(s for s in services if s["container_name"] == "nextcloud-aio-borgbackup")
    upstream = {
        v["destination"].removeprefix("/nextcloud_aio_volumes/")
        for v in borg["volumes"]
        if v["destination"].startswith("/nextcloud_aio_volumes/")
    }
    for service in services:
        upstream.update(service.get("backup_volumes", []))
    volumes = rust_list(own, "VOLUMES") | {data}
    if volumes != upstream:
        wrong.append(f"volumes: AIO {sorted(upstream)}, AXIOM {sorted(volumes)}")

    lines = fetch("Containers/borgbackup/borg_excludes").splitlines()
    excluded = {line for line in lines if line and not line.startswith("#")}
    script = fetch("Containers/borgbackup/backupscript.sh")
    excluded.update(
        e.removeprefix("/") for e in re.findall(r'--exclude "(/nextcloud_aio_volumes/[^"]+?[^/])"', script)
    )
    mine = rust_list(own, "EXCLUDES")
    if mine != excluded:
        wrong.append(f"excludes: only AIO {sorted(excluded - mine)}, only AXIOM {sorted(mine - excluded)}")

    for needed in ['"::$CURRENT_DATE-nextcloud-aio"', "database-dump.sql", "export.failed", ".noaiobackup"]:
        if needed not in script:
            wrong.append(f"backupscript.sh no longer has {needed}")
    daily = fetch("Containers/mastercontainer/daily-backup.sh")
    for needed in ["STOP_CONTAINERS", "START_CONTAINERS", "AUTOMATIC_UPDATES", "Daily backup script has finished"]:
        if needed not in daily:
            wrong.append(f"daily-backup.sh no longer has {needed}")

    for line in wrong:
        print(line)
    print("AIO's layout differs from what AXIOM assumes." if wrong else "AIO's layout is as AXIOM assumes.")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
