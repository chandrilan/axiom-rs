# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-307.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence GPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (open, all by the operator: old commits deleted by GitHub support, no answer yet; then the switch to public) |
| V-304 | Other behaviour | Schedule / jobs | **Scripts are found in folders and planned with `axiom schedule`:** `config.toml` names the script folders (one or more, default `/opt/scripts`). Every top-level `*.sh` is listed by `axiom schedule`, at the bottom under a separator; subfolders (libraries) are not, and neither are the names in an ignore file in the folder (`.axiomignore`, one file name per line). A header line in the script holds its defaults: `# axiom: time=mon 05:00 timeout=2h when-idle` (also `exclusive`, `alert-after=3`, `catchup=3h`). A script with a time is **on** with it, without any further step; one without a header is listed as off, without a time. There is **no subcommand** for scripts: `NAME "sun 04:00"`, `NAME catchup 3h`, `off`, `default`, `run`, `pause` work as for built-in jobs. AXIOM never writes into a script: only deviations of time and catch-up go into `schedule.conf`; the other options are changed in the header alone. A line in `schedule.conf` for a script that is not there is reported, does not make the file invalid and is kept when AXIOM saves the file (today a bad `[[job]]` table loses the lines of all own jobs at the next change); `NAME default` removes it. A bad header, or a planned script that is gone, makes the monitor alert; all other jobs go on. Two scripts with one name, or a name of a built-in job, do not start. Ownership check and exit status 75 stay. `[[job]]` tables and the command `axiom job` go, without an automatic takeover: the headers are written into the scripts before the update (older versions ignore them), and `axiom check` names tables that are left. | Operator 2026-12-22: no separate step to add a job; what lies in the folder is planned with its own default, changes are kept by AXIOM. | open |
| V-306 | Removal | Schedule / CLI | Remove what is left of the jobs that moved to scripts: the `MOVED` list in `tick/conf.rs`, the leftover `previews-state`, the outdated "two signup settings" comment in `config/schema.rs`, and all pointers for old command names (`moved` in `cli/dispatch.rs`, V-255; meant for one release, in since 0.9.0). After V-304, which stops unknown lines from making `schedule.conf` invalid. Before the update the operator deletes `previews-state` on the server. | The job logic itself is gone; only the transition code remains. | approved (after V-304) |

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
