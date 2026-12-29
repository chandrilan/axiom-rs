# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-617.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-408 | Other behaviour | CI / Release | **A release also needs green `disk tests`** for the storage code it contains, like the real-program scenarios (V-373). | The workflow runs on push and weekly, but `release` does not wait for it: a release can go out while it is running or red. | rejected (operator 2026-12-26: a release does not wait for the disk tests) |
| V-551 | New | CI | A test fails when a file or folder in the repository root is not on a short list. The page test refuses an `AXIOM_PAGE_DIR` that is the repository root. | 2026-12-28: a commit (4d4a0c8) added 32 files of the built web page to the root, and nothing noticed. | rejected |
| V-576 | Other behaviour | Storage | The storage message uses the way the page shows, not always the average. | Once the simulation leads, page and message can name different days for the same disk; nothing says when it has "proven itself" (V-531). | approved |
| V-577 | Other result | Storage | Judge the ways per horizon as a miss per day, then take the mean of 7 and 30 days. | Misses are added in bytes, so the 30-day ones are much larger and the 7-day replay hardly counts. | approved |
| V-578 | Removal | Storage | Drop the 30-day surge of the average and let the replay choose, with an added half-life of 14 days. If it stays, take its band from the same 30 days. | One large upload is carried on as growth for a month; today the surge number gets the error of the whole weighted history, which does not belong to it. | approved |
| V-579 | Other implementation | Storage | The simulation draws blocks of consecutive days (e.g. 7) instead of single days. | Single draws lose weekly rhythm and "uploaded, removed a few days later"; the replay shows whether blocks miss less. | approved |
| V-580 | New | Storage | Also forecast when a disk reaches a warning fill level (e.g. 90 %), and alert on that. | 100 % is too late: btrfs and services get into trouble before. | approved |
| V-581 | Other | Code | Correct the head comment of `history/analysis.rs`: the forecast reads the whole history, only the run time limit looks at two months. | The comment is outdated and misleads. | approved |
| V-582 | Other behaviour | Web | In "Per service" sort the line "Rest" in by its size instead of putting it last. | On a system disk most growth can be in "Rest", which on a phone is below the screen while the listed services explain only a few percent. | approved |
| V-583 | Other behaviour | Web | "Compare the ways" says how many forecasts for 7 and for 30 days are behind "Missed by" and "Held". | In the first weeks only 7-day forecasts can be judged, the explanation names both. | approved |
| V-584 | Other result | Storage | "At least", "at most" and "Held" mean the same for every way: growth stays below the careful bound in 9 of 10 cases, scatter of the coming days included. | Today the average uses two standard errors of its mean rate only, the simulation the 9 in 10 of drawn futures, Theil-Sen the tenth of pair slopes: the columns cannot be compared. | approved |
| V-585 | Other result | Storage | "A day" of the simulation (disk and per service) is the mean of the drawn growth, not the median. | With rare uploads the median of 30 days is 0 while a full date is still named; medians of services do not add up, so "Rest" takes the difference. | approved |
| V-586 | Other behaviour | Storage | Per service uses the same half-life per way as the disk the service is on. | The disk chooses its half-life by replay, the services always use 90 days: parts and whole are computed differently. | approved |
| V-587 | Other behaviour | Storage | The simulation may lead only after the same minimum of replayed nights as a half-life (14), counted in replayed nights. | Today more than 21 changes are enough, which with daily data is only 9 replayed nights. | approved |
| V-588 | Other behaviour | Storage | The storage alert also fires when the careful number is very short (e.g. under 7 days), not only by the middle one. | The page can say "at least 9 days" or less while the alert waits for the middle case to fall under 14. | approved |
| V-589 | Other implementation | Monitor | The memory and swap trend uses the median of pair slopes (the Theil-Sen of the disks) instead of least squares. | One jump within the three hours tilts least squares; one calculation less to maintain. | approved |
| V-590 | Other behaviour | Storage | Replace the fixed 10 % rule for cleanups: run "every drop counts" and "one-off drops are left out" (what counts as one-off taken from the disk's own usual changes, not a percentage) in the replay and keep the better; recurring cleanups always count. A disk swap is recognised by the disk or file system, not by 5 % of size. | 9.9 % and 10.1 % are treated completely differently, and the share depends on the disk size; recurring cleanups are part of the growth. Counting every drop blindly would be wrong too: one large cleanup could hide months of growth. | approved |
| V-591 | Other behaviour | Storage | The replay gives each past night only what was known then, cleanups included. | `changes()` takes back growth for later cleanups before the replay slices the list, so past forecasts are judged with knowledge of the future. | approved |
| V-593 | Other result | Web | "Missed by" shows the plain mean miss; counting too little double is used only to choose. | The page shows a weighted score in GB as if it were how far off the forecast was. | approved |
| V-594 | Other implementation | Web | Add the running day up into `dayline` only in runs that make the page or the long view. | About 3-4 GB of writes a day while nobody looks (speed review). | approved |
| V-595 | Other behaviour | Web | Today's packed files of the search are written hourly while nobody looks. | About 150 MB of writes a day. | approved |
| V-596 | Other implementation | Web | Keep the usual range of the measurements for an hour instead of five minutes. | 0.55 s of CPU every five minutes, most of a cold page. | approved |
| V-597 | Other behaviour | Web / docs | The example Caddyfile compresses the static page and its data (`encode zstd gzip`, not `/gate/*`). | An open page transfers about 100 MB an hour. | approved |
| V-598 | Other result | Web | The week before in the long view is complete: the measurements it needs are kept long enough. | `far` asks for 14 days, `tidy` keeps 10, so 3-4 days are always empty. | approved |
| V-599 | Other behaviour | Restore | The restore sample picks its line by a real rule, or the dead `day % lines.len()` goes. | The index is always 0. | approved |
| V-600 | Other implementation | Safety | One shared guard "may I stop services now" (maintenance lock, `nightly` lock, unfinished marker) for restart, switch, power, rejoin, rollback, restore. | rejoin and rollback miss the nightly check. | approved |
| V-601 | New | Recovery | `axiom restart` writes a run marker and service plan. | A power cut in the middle leaves no record of what to bring back. | approved |
| V-602 | Other implementation | Recovery | `begin_run` replaces the old marker atomically. | No window without evidence. | approved |
| V-603 | Other behaviour | Alerts | An undelivered monitor alert is retried in one place only. | Duplicate messages once delivery works again. | approved |
| V-604 | Other behaviour | State | A tick state file without the expected `format=` is reported and set aside. | Pauses vanish silently. | approved |
| V-605 | Other behaviour | Records | Incident files are pruned (ten newest of each kind). | They grow without bound. | approved |
| V-606 | Other behaviour | Diagnose | `[HOST]` masks any dotted name with a letters-only last label, file endings excepted. | Unlisted TLDs reach an export that is passed on. | approved |
| V-607 | Other behaviour | Snapshots | A new snapshot is never pruned at once when the clock was set back. | It sorts as the oldest. | approved |
| V-608 | New | Pi | When the backup disk is too full for the next transfer, prune the oldest snapshots first, down to a floor. | A failed transfer makes no snapshot, so retention never runs. | approved |
| V-609 | Removal | State | Drop the translation of old run marker statuses and `legacy_interrupted_archive`. | Dead compatibility code. | approved |
| V-610 | Removal | Web | Drop the old table drops, `DROP TABLE IF EXISTS hourly` and the `sec.json` removal. | Migrations are done. | approved |
| V-611 | Removal | Setup / config | Drop the one-off transitions (timeshift list rename, dropped settings, `config validate` notice, AIO_BORG_REPO warning, `wtc` history update, `legacy` SMART domain). | Both machines run the current version. | approved |
| V-612 | Removal | Backup | Drop the old archive-name format in retention and restore, once no such archive is left (6 months). | Simpler naming rules. | approved |
| V-613 | Other implementation | Code | Split `dispatch` by command group; split backup.rs and the longest functions; split the two big test files. | Maintainability. | approved |
| V-614 | Other implementation | Code | One copy each of boot_id reading, project name, SMART counter table and `phase()`; no German placeholders in doc comments. | The copies can drift apart. | approved |
| V-615 | New | Config | Warn when the message server is reached by `http://` outside this machine. | The token goes in clear text. | approved |
| V-616 | New | Web | A new passkey and a new unlock are told by message. | Today only journal and history have them. | approved |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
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
