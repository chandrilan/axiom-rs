# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-328.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence GPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (open, all by the operator: old commits deleted by GitHub support, no answer yet; then the switch to public) |
| V-324 | New | Web | **Web cockpit, read only:** AXIOM writes a redacted snapshot (`status`, monitor findings, last night, backup states, schedule, versions, Pi, trends from the history) as JSON once a minute, next to a page embedded in the binary; the existing reverse proxy serves both as static files behind Authelia (`two_factor`), the page fetches the JSON again by itself. No web server in AXIOM, no open port, no process with root rights reachable from the network, no script or font from elsewhere. Centre of the page is a connected live map (proxy, services, databases, disks, offsite copy) on which the last night can be replayed. Off by default (`WEB_ENABLED`). The snapshot is built from a fixed list of fields, never from raw files or logs. Matrix, mail, ntfy and the heartbeat stay the alert channels, because the page is gone when the server, the proxy or Authelia is down. | Vision of the operator 2026-12-23: everything at a glance, visually impressive. The data exists already, spread over many commands. | approved (operator 2026-12-23; the look is settled first with a clickable draft) |
| V-325 | New | Web | **Full control from the cockpit, in stages (after V-324).** 1: start, stop, restart, update and roll back a stack, live logs, start jobs, mute alerts, restart the server. 2: edit compose files (check, difference, apply, health check, automatic way back, commit and push to the private stacks repository), AXIOM settings and schedule. 3: browse and restore backups, system updates. 4: only what is still missed, such as a terminal. The operator picks per action: need, later or drop. **Protection:** the login with 2FA (Authelia) counts, no code per action, a trusted laptop stays signed in. Without extra clicks: the service listens only on a socket for the proxy, runs without root rights and hands named actions to a root side that checks them and uses the existing locks; requests from other sites are refused; every action is in the history. Stopping something others need asks once; proxy and Authelia start again by themselves if nobody signs in anew. Looking needs only the login; before a change a passkey or a 2FA code unlocks changes for one hour, checked by the root side, because whoever has a stolen session could otherwise change compose files and so become root (operator 2026-12-23). | Operator 2026-12-23: in principle everything on the server should be possible from the web, the relevant things first; a code per action is impractical. Replaces the narrow first version of this proposal. | open (direction and unlocking agreed; the operator is choosing the actions) |
| V-326 | New | Web | **Evaluate the Caddy access log:** AXIOM reads the JSON access log continuously (position remembered, rotation safe) and shows who came, what was decided (answered, login, refused, blocked, failed) and which service answered: live lines in plain words, requests, answer times, errors and bytes per service, attackers with their attempts. Known devices get names in the configuration. Query strings are dropped before anything is stored, because they can hold tokens; single requests are kept for 14 days, after that only sums without addresses. | Wish of the operator 2026-12-23. The log holds the only view of the services from outside, and nobody reads it. | open (wish of the operator; to confirm: 14 days, names of devices) |
| V-327 | New | Web / history | **Measure more and join it:** one sample per minute of processor, memory, network, temperatures, disks, containers and databases into a database of its own (minutes for 30 days, then hours), each value with its usual range calculated from the past. On one time axis with the Caddy log and the events of AXIOM, and conclusions from it with their evidence: failed requests of real people during the backup and a quieter time for it, what slows a service, growth per service and when a disk is full. A conclusion is shown, it never alerts and never acts by itself. | Wish of the operator 2026-12-23: far more data, collected and calculated. The value is in joining sources, which no single tool here does. | open (wish of the operator; depends on V-324, the traffic part on V-326) |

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
