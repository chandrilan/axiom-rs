#!/usr/bin/env python3
"""Brings the text of every GitHub release into the form of CHANGELOG.md (V-285).

One-off, run by .github/workflows/release-notes.yml, then both can go.
Versions with their own section in the changelog take it; older ones are
re-sorted from their own text, which keeps every entry.

Usage: release-notes.py [--apply]     (without --apply: only show)
"""

import json
import re
import subprocess
import sys

ORDER = ["Vor dem Update", "Neu", "Geändert", "Behoben", "Doku", "Intern"]
GROUPS = {"feat": "Neu", "fix": "Behoben", "docs": "Doku", "refactor": "Intern",
          "test": "Intern", "ci": "Intern", "chore": "Intern", "perf": "Intern",
          "build": "Intern", "style": "Intern", "revert": "Geändert"}
HEADINGS = [("Umstieg", "Vor dem Update"), ("Fehlerbehebungen", "Behoben"), ("Intern", "Intern")]
TYPED = re.compile(r"^`?(\w+)(?:\(([^)]*)\))?(!)?`?: (.*)$", re.S)


def entries(body):
    """Bullets and paragraphs as (heading above, one line)."""
    found, current, heading = [], None, ""
    for line in body.replace("\r", "").split("\n"):
        text = line.strip()
        if text.startswith("### "):
            heading = text[4:]
        if not text or text.startswith("#") or text.startswith("**Full Changelog**"):
            current = None
            continue
        bullet = re.match(r"^[-*] (.*)$", line)
        if bullet:
            found.append([heading, bullet.group(1).strip()])
            current = len(found) - 1
        elif current is None:
            found.append([heading, text])
            current = len(found) - 1
        else:
            found[current][1] += " " + re.sub(r"^[-*] ", "", text)
    return found


def convert(body):
    groups = {name: [] for name in ORDER}
    for heading, entry in entries(body):
        typed = TYPED.match(entry)
        if typed and typed.group(1) in GROUPS:
            kind, scope, bang, text = typed.groups()
            group = "Geändert" if bang else GROUPS[kind]
            entry = (f"**{scope}:** " if scope else "") + text
        else:
            group = next((name for mark, name in HEADINGS if mark in heading), "Geändert")
            if heading and group == "Geändert" and heading != "Überblick":
                entry = f"**{heading}:** {entry}"
        groups[group].append("- " + entry)
    if not any(groups.values()):
        groups["Neu"].append("- Erste Version.")
    return "\n".join(f"### {name}\n" + "\n".join(groups[name]) + "\n"
                     for name in ORDER if groups[name])


def section(log, version):
    found = re.search(rf"(?ms)^## {re.escape(version)} \([0-9-]+\)\n(.*?)(?=^## |\Z)", log)
    return found.group(1).strip() + "\n" if found else None


def main():
    apply = "--apply" in sys.argv
    with open("CHANGELOG.md", encoding="utf-8") as file:
        log = file.read()
    if "--from" in sys.argv:
        with open(sys.argv[sys.argv.index("--from") + 1], encoding="utf-8") as file:
            releases = json.load(file)
    else:
        out = subprocess.run(["gh", "api", "repos/{owner}/{repo}/releases?per_page=100"],
                             check=True, capture_output=True, text=True).stdout
        releases = json.loads(out)
    for release in releases:
        tag, old = release["tag_name"], release["body"] or ""
        new = section(log, tag.lstrip("v"))
        if new is None:
            if old.startswith("### "):
                continue
            new = convert(old)
        if new.strip() == old.strip():
            continue
        print(f"{tag}: {len(old)} -> {len(new)} characters")
        if apply:
            subprocess.run(["gh", "release", "edit", tag, "--notes-file", "-"],
                           input=new, check=True, text=True)


if __name__ == "__main__":
    main()
