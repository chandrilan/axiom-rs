# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-382.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence AGPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (2026-12-25: a new repository of the same name replaces the request to GitHub support; it only holds what `main` and the tags reach. Tags and releases are there, the signing key is new. Public since 2026-12-25. Open: the next release and its installation by hand on server and Pi, no own runner there (V-376), then delete the old repository and withdraw the request) |
| V-348 | New | Web | **Later:** Logos of the services; order of the sections; what fails when one part fails; domains, protection, networks and mounts per service; search over everything; single devices at home; unusual traffic; what can be cleaned up; Borg disk per series; slow queries; end of support of databases; all temperatures and fans; network; the Pi as a page of its own; what the backup covers; logins at the login service; rights of the containers; release notes before an update; hide versions; weekly report. | Choice of the operator 2026-12-23 from a list of 90 proposals. | later |
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-325 | New | Web | **Full control from the cockpit, in stages.** Needed (choice of the operator 2026-12-23): start, stop and restart a stack; live logs; update one stack now and put the previous image back; start a job or the backup now; mute alerts and accept a finding; restart the server now or tonight; edit compose with check, difference and an automatic way back; commit and push to the private stacks repository; edit `.env` files, the Caddyfile (with a check), AXIOM settings and schedule; clean up old images and volumes; browse a backup, get files back, restore a whole service; install system updates now; full Borg check; ask the Pi for a copy now; see and lift CrowdSec blocks; a shell inside a container; curves by the second; manage Authelia users. Later: new stack from a template, remove a stack with its data, Timeshift, restart the Pi, terminal. Dropped: file manager for the whole server, managing Nextcloud. **Protection:** no code per action; before a change a passkey or code (those of `axiom web enroll`) unlocks changes for one hour, checked by the root side, because a stolen session could otherwise change compose files and so become root. The service listens only on a socket for the proxy and runs without root rights; the root side knows named actions only and uses the existing locks; requests from other sites are refused; every action is in the history. Stopping something others need asks once; proxy and Authelia start again by themselves if nobody signs in anew. | Operator 2026-12-23: in principle everything on the server should be possible from the web, the relevant things first. | approved (operator 2026-12-23), after V-340 to V-347 |
| V-331 | Other implementation | Web | **Passkeys with RS256 too:** the second lock knows only ES256. Some Windows computers with an old TPM offer only RS256; there the code is the way in. | Noticed while building V-328; more code for a case that may not exist here. | approved (operator 2026-12-25; modest compatibility improvement, implement if the change remains small) |
| V-377 | New | Tests | **A test compares the state files that `scripts/real-tests.sh` names with `registry::ITEMS`,** so that `make check` fails at once when a file is removed that the scenarios still expect. | 2026-12-24: V-319 removed `log-errors`, the scenarios still looked for it; that only showed days later, in a run of 25 minutes right before a release. | approved (operator 2026-12-25; small preventive test) |
| V-378 | New | Monitor / Storage | **Btrfs RAID1 as the data disk of the server:** if `DATA_MOUNT` is Btrfs with several devices, the monitor checks it every ten minutes: a device path gone, `btrfs device stats` rising, a member back under a new path, data or metadata not RAID1. It alerts at once over the usual channels. `storage scrub` can also run monthly on a `service-node` for this mount; `health accept` covers its counters. Reuses the Btrfs reading of the Pi instead of a second one. | Btrfs keeps running on one device and `/proc/mdstat` knows nothing about it: without this a dropout stays unnoticed. | approved (operator 2026-12-25; first Btrfs follow-up after the server migration is complete) |
| V-379 | New | Recovery | **Rejoin a dropped Btrfs member automatically** (after V-378, `--dry-run`, off by default). Only if all members are present again and stable for 10 minutes and no backup, check or update is running: stop everything that uses the mount, unmount, mount normally, start, scrub in the background; convert non-RAID1 chunks back; reset the counters only after a clean scrub; report every step. At most one automatic try per day. Never a lazy unmount, never `-o degraded`, never a reboot by itself: on any failure the services come back and the alert says what to do. | Disk/USB dropout: Btrfs does not take a returned device back into a mounted file system. | approved (operator 2026-12-25; strictly after the Btrfs migration and V-378) |
| V-380 | New | Tests | **Shortened names in recordings:** `tests/fixtures_no_secrets.rs` also reports names cut off with `…` (Docker shortens mounts and commands that way), unless the visible part is on a list of allowed beginnings. | The anonymizing of 2026-12-22 replaced whole names; a shortened one slipped through and was only found by a search before publishing. | open |
| V-381 | New | Web | **The cockpit links its source:** a small link "Source code" with the running version, taken from `repository!`, so that a fork only changes one place. | AGPL section 13: whoever runs a changed version must offer its source to the users who reach it over the network; with the link built in, a fork does that by itself. | open |
| V-096 | Other behaviour | Backup | **Backup from a snapshot:** stop the services, snapshot, start them again at once, then `borg create` from the snapshot, delete the snapshot. Needs Btrfs (or LVM); database volumes and `/opt/docker` must be on it too or be copied there during the stop. In the end one archive with everything under `/`, with the original paths; the mapping of paths to services from `services.toml` stays usable. | Shorter downtime; one archive with everything would be nice. | approved (operator 2026-12-25; after the Btrfs migration is complete; independent of V-378 and V-379) |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
| V-023 | Schedule | One systemd timer per job instead of AXIOM's own tick. | rejected 2026-12 |
| V-025 | Log | Log to the journal instead of files. | rejected 2026-12 |
| V-032 | Updates | The rollback checks itself regularly. | unnecessary, should not happen |
| V-062 | Backup | No emergency prune before a new archive. | the order stays: prune first, then create |
| V-064 | Apps | Protection of its own against a second `occ` process in the container. | the app locks itself |
| V-075 | Monitor | A Compose stack counts as healthy only if all its permanent services run. | too little benefit |
| V-076 | State | Do not tie the run marker to `/proc/<pid>` alone. | practically impossible to happen |
| V-083 | Offsite | A long-lived offsite session instead of a pull time. | replaced by V-125, no permanent SSH session |
| V-097 | Pi | AXIOM keeps the backup disk awake. | probably unnecessary |
| V-119, V-269 | Monitor | Own rules per check (`monitor.toml`, `[[monitor.check]]`). | nobody used them |
| V-131 | Backup | AXIOM and AIO share one Borg cache. | no real problem |
| V-153 | History | Do not write administrative data at every start. | harmless |
| V-187 | Backup / updates | The quarterly full Borg check no longer holds up the apt security updates: `updates` may run apt only meanwhile, and the report counts the postponed nights. | 2026-12-20: fine as it is |
| V-267 | Nightly report | Timeshift with the size of the new snapshot. | needs a `du` over two snapshots every night |
| V-271 | Check | `axiom check` warns if the Timeshift snapshots are on the system disk. | 2026-12-22 |
| V-275 | Recovery | Recover without AIO if no master container was ever seen. | replaced by the switch of V-298 |
| V-279 | Monitor | Log check of all running containers without a list. | 2026-12-22 |
| V-280 | Monitor | Mute single checks with `[monitor] mute`. | 2026-12-22 |
| V-289 | CI | Save Actions minutes ("real tests" without a weekly run, no repeated check in the release). | Actions are free for a public repository |
| V-355 | Backup / Web | The largest new or changed files per service of the last night, from `borg diff`. | 2026-12-23: privacy, file names do not belong into the cockpit |
| V-374 | Tests | Rehearse the total loss: a scenario that deletes everything and brings it back from the Borg repository alone. | 2026-12-24: not the job of AXIOM |
