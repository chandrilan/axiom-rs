# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-393.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-325 | New | Web | **Full control from the cockpit, in stages.** Needed (choice of the operator 2026-12-23): start, stop and restart a stack; live logs; update one stack now and put the previous image back; start a job or the backup now; mute alerts and accept a finding; restart the server now or tonight; edit compose with check, difference and an automatic way back; commit and push to the private stacks repository; edit `.env` files, the Caddyfile (with a check), AXIOM settings and schedule; clean up old images and volumes; browse a backup, get files back, restore a whole service; install system updates now; full Borg check; ask the Pi for a copy now; see and lift CrowdSec blocks; a shell inside a container; curves by the second; manage Authelia users. Later: new stack from a template, remove a stack with its data, Timeshift, restart the Pi, terminal. Dropped: file manager for the whole server, managing Nextcloud. **Protection:** no code per action; before a change a passkey or code (those of `axiom web enroll`) unlocks changes for one hour, checked by the root side, because a stolen session could otherwise change compose files and so become root. The service listens only on a socket for the proxy and runs without root rights; the root side knows named actions only and uses the existing locks; requests from other sites are refused; every action is in the history. Stopping something others need asks once; proxy and Authelia start again by themselves if nobody signs in anew. | Operator 2026-12-23: in principle everything on the server should be possible from the web, the relevant things first. Assessment 2026-12-25: the parts that write (compose, `.env`, Caddyfile, shell) turn a stolen session and passkey into root; live logs are reading only and come with V-384, restart of a stack and muting alerts are the cheap rest. | open (approved 2026-12-23; operator 2026-12-25 questions the active administration with write access: needed and worth the risk? Live logs, read only, are not meant and stay in V-384) |
| V-382 | New | Tests | **Much larger tests and CI, once they are needed:** Actions are free for the public repository, so minutes no longer limit them. For example: the scenarios with real programs at every change of the program instead of weekly and before a release, also on `aarch64` and on several Debian versions; fuzzing of the parsers; coverage; the update from the previous release to the new one. | Operator 2026-12-25; until then CI was kept small because of the minutes. Each extension becomes a proposal of its own when there is a reason. | later |
| V-389 | Removal | Code | **Clean up the old ways** once server and Pi really run on Btrfs: rsync mode of Timeshift, the mdadm checks, the backup from stopped services, and whatever else V-378, V-379, V-096 and V-383 made superfluous. | Operator 2026-12-25: after the migration, not to be forgotten. | later (due when the operator says that the migration is done) |
| V-391 | New | Storage / Monitor | **Say which files a scrub cannot verify after a rejoin:** files without copy-on-write (`chattr +C`) have no checksum, so a stale copy on the returned disk is neither found nor repaired. List or warn after a rejoin, or in the health check. | Noticed 2026-12-25: today "AXIOM Btrfs is whole again" does not cover these files. Confirmed in a VM: such a file stayed old on the returned disk although the second scrub found no errors. | open |
| V-392 | Other behaviour | Storage | **Rejoin inside the nightly stop:** a returned Btrfs device is taken up when the nightly run has the services stopped anyway, instead of at once. No new layer and hardly any extra interruption; until then the file system has one current copy. | Question of the operator 2026-12-25 for a cleaner way; the unmount needs all users stopped, which the night does already. Recommendation: yes. | open |
| V-393 | Other implementation | Storage | **Take a returned Btrfs device up with `btrfs replace`, mounted:** check that it is the old member, `wipefs -a` it, `btrfs replace start -f DEVID NEW MOUNT`. No unmount, no service stops, no new layer, and files without checksum (V-391) are right afterwards. Price: all data of the mirror is copied again (hours on large USB disks, with load), and until then the stale content of the returned disk is gone as a last fallback. Would replace the stop and unmount of V-379 and make V-392 unnecessary. | Tested 2026-12-26 in a VM (kernel 6.8, USB disk unplugged and back, a writer running): three of three runs, the returned disk alone held everything, also a `chattr +C` file; see `DECISIONS.md`. | open |
| V-384 | New | Web / Monitor | **The cockpit replaces an external monitoring stack (Beszel: two containers): the rest.** Implemented: page "Resources", a page per service, largest programs, a value every five seconds, network per container, zoom, CSV, free inodes, warning from the trend of memory and swap. Open: live logs of containers behind the second lock, read only (logs hold secrets and personal data, and the second lock needs a new way to ask root for them). Then run both for 30 days and remove Beszel. Overall concept: `docs/web-concept.md`. | Question of the operator 2026-12-25. Today: one value per minute, containers summed per project, no processes, no network per container; the page shows the last day in quarters of an hour and days beyond. | approved (operator 2026-12-25, live logs confirmed) |
| V-388 | Other implementation / Removal | Web | **Finish the new order of the cockpit** (`docs/web-concept.md`): the rest, each needs a new source of data. Approved: release notes before an update, end of support of the database, unusual traffic. Undecided (recommendation in brackets): logins at the login service (build); the real logos of the services, slow queries, hidden versions, single devices at home, the Borg disk per series (drop). | Operator 2026-12-25: one concept for today's cockpit and the new measurements, well structured, possibly with removals. | approved (operator 2026-12-25: release notes, end of database support, unusual traffic); the rest open |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-394 | New | Web / Pi | **A page for the Pi:** processor, memory, temperature and SMART of its disk. The Pi has to measure and send them; today it sends its version, how the pull ended, how full its disk is and the open ports. | Was part of V-384; operator 2026-12-25: not urgent. | later |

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
