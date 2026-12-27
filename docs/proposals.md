# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-490.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-488 | Other behaviour | CLI / Backup | **`axiom backup check` started by hand says how long the last one took** and that Ctrl+C stops it without harm, before it starts. | Operator 2026-12-27: started by accident, about two hours, and it was not clear whether stopping it is safe. | open |
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-408 | Other behaviour | CI / Release | **A release also needs green `disk tests`** for the storage code it contains, like the real-program scenarios (V-373). | The workflow runs on push and weekly, but `release` does not wait for it: a release can go out while it is running or red. | rejected (operator 2026-12-26: a release does not wait for the disk tests) |
| V-411 | Other implementation | AIO / Backup | **AXIOM backs up Nextcloud AIO itself, the rest.** Implemented behind `AIO_OWN_BACKUP` (off), with `axiom aio backup --own` for the trial: see `docs/operations.md`. Open: the switch; once it has run for a while, remove AIO's daily backup from AXIOM with its Borg log check, the `aio-borg` lock as a lock of its own, the freshness marker and the `aio-backup` step, and let `axiom restore` restore AIO by itself (see V-398). | Question of the operator 2026-12-26: only one downtime, and short, because Nextcloud no longer waits for Borg. | in progress; a test restore is no condition for the switch, but the operator wants to test first (operator 2026-12-27) |
| V-480 | New | Tests | **A weekly "bad night" scenario with real programs:** a whole night (backup, update, jobs and monitor at once) while the disk is kept busy, then each with one disturbance: Docker restarts, the network drops, the backup disk vanishes or fills, the run is killed. Checked each time: no service stands longer than needed, no event and no message is lost, the next run cleans up. Every incident adds its case there. | Operator 2026-12-27: longer tests with real situations. The locked history and the slow ticks of today only showed on the real server, with several runs at once on a busy disk. | approved (operator 2026-12-27: after release 0.32.0) |
| V-481 | New | Tests / Storage | **The Btrfs cases still missing, with real Btrfs in a VM:** blocks of one disk damaged and repaired by scrub, with the message and `axiom health accept` after it; a file system that can make no new chunk until `storage-balance` frees it; a dead disk replaced by the manual; defrag while snapshots and a backup run. | Question of the operator 2026-12-27 whether all Btrfs cases are tested: these are only tested against imitated answers or once by hand. | approved (operator 2026-12-27: with V-480, after release 0.32.0) |
| V-489 | Other behaviour | CI | **`real tests` no longer on every push:** once a night if the program changed since the last green run (`scripts/real-tests-needed.sh`), by hand when wanted, and as before in `release`. `check`, `secrets`, the path-filtered tests and the weekly runs stay. | Operator 2026-12-27 asked whether the pipeline is still worth it in daily work. The repository is public, runs cost nothing; but on 2026-12-27 `real tests` ran 18 times at about 27 min, 8 of them cancelled by the next push. Price: a break shows the next morning or at the release, with several commits to search. | open |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
| V-392 | Storage | Take up a returned Btrfs device only when the nightly run has the services stopped anyway. | 2026-12-26: it shall be taken up at once; `dm-multipath` does that without a stop (V-395) |
| V-393 | Storage | Rejoin without any stop with `btrfs replace`, the returned disk treated as a new one. | 2026-12-26: `dm-multipath` (V-395) does this better, without a full copy. Tried in the VM: the new disk away longer than the queue time during the copy turns the file system read only (`DECISIONS.md`) |
| V-394 | Web / Pi | A page in the cockpit for the Pi: processor, memory, temperature and SMART of its disk, measured and sent by the Pi. | Operator 2026-12-27: not wanted. |
| V-464 | Storage / Tests | Mount the data mirror with `notreelog` against the fsync that btrfs can lose when a disk of the mirror drops out just before a power cut; and the case as a test that fails until the kernel is fixed. | 2026-12-27: every fsync would become a full commit, for a rare case; AXIOM reports it (V-466), listed under "Known risks" in `docs/operations.md`. |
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
