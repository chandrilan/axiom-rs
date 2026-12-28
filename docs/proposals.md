# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-530.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-523 | Other behaviour | Web / Storage | **A forecast as soon as there are two days of data, and never history thrown away:** growth = average of the daily changes, weighted by age (half-life 90 days); a cleanup or disk swap is left out as a step instead of cutting off what came before. Without growth on average the page names the rate and the earliest full date the scatter allows. Messages only from 7 days of data on, as today. | 2026-12-28: the operator saw no forecast for all three disks and wants the best one possible now. | approved |
| V-524 | Other behaviour | Web / Resources | **What runs on the host is counted per systemd service from its cgroup, every 5 s,** with a line "kernel and short-lived" for the rest, so that the box adds up to "Host". Replaces the five largest programs of each minute (and V-522). | 2026-12-28: the operator saw host values that the listed programs did not explain. | approved |
| V-526 | Other behaviour | Monitor / Web | **A finding can be dismissed, not only muted:** it goes from the list and comes back as soon as something new happens. A finding about kernel messages or a failed job goes by itself after 24 h without anything new. | 2026-12-28: the operator wants to delete findings and still hear of new ones. | approved |
| V-522 | Other behaviour | Web / Resources | **The box at the newest moments names the programs on the host too:** where their values of the minute are not there yet, the last known ones, with their time. | 2026-12-28: the operator saw the box once with and once without "Programs on the host". The values of five seconds hold containers only; programs are measured each minute and reach the page later (read from the code, not reproduced). | approved |
| V-520 | New feature | Web / Measurements | **Bytes received and sent since boot.** No split per network card. | 2026-12-28: the operator has one card and does not want the split. | approved |
| V-521 | Other behaviour | Web / Storage | **One line per pool on top of Storage:** state, size, used, free, last scrub; a tap opens the disks with their error counters. | 2026-12-28: the operator liked such a table. The values are all there, but free space is not named and the scrub stands further down, at the RAID. | approved |
| V-519 | New feature | Web / Measurements | **Disk curves as in Beszel, for each volume (system, data, backup):** I/O utilization, I/O time (may pass 100 %), queue depth, time per operation, and bytes read and written since boot. All from `/proc/diskstats`. | 2026-12-28: the operator asked whether the cockpit has them. Today only read and written exist per volume; utilization and time per operation only for the worst disk; I/O time, queue depth and the totals are not shown. It would replace the charts "Busiest disk" and "Slowest disk". | approved |
| V-511 | Other behaviour | Config | **`config sync` keeps `config.toml` in one order, by topic:** a new setting goes into its group instead of a new block `# added by …` at the end; the heading of an emptied block goes; yes/no settings stay commented lines. Values and own comments stay. | After some versions the file is a pile of blocks in the order of the releases, with headings that have nothing below them; related settings (backup, disks, monitor) are spread over the whole file (seen on the server 2026-12-28). It would replace the rule "new lines before the first table". | approved |
| V-512 | Other behaviour | Monitor | **A muted count of kernel messages is told again when new messages come.** | A muted finding stays quiet until its words change, digits ignored (V-325): more `io-error` or `usb-reset` messages change only numbers, so a new real error stays silent for up to 7 days. | approved |
| V-513 | New feature | Monitor | **`axiom monitor mute KEY` and `unmute KEY`.** | A finding can be muted only in the web cockpit (V-325); on the server there is no command for it. | approved |
| V-527 | Fix | State | **`axiom check` knows the daily snapshot folder in the state directory:** where `/var/lib/axiom` is a mount of its own, `.axiom-daily` lies there and is warned about as an unknown file. | Seen 2026-12-28. | open |
| V-528 | Fix | Monitor | **`boot recover` by hand with nothing to recover also ends the old report of a failed boot recovery**, if the services run. Today only a successful recovery does (V-514). | 2026-12-28: the finding stayed after the cause was fixed. | open |
| V-529 | Fix | Setup | **No `axiom-mount.service` on a machine without a Btrfs mirror, the Pi in particular:** not written, and `axiom check` does not ask for it. | A single disk cannot be mounted degraded. On the Pi the backup disk is off after every restart until a person switches it on, so the unit could only wait and report it as not mountable (read in the code, not seen). | open |
| V-506 | Other behaviour | Snapshots | **A daily snapshot is named after what it shows, not `top`:** the subvolume mounted at the mount point itself gets the name of that folder (`/home/.axiom-daily/<day>/home`, `root` for `/`). | 2026-12-28: the operator did not understand `top`. | approved |
| V-495 | Removal | Updates / Config | **`[updates] ignore_units` goes:** since V-491 only Docker, containerd and the mounts under the services' paths hold the updates up, so there is hardly anything left that one would want to ignore. `config sync` removes the setting. | One special switch less (CLAUDE.md rule 9). | approved |
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-408 | Other behaviour | CI / Release | **A release also needs green `disk tests`** for the storage code it contains, like the real-program scenarios (V-373). | The workflow runs on push and weekly, but `release` does not wait for it: a release can go out while it is running or red. | rejected (operator 2026-12-26: a release does not wait for the disk tests) |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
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
