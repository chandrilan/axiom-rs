# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-631.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-408 | Other behaviour | CI / Release | **A release also needs green `disk tests`** for the storage code it contains, like the real-program scenarios (V-373). | The workflow runs on push and weekly, but `release` does not wait for it: a release can go out while it is running or red. | rejected (operator 2026-12-26: a release does not wait for the disk tests) |
| V-551 | New | CI | A test fails when a file or folder in the repository root is not on a short list. The page test refuses an `AXIOM_PAGE_DIR` that is the repository root. | 2026-12-28: a commit (4d4a0c8) added 32 files of the built web page to the root, and nothing noticed. | rejected |
| V-612 | Removal | Backup | Drop the old archive-name format in retention and restore, once no such archive is left (6 months). | Simpler naming rules. | approved |
| V-622 | Removal | Update | Drop the `config validate` alias once no installed version calls it: self-update asks with `check --config` since this change, older installed versions still with `config validate`. | Last transition of V-611. | approved |
| V-618 | New | Storage | Ignore measurements dated more than a day in the future. | After a wrong clock such a value stays "the newest" until real time catches up: its free space counts, and the page keeps the old forecast. | open |
| V-619 | New | Web | The forecast of a disk lists the large drops it left out as one-off (day and size). | One sees why a cleanup does or does not count. | open |
| V-620 | Other behaviour | Offsite | The Pi also tells which file system its backup disk is. | Only for this disk a swap is still recognised by its size (more than 5 %). | open |
| V-621 | Other behaviour | Storage | The alert for "1 case in 10 within 7 days" is sent once and again only when the number drops. | With large uploads now and then it can stay true for weeks and would come every night. | open |
| V-623 | Other behaviour | Web | The curves of the last 14 days keep the sums of finished hours; only the running hour is added up again. | Every build of the long view adds up all 336 hours again. | open |
| V-624 | Other behaviour | Web | The page asks `btrfs` for the file systems and their members once per build and hands the answer to the mirrors, pools and roles. | Today each of the three asks again. | open |
| V-625 | Other behaviour | Monitor | Certificates are read once a day, or each run once fewer than the warning days plus a week are left. | Today `openssl` connects to every host at every monitor run for a date that changes every few weeks. | open |
| V-628 | Other behaviour | Web | Phone header in two calm rows: page name and "View" on top, uptime and data state together below, nothing touching. While new data is on its way: a turning ring and "Loading new data (N min old)" until it is there; the "up" dot does not pulse meanwhile. | Today "View" touches the page name, and "Updating, as of …" is still text next to a pulsing dot: it looks as if nothing happens. The text also gives up after 30 s. | open |
| V-629 | Other behaviour | Web | New data sooner after opening: the run started by `axiom-look.path` writes `data.json` first and measures the slow parts later; if the minute run holds the lock, that run builds the page too (today the second one exits with "Nothing done"); the page says it is looked at before it loads `data.json`, and asks every second until the data is fresh. | Today containers, logs, databases, packing, search export and safety all run before the page is written, and in the unlucky case the new page only comes with the next minute. | open |
| V-630 | Other behaviour | Web | `res.json` is written before `data.json`. | The page loads `res.json` as soon as `data.json` changes; written afterwards it can still be the old one, so Resources and Services stay a minute or more behind. | open |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
| V-587 | Storage | The simulation may lead only after 14 replayed nights. | Operator 2026-12-29: obsolete, the simulation is no longer a way of its own (V-617). | rejected |
| V-592 | Storage | Remove Theil-Sen from the disk forecast. | Operator 2026-12-29: keep it, to see over time whether it ever comes closer. |
| V-557 | Schedule | Rest of V-557: the whole tick reads `config.toml` once. | Operator 2026-12-29: new signatures in four modules for no noticeable gain. |
| V-534 | Web | Count per container what goes outside the server. | Operator 2026-12-28: not needed and costly; the real total is drawn over the containers instead. |
| V-537 | Storage | At boot wait longer for a missing disk on USB before the mirror is mounted degraded. | Operator 2026-12-28: a disk is there within seconds or not at all; waiting only adds downtime. |
| V-540 | Health | Say in the finding of a dropped USB disk how often that happened. | 2026-12-28: not wanted. |
| V-543 | Health | A switch "disk test" before pulling a disk on purpose. | 2026-12-28: such tests are too rare. |
| V-507 | Backup | Rest of V-507: AIO updates while the services start. | 2026-12-28, on the advice of the AI: AIO cleans up untagged images and could remove the just pulled ones (V-459); the gain is a few minutes at night. |
| V-508 | Updates | Start with the new images right after the snapshots; on failure image and data go back. | 2026-12-28: not worth losing what was written since. |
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
