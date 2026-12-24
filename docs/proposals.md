# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-370.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence GPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (open, all by the operator: old commits deleted by GitHub support, no answer yet; then the switch to public) |
| V-357 | New | Web, Pi | **Message for an unwanted open port:** the monitor alerts when the daily look of the Pi finds a port open that `web.ports` does not name (new check `ports:open`, only if the list is set), and when the look is older than three days. | So far only the page shows it (V-346), and nobody looks there every day; a port opened by mistake is exactly what should not wait. | approved (operator 2026-12-23) |
| V-348 | New | Web | **Later:** Logos of the services; order of the sections; what fails when one part fails; domains, protection, networks and mounts per service; search over everything; single devices at home; unusual traffic; what can be cleaned up; Borg disk per series; slow queries; end of support of databases; all temperatures and fans; network; the Pi as a page of its own; what the backup covers; logins at the login service; rights of the containers; release notes before an update; hide versions; weekly report. | Choice of the operator 2026-12-23 from a list of 90 proposals. | later |
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-356 | New | Web | **Volumes and images nobody uses,** with their size and the command that removes them. V-341 shows them only as areas without a service. | Idea from V-341. | approved (operator 2026-12-23) |
| V-358 | New | Web / Monitor | **An alert when a container starts again and again** (for example three times in an hour) or runs out of memory. V-344 only shows it; a container without a health check can restart for days unnoticed. | Idea from V-344. | approved (operator 2026-12-23) |
| V-325 | New | Web | **Full control from the cockpit, in stages.** Needed (choice of the operator 2026-12-23): start, stop and restart a stack; live logs; update one stack now and put the previous image back; start a job or the backup now; mute alerts and accept a finding; restart the server now or tonight; edit compose with check, difference and an automatic way back; commit and push to the private stacks repository; edit `.env` files, the Caddyfile (with a check), AXIOM settings and schedule; clean up old images and volumes; browse a backup, get files back, restore a whole service; install system updates now; full Borg check; ask the Pi for a copy now; see and lift CrowdSec blocks; a shell inside a container; curves by the second; manage Authelia users. Later: new stack from a template, remove a stack with its data, Timeshift, restart the Pi, terminal. Dropped: file manager for the whole server, managing Nextcloud. **Protection:** no code per action; before a change a passkey or code (those of `axiom web enroll`) unlocks changes for one hour, checked by the root side, because a stolen session could otherwise change compose files and so become root. The service listens only on a socket for the proxy and runs without root rights; the root side knows named actions only and uses the existing locks; requests from other sites are refused; every action is in the history. Stopping something others need asks once; proxy and Authelia start again by themselves if nobody signs in anew. | Operator 2026-12-23: in principle everything on the server should be possible from the web, the relevant things first. | approved (operator 2026-12-23), after V-340 to V-347 |
| V-366 | New | Web | **Activity of the databases on the map and in the film:** once a minute the counters the databases keep anyway (PostgreSQL `pg_stat_database`, MariaDB `Questions`, Redis/Valkey `total_commands_processed`), shown as queries per second and as points between service and database in that rhythm. No single queries and no texts of them. | Operator 2026-12-23 asked for it. One `docker exec` per database and minute; single queries would need a log of every statement, which costs much and holds contents. | approved (operator 2026-12-24; not to be built yet) |
| V-367 | Behaviour | Web | **Requests of the server itself get an origin of their own on the map** instead of coming from "At home". | They are told apart already (`server`) and can be left out on the page "Traffic", but the map and its numbers count them as home. | approved (operator 2026-12-24; not to be built yet) |
| V-368 | New | Web | **Play any of the last nights,** not only the newest. | Idea from V-365; a night that went wrong is the one worth watching. | approved (operator 2026-12-24; not to be built yet) |
| V-369 | New | AIO / CLI | **`axiom restart aio\|services\|all\|NAME`:** (NAME: one managed Compose project) stop, apply the Compose file again, start, in one command and under one lock. For AIO the Compose file of the master container is found through its label (`com.docker.compose.project.config_files`), `docker compose up -d` applies it, AXIOM waits until the master container answers, and AIO is started again even if applying the file failed. | Operator 2026-12-24: after a change to the configuration of the master container everything shall be loaded again quickly. Today that is `stop aio`, `docker compose up -d` and `start aio` by hand, and `start aio` refuses while the master container is still coming up. | approved (operator 2026-12-24, single services too; not to be built yet) |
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
