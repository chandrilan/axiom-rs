# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Of the rejected ones only those stay that somebody is likely to propose again; the rest are deleted (operator 2026-12-29). The next free ID is V-678.

## Open wishes and questions (operator, 2026-12-30/31)

A handover: what was wished, where it stands, what is still to be asked. Delete an entry when it is done or decided.

- **Goal:** what goes out of the server and what comes in must be readable at a glance, with values, apart from each other; traffic between containers never in the same picture.
- **Done, not yet released** (0.51.2, 0.51.3): own chart for the outside with received and sent; own chart of the containers; stacked charts name their five largest; explanations follow the split; live access logs offer every service.
- **Wished, not built:** outside traffic per container or application, filterable, under a less prominent option (V-672, V-673); more network figures (V-674 to V-677); texts that fit the view everywhere in the monitoring (done for the split charts; other places not yet looked through).
- **Access logs of media:** only requests through the reverse proxy are logged. A service reached over VPN or LAN directly (the operator does so with Jellyfin) has none there. Open: is that wanted, and how (through the proxy, or the service's own log)?
- **Question:** which of V-672 to V-677 first?

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-672 | New | Web / Network | Per service what goes out and in through Caddy (today, 7 and 30 days), split into internet and home network, filterable; from the access logs, so without traffic between containers. Today only the size of the answer is read; what comes in needs the size of the request too. | Operator 2026-12-31 wants to see external traffic by application. Cheapest way; misses what does not pass Caddy (VPN, LAN ports). | open |
| V-673 | New | Web / Network | Count outside traffic per container with counters of the firewall (an nftables table of AXIOM that only counts), in a chart of its own under "Details". Reopens V-534. | Covers what Caddy never sees, such as media over VPN or LAN. | open |
| V-674 | New | Web / Network | Split the server's received and sent into internet and home network (and VPN). | The network card mixes both; only the internet part loads the line. | open |
| V-675 | New | Web / Network | Volume received and sent per day and month. | Rates alone do not say how much was moved. | open |
| V-676 | New | Web / Network | Set the speed of the internet line and draw it as the limit of the chart. | Shows at once whether the upload is full. | open |
| V-677 | New | Web / Network | In the chart of the containers, received and sent of each apart (today only their sum is measured). | Operator 2026-12-31: a sum of both says little. | open |
| V-654 | New | Storage | The night rewrites (as `storage defrag`) single folders the operator names (say database folders, `DEFRAG_FOLDERS`) once their file system shows much allocated but in no file, and they fit into the free space. | Checked 2026-12-30, the approved form is not built: the waste can only be measured per file system, not per folder (`btrfs filesystem du` has no extent sizes; `compsize` would be a new dependency, qgroups slow the file system), and with `compress=zstd` (V-657) `du` counts uncompressed sizes, so that a measured 52 MB of waste showed as 0. A rewrite of everything on that signal would be far too costly. Measuring itself is cheap (200,000 files about 4 s cold). Alternative: drop it, `storage defrag` runs twice a year and `diagnose` shows the need. | open |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-612 | Removal | Backup | Drop the old archive-name format in retention and restore, once no such archive is left (6 months). | Simpler naming rules. | later |

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
| V-666 | Monitor | One `docker ps` for the running services of all projects, in place of one `docker compose … ps` per project (asking each once instead of twice is done). | Operator 2026-12-30: no; a broken Compose file would no longer be named within 10 minutes. |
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
