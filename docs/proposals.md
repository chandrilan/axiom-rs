# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-352.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence GPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (open, all by the operator: old commits deleted by GitHub support, no answer yet; then the switch to public) |
| V-340 | New | Web | **The map as a real scene:** layers of the zones in space (WebGL), to turn, zoom and move, zooming in shows the containers of a service; the flat map stays for weak devices. Every point on a line is a real request, its colour the answer. Full screen. The night as a film over the map. A world map of the requests (a country database on the server, nothing asked outside). A moving picture of load, requests and temperature at the top. Connections to the outside (mail, DNS, registries, federation). | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23), next |
| V-341 | New | Web | **Who uses the space:** per service everything together (volumes, bind mounts, data disk, image, database), measured at night; the disks as areas to click into; growth per service in GB a month; for a jump the folder that grew; SMART values over time and RAID; read and write load per disk with the containers behind it. | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23) |
| V-342 | New | Web | **Databases:** Size per database over time with the ten largest tables; connections and their limit. | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23) |
| V-343 | New | Web | **A running service instead of a file every minute:** new requests after a second, and a search over all requests ever kept (service, status, address, path, time). Without root rights and network, over a socket like the second lock. | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23) |
| V-344 | New | Web | **Server:** Containers that restart again and again or ran out of memory; time of the system start per service; open packages and security updates; power use from the counter of the processor (the whole server only with a measuring socket). | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23) |
| V-345 | New | Web | **Backup:** Per service the chain original, Borg, Pi with the age of each; what changed between two nights; how long every service was really away; estimated time of a complete restore. | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23) |
| V-346 | New | Web | **Security:** Decisions of CrowdSec; logins over SSH; the unlocked browsers with a button to lock each; open ports seen from the Pi against the wanted ones; a log of every change over web or command line. | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23) |
| V-347 | New | Web | **Messages:** A message links to its place in the cockpit; one message with the cause instead of many for its effects; a calendar of the disturbances; history of the updates with failures after them. | Choice of the operator 2026-12-23 from a list of 90 proposals. | approved (operator 2026-12-23) |
| V-348 | New | Web | **Later:** Logos of the services; order of the sections; what fails when one part fails; domains, protection, networks and mounts per service; search over everything; single devices at home; unusual traffic; what can be cleaned up; Borg disk per series; slow queries; end of support of databases; all temperatures and fans; network; the Pi as a page of its own; what the backup covers; logins at the login service; rights of the containers; release notes before an update; hide versions; weekly report. | Choice of the operator 2026-12-23 from a list of 90 proposals. | later |
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-350 | New | Web | **Shorten foreign addresses after 90 days** (203.0.113.0 instead of 203.0.113.9). Since V-336 the addresses of all visitors are kept for good, also those of public websites. Everything else would stay. | Left over from V-336. | open |
| V-351 | New | Web | **Read the rotated access logs once,** so that the history begins up to 89 days earlier (Caddy keeps them that long). Needs care that no request is counted twice. | Left over from V-336. | open |
| V-325 | New | Web | **Full control from the cockpit, in stages.** Needed (choice of the operator 2026-12-23): start, stop and restart a stack; live logs; update one stack now and put the previous image back; start a job or the backup now; mute alerts and accept a finding; restart the server now or tonight; edit compose with check, difference and an automatic way back; commit and push to the private stacks repository; edit `.env` files, the Caddyfile (with a check), AXIOM settings and schedule; clean up old images and volumes; browse a backup, get files back, restore a whole service; install system updates now; full Borg check; ask the Pi for a copy now; see and lift CrowdSec blocks; a shell inside a container; curves by the second; manage Authelia users. Later: new stack from a template, remove a stack with its data, Timeshift, restart the Pi, terminal. Dropped: file manager for the whole server, managing Nextcloud. **Protection:** no code per action; before a change a passkey or code (those of `axiom web enroll`) unlocks changes for one hour, checked by the root side, because a stolen session could otherwise change compose files and so become root. The service listens only on a socket for the proxy and runs without root rights; the root side knows named actions only and uses the existing locks; requests from other sites are refused; every action is in the history. Stopping something others need asks once; proxy and Authelia start again by themselves if nobody signs in anew. | Operator 2026-12-23: in principle everything on the server should be possible from the web, the relevant things first. | approved (operator 2026-12-23), after V-340 to V-347 |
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
