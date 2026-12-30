# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Of the rejected ones only those stay that somebody is likely to propose again; the rest are deleted (operator 2026-12-29). The next free ID is V-665.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-657 | New | Storage | Mount the Btrfs of the system with `compress=zstd` (health names it if missing). | Compressed data lies in pieces of at most 128 KiB, so blocks overwritten in part cannot hold much; it also saves space. Costs some metadata and processor time. The operator set `compress=zstd:1` by hand on 2026-12-30; health accepts any level. Not for files touched by `fallocate` (often databases) nor marked incompressible: there V-654 is still needed. | approved |
| V-658 | Other behaviour | Updates | Every night remove unused images at once (V-644 without the 3 days), stopped containers of no stack, and the build cache; never volumes, never ways back still needed. | Operator 2026-12-30: clean Docker more aggressively every night; approved. Replaces the 3 days of V-644. | approved |
| V-654 | New | Storage | The night rewrites (as V-651) a folder once much of it is allocated but in no file, say over 2 GiB, instead of only twice a year. It keeps the snapshots (as V-651); the space comes free as they expire. Needs the measurement of V-649. | Databases build up such blocks again and again; no cleanup command frees them. Operator 2026-12-30: seems sensible; decides after letting the running run finish. Approved by the operator 2026-12-30 only if it is not very costly in effort, space or computing time: check that first. What the snapshots still hold must not set it off again. | approved |
| V-651 | Other behaviour | Storage | `storage defrag` rewrites everything: no 32 MiB threshold (`defragment -r -czstd`, which alone rewrites every extent), keeping the snapshots (their old blocks come free as they expire), and it says how much it freed. | Operator 2026-12-30: the threshold is arbitrary, operator later: keep the snapshot. About 15 GiB of a system disk were allocated but in no file. A higher `-t` alone still skips extents without a neighbour to merge with (kernel `defrag_collect_targets`). Replaces the threshold. | approved |
| V-652 | New | Updates | The night also removes the Docker build cache (`docker builder prune -a -f`: all unused cache, without `-a` only the dangling part) and names the freed size. | Operator 2026-12-30: AXIOM should always do this itself. | approved |
| V-649 | New | Storage | `axiom diagnose` (and the cockpit's storage page) split the use of a Btrfs into: live data per subvolume, held only by snapshots, and allocated but in no file (all files at the top of the file system against what `btrfs` counts as used). | 2026-12-30: the system disk grew, and `du`, `docker system df` and the snapshot list together could not say where; it took several commands by hand. | approved |
| V-650 | Other behaviour | Storage | The disk forecast starts anew when the type of the file system changes (ext4 to Btrfs), as for a swapped disk. | `btrfs-convert` keeps the UUID, so the one-time step of a conversion counts as growth and can bring a false "full soon". Operator 2026-12-30: only if it stays a small change. | approved |
| V-644 | New | Updates | Also remove tagged images that no container has used for 3 days, and name them in the nightly report. Never: the kept ways back, images of services stopped with `axiom stop`, images built on the machine (no registry to pull them from again). | Today they stay for ever; the Storage page only names them with the command. | approved |
| V-645 | Other behaviour | Updates | A way back whose tag is already gone (removed by hand) leaves the record. | Today its line stays and the removal is tried every night for ever. | approved |
| V-647 | New | Updates | After the old image is deleted, `axiom updates history` still names its registry digest (`repo@sha256:…`), so it can be pulled again. | With `latest` one otherwise does not know which image ran before. | approved |
| V-646 | Other behaviour | Updates | Keep the old image of an update 3 days instead of 14 (V-284). | Frees space sooner; a fault noticed after 3 days has no way back by image any more. | approved |
| V-643 | Other behaviour | Web | While no page is open and visible, the live service does not make the state of what runs at all (today once a minute); it makes it again within a second of the first look. | Nobody reads it then. | approved |
| V-642 | Other behaviour | Web | On a phone, "What it says" shows time and line side by side (narrow time column), not the time on a line of its own. | Every entry takes two lines now, half of the box is times. | approved |
| V-663 | Other behaviour | Web | The disk chart ends with the use measured now, not with that of the last night. | 2026-12-30: after a clean-up the text said 39.5 GB and the chart still ended at 70 %. | approved |
| V-664 | Other behaviour | Storage | `SNAPSHOT_KEEP_NIGHTS` is 1 unless set (was 3). | Operator 2026-12-30: one snapshot of the last night is enough; freed space comes back a night later. | approved |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-612 | Removal | Backup | Drop the old archive-name format in retention and restore, once no such archive is left (6 months). | Simpler naming rules. | later |

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
| V-620 | Offsite | The Pi also tells which file system its backup disk is. | Operator 2026-12-30: no; a swap of nearly the same size is rare, and `history forecast-reset pi` covers it. |
| V-662 | Storage | `storage defrag` resets the disk forecast itself. | Operator 2026-12-30: no; by hand with `history forecast-reset`. |
| V-659 | Storage | `compress-force=zstd:1` instead of `compress` (V-657). | Operator 2026-12-30: no; do not force compression where it does not help. |
| V-648 | Updates | Do not keep the old image beyond the update run that judged the new one (would replace V-646). | Operator 2026-12-30: no. |
| V-653 | Updates | Limit the size of the system journal to less than journald's default. | Operator 2026-12-30: no. |
| V-656 | Updates | The night removes old caches of tools below `/root/.cache`. | Operator 2026-12-30: no. |
| V-640 | Offsite | `axiom status` says that the Pi updates itself instead of "update the older one". | Operator 2026-12-30: no. |
| V-636 | Web / Storage | With less than 28 days of data, mark or hide "At least" in "Compare the ways". | Operator 2026-12-30: no; it goes away with more data. |
| V-638 | Web / Storage | Show the largest daily jump behind the forecast. | Operator 2026-12-30: no; the page shall not fill up. |
| V-637 | Storage | In the drawn futures, keep an upload and its later deletion together. | Operator 2026-12-30: no. It would be a new guessing rule, like the removed filter. |
| V-625 | Monitor | Read certificates once a day instead of at every monitor run. | Operator 2026-12-29: only if simple. It needs a state file written by parallel checks and would see a replaced certificate later, for a few connections saved. |
| V-634 | Web | The first page after opening shows comparisons, slowest and failed paths from the last build, however old. | Operator 2026-12-29: only without a drawback. It would show old numbers as current ones, for 0.15 s. |
| V-349 | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. |
| V-408 | CI / Release | **A release also needs green `disk tests`** for the storage code it contains, like the real-program scenarios (V-373). | Operator 2026-12-26: a release does not wait for the disk tests. |
| V-592 | Storage | Remove Theil-Sen from the disk forecast. | Operator 2026-12-29: keep it, to see over time whether it ever comes closer. |
| V-534 | Web | Count per container what goes outside the server. | Operator 2026-12-28: not needed and costly; the real total is drawn over the containers instead. |
| V-537 | Storage | At boot wait longer for a missing disk on USB before the mirror is mounted degraded. | Operator 2026-12-28: a disk is there within seconds or not at all; waiting only adds downtime. |
| V-507 | Backup | Rest of V-507: AIO updates while the services start. | 2026-12-28, on the advice of the AI: AIO cleans up untagged images and could remove the just pulled ones (V-459); the gain is a few minutes at night. |
| V-508 | Updates | Start with the new images right after the snapshots; on failure image and data go back. | 2026-12-28: not worth losing what was written since. |
| V-394 | Web / Pi | A page in the cockpit for the Pi: processor, memory, temperature and SMART of its disk, measured and sent by the Pi. | Operator 2026-12-27: not wanted. |
| V-464 | Storage / Tests | Mount the data mirror with `notreelog` against the fsync that btrfs can lose when a disk of the mirror drops out just before a power cut; and the case as a test that fails until the kernel is fixed. | 2026-12-27: every fsync would become a full commit, for a rare case; AXIOM reports it (V-466), listed under "Known risks" in `docs/operations.md`. |
| V-023 | Schedule | One systemd timer per job instead of AXIOM's own tick. | rejected 2026-12 |
| V-025 | Log | Log to the journal instead of files. | rejected 2026-12 |
| V-062 | Backup | No emergency prune before a new archive. | the order stays: prune first, then create |
| V-355 | Backup / Web | The largest new or changed files per service of the last night, from `borg diff`. | 2026-12-23: privacy, file names do not belong into the cockpit |
| V-374 | Tests | Rehearse the total loss: a scenario that deletes everything and brings it back from the Borg repository alone. | 2026-12-24: not the job of AXIOM |
