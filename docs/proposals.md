# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-363.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence GPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (open, all by the operator: old commits deleted by GitHub support, no answer yet; then the switch to public) |
| V-357 | New | Web, Pi | **Message for an unwanted open port:** the monitor alerts when the daily look of the Pi finds a port open that `web.ports` does not name (new check `ports:open`, only if the list is set), and when the look is older than three days. | So far only the page shows it (V-346), and nobody looks there every day; a port opened by mistake is exactly what should not wait. | approved (operator 2026-12-23) |
| V-348 | New | Web | **Later:** Logos of the services; order of the sections; what fails when one part fails; domains, protection, networks and mounts per service; search over everything; single devices at home; unusual traffic; what can be cleaned up; Borg disk per series; slow queries; end of support of databases; all temperatures and fans; network; the Pi as a page of its own; what the backup covers; logins at the login service; rights of the containers; release notes before an update; hide versions; weekly report. | Choice of the operator 2026-12-23 from a list of 90 proposals. | later |
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-359 | Behaviour | Web | **No names of subfolders in the view of the space (V-341):** only the main folder of every service is shown and kept, nothing below it, neither in `space.json` nor in the line about a jump in `data.json` nor packed in `web.db` (table `pack`, kind `space`); names already kept are removed. Size and growth per service stay. | Privacy: below the main folder stand names of users and albums, for example the user folders of Nextcloud. | approved (operator 2026-12-23) |
| V-356 | New | Web | **Volumes and images nobody uses,** with their size and the command that removes them. V-341 shows them only as areas without a service. | Idea from V-341. | approved (operator 2026-12-23) |
| V-358 | New | Web / Monitor | **An alert when a container starts again and again** (for example three times in an hour) or runs out of memory. V-344 only shows it; a container without a health check can restart for days unnoticed. | Idea from V-344. | approved (operator 2026-12-23) |
| V-351 | New | Web | **Read the rotated access logs once,** so that the history begins up to 89 days earlier (Caddy keeps them that long). Needs care that no request is counted twice. | Left over from V-336. | approved (operator 2026-12-23) |
| V-325 | New | Web | **Full control from the cockpit, in stages.** Needed (choice of the operator 2026-12-23): start, stop and restart a stack; live logs; update one stack now and put the previous image back; start a job or the backup now; mute alerts and accept a finding; restart the server now or tonight; edit compose with check, difference and an automatic way back; commit and push to the private stacks repository; edit `.env` files, the Caddyfile (with a check), AXIOM settings and schedule; clean up old images and volumes; browse a backup, get files back, restore a whole service; install system updates now; full Borg check; ask the Pi for a copy now; see and lift CrowdSec blocks; a shell inside a container; curves by the second; manage Authelia users. Later: new stack from a template, remove a stack with its data, Timeshift, restart the Pi, terminal. Dropped: file manager for the whole server, managing Nextcloud. **Protection:** no code per action; before a change a passkey or code (those of `axiom web enroll`) unlocks changes for one hour, checked by the root side, because a stolen session could otherwise change compose files and so become root. The service listens only on a socket for the proxy and runs without root rights; the root side knows named actions only and uses the existing locks; requests from other sites are refused; every action is in the history. Stopping something others need asks once; proxy and Authelia start again by themselves if nobody signs in anew. | Operator 2026-12-23: in principle everything on the server should be possible from the web, the relevant things first. | approved (operator 2026-12-23), after V-340 to V-347 |
| V-360 | Behaviour | Pi | **The Pi asks every 5 minutes instead of 15** (`storage-pull`, default `every 5m at :02`), and the cockpit shows when it was last heard of (`seen_at` of its greeting, already kept). With it: the alert after failed pulls goes by time (failing for 30 minutes) instead of three in a row, version and state in one connection instead of two, the waiting time of the nightly report (20 minutes) shorter, the text "every 15 minutes" from the schedule. | Operator 2026-12-23 asked for 1 or 5 minutes. At 1 minute three failures would be an alert after about 3 minutes, so at every reconnect of the router, and there would be 2880 SSH logins a day instead of 192; the copy itself is there only once a night. | open |
| V-361 | Behaviour | Web | **`axiom web update` and `axiom web space` say what they did** when started at a terminal: done, switched off, or already running. | Today all three are silent with exit code 0. | open |
| V-362 | Docs | Docs | **`sudo` in all examples of `axiom schedule`** in `configuration.md` and `operations.md`. | The command needs root even to show something; without it the examples fail (operator 2026-12-23). | open |
| V-331 | Other implementation | Web | **Passkeys with RS256 too:** the second lock knows only ES256. Some Windows computers with an old TPM offer only RS256; there the code is the way in. | Noticed while building V-328; more code for a case that may not exist here. | open |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-096 | Other behaviour | Backup | **Backup from a snapshot:** stop the services, snapshot, start them again at once, then `borg create` from the snapshot, delete the snapshot. Needs Btrfs (or LVM); database volumes and `/opt/docker` must be on it too or be copied there during the stop. In the end one archive with everything under `/`, with the original paths; the mapping of paths to services from `services.toml` stays usable. | Shorter downtime; one archive with everything would be nice. | later (needs a new installation on Btrfs) |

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
