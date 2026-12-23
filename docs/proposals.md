# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-316.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence GPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (open, all by the operator: old commits deleted by GitHub support, no answer yet; then the switch to public) |
| V-310 | Other behaviour | Schedule / Pi | **A busy job is not a failed job:** a scheduled `storage pull` (and every job with its own lock) that finds the lock held logs it and ends 0, without job result and alert. "Busy" gets an exit code of its own instead of 3, which already means "configuration". Makes the special mapping in `pull_exit` simpler. | Found while reading the code for the incident of 2026-12-22 (class: clashing runs); that exit 3 was most likely a configuration error. | open |
| V-311 | Other behaviour | Monitor | Units that must be active depend on the role: a `storage-node` does not need `docker` (today `docker`, `cron`, `ssh` on every machine). | A Pi without Docker reports `service docker` for ever. | open |
| V-312 | Other behaviour | Monitor | The finding of a failed job names the reason (the last error line of the run), not only the exit code and "`axiom history` and the incident folder". | For exit 3 there is no incident; the message explains nothing. | open |
| V-313 | New | Pi / check | `axiom check` on the Pi warns if `unattended-upgrades.service` or `apt-daily-upgrade.timer` is enabled next to `storage-apt`; the installation text disables both (today only the timer). | Two apt updaters; the service was found in state `failed`. | open |
| V-314 | Other behaviour | Monitor | A check that no longer exists (removed by an update or from the configuration) is closed at the next run, instead of staying under "Other open problems" with its old text for up to seven days (today only `health:` and `script:` are closed). The special list of dynamic prefixes becomes obsolete. | After an update the Pi still reported `pi:reboot-required`, a check removed with V-263. | open |
| V-315 | Other behaviour | Schedule / monitor | A scheduled job that ends on an invalid configuration (exit 3) alerts only if it is still invalid at the next monitor run or job start, so that editing `config.toml` does not raise a job failure; a lasting error still alerts. | One start while the file was being edited (duplicate key) was reported as a failed `storage-pull`. | open |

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
