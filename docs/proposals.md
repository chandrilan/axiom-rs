# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Of the rejected ones only those stay that somebody is likely to propose again; the rest are deleted (operator 2026-12-29). The next free ID is V-696.

## Open wishes and questions (operator, 2026-12-30/31)

A handover, so that the work can go on without the conversation. Delete an entry when it is done or decided.

- **Goal:** what goes out of the server and what comes in is readable at a glance, with values, apart from each other; traffic between containers never in the same picture. Container and project views are as clear as the others, and every explanation fits the view shown, in all of the monitoring.
- **What was wrong (0.51.1):** the network chart stacked container counters (each byte counted several times), drew received plus sent of the server as one line over them, and took "now", average and peak from the container sum, so the figures went far beyond the speed of the line.
- **Done, not yet released:** 0.52.0 blocks of Authelia listed, blocks of Authelia and CrowdSec lifted on the page, flags, the speed of the line in the network chart; 0.51.4 totals received and sent over the chosen range; 0.51.2 own chart of the outside with received and sent; own chart of the containers. 0.51.3 stacked charts name their five largest; explanations of the split charts follow the split; live access logs offer every service that ever had a request, the busiest first (before: only those among the lines loaded).
- **Not yet looked at:** explanations outside the split charts; the new views with real data on a phone.
- **Release:** the operator wants it only after the next points, not after each change. The operator starts the release workflow.
- **Access logs:** the requests through the reverse proxy stay as they are. Requests that do not pass it (media over VPN or LAN) should appear in the same list of access logs if they can be had, visibly marked as of another source (V-679). Container logs stay in their own view, never mixed in. Containers have no access logs of their own: the list is by service.
- **Network figures:** V-672 to V-677 are all welcome, to be discussed here; more ideas too. A limit of the line (its speed), not a volume limit (built). Totals and a monthly evaluation are of great interest (V-675, V-678).
- **Order:** basics first, then what is easiest or most useful; the AI chooses.
- **CrowdSec in the cockpit** (2026-12-31, to be documented first, not yet approved to build): see everything relevant without being flooded: decisions, banned addresses, where each is from, alerts, some statistics; inspect one; unban at once; perhaps ban by hand (not sure it is needed). Already there on the security page: the running bans and the number of decisions of its own in 30 days. V-681, V-683.
- **Line speed:** a detail of the installation, see `docker-stacks`.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-672 | New | Web / Network | Per service what goes out and in through Caddy (today, 7 and 30 days), split into internet and home network, filterable; from the access logs, so without traffic between containers. Today only the size of the answer is read; what comes in needs the size of the request too. | Operator 2026-12-31 wants to see external traffic by application. Cheapest way; misses what does not pass Caddy (VPN, LAN ports). | approved |
| V-673 | New | Web / Network | Count outside traffic per container with counters of the firewall (an nftables table of AXIOM that only counts), in a chart of its own under "Details". Reopens V-534. | Covers what Caddy never sees, such as media over VPN or LAN. Operator 2026-12-31: yes, out of the way but findable. To build on one counting table with V-674. | approved |
| V-674 | New | Web / Network | Split the server's received and sent into internet and home network (and VPN). | The network card mixes both; only the internet part loads the line. Operator 2026-12-31: yes; the split shown out of the way, not on top. | approved |
| V-675 | New | Web / Network | Volume received and sent per day and month (the total over the chosen range is shown since 0.51.4). | Rates alone do not say how much was moved. | approved |
| V-677 | New | Web / Network | In the chart of the containers, received and sent of each apart (today only their sum is measured). | Operator 2026-12-31: a sum of both says little. Operator 2026-12-31: yes, if it can be done. | approved |
| V-678 | New | Web / Network | Monthly evaluation against the speed of the line: share of the month in which upload and download each were free, partly used or full. | Operator 2026-12-31. Needs the speed of the line (a setting) and counts taken while measuring: averages over long steps would hide full minutes. Operator 2026-12-31: yes, out of the way, not high up. After V-674. | approved |
| V-679 | New | Web / Logs | In the access logs also the requests of a service that do not pass the reverse proxy (its own log, or VPN traffic led through the proxy), marked by source. | Operator 2026-12-31: Jellyfin over VPN and LAN is missing. To check first: what the service's own log holds. | open |
| V-680 | Change | Internal | `src/web/gate/live.rs`: `is_ok_and` in place of `.ok().is_some_and(..)`. | A newer clippy than the pinned one rejects it; the next toolchain update would stop `make check`. | approved |
| V-681 | New | Web / Security | A CrowdSec view: running bans and alerts with address, country, reason, time and end; one address opens with its history and the requests behind it; a few figures (per day, reasons, countries). The community list only as a count. Place: country per line first (already known), on the existing world map second; region or city only with a further, much larger list kept on the server, never by asking a service. | Operator 2026-12-31: see at a glance what is going on. Operator 2026-12-31: list, detail per address, statistics, lifting blocks of CrowdSec and Authelia. Before building, show the operator which details each source gives. | approved |
| V-686 | New | Web / Security | Check which other services block or throttle on their own, and show or lift that too only where it matters. First Nextcloud: its brute-force protection slows an address down, also with the login through the identity provider, as app passwords and file sync still sign in at Nextcloud (`occ security:bruteforce:attempts` / `reset`). | Operator 2026-12-31: probably only CrowdSec and Authelia are needed (V-681 to V-684); to be checked. Operator 2026-12-31: yes, look at the services in use, and again when one is added. | approved |
| V-654 | New | Storage | The night rewrites (as `storage defrag`) single folders the operator names (say database folders, `DEFRAG_FOLDERS`) once their file system shows much allocated but in no file, and they fit into the free space. | With the tools of Btrfs alone the waste is only known per file system. `compsize` (Debian package, new dependency) tells it per folder. First step could be to measure and show only; rewriting is decided on real figures. Operator 2026-12-31: welcome if it can be measured. | open |
| V-690 | Change | CI / Release | The release fails while `## Unreleased` in `CHANGELOG.md` has entries, and its notes hold every section since the last published release, not only the one of the version. | Seen 2026-12-30: `main` says 0.52.0 and holds V-688 under "Unreleased"; a release of 0.52.0 would ship it (the Pi removes snapshots) without its "Before the update" line, and without the notes of 0.51.2 to 0.51.4. | approved |
| V-691 | New | CI / Release | A ruleset on GitHub for `main`: no force push, no deletion (set by the operator; direct pushes stay as they are). | `main` is not protected, and releases are signed from it. | open |
| V-692 | Removal | Docs | Delete `docs/web-concept.md`; what is still wanted of it becomes single proposals (candidates: warning from the trend for memory and swap, a weekly report as a message). | Outdated: seconds, largest programs and CSV are built, the page of the Pi is rejected (V-394). This list is the only progress record. | approved |
| V-693 | Change | Docs | Shorten "Open wishes and questions" above to what is still open (goal, access logs, release rule). | "Done, not yet released" repeats `CHANGELOG.md`, the rest repeats the rows below. | open |
| V-694 | New | Storage / Pi | Now and then the Pi checks its copy with `borg check --repository-only`, on a throwaway writable snapshot, and alerts if it fails. To verify first: that this needs no passphrase. | The copy is what counts after a total loss. Tried 2026-12-31 with Borg 1.2.8: `check --repository-only` runs without the passphrase and finds damaged segments. Btrfs scrub already checks the disk; this also finds a repository that was broken when copied. | approved |
| V-612 | Removal | Backup | Drop the old archive-name format in retention and restore, once no such archive is left (6 months). | Simpler naming rules. Operator 2026-12-31: rename the old archives instead of waiting (`borg rename`, tried with Borg 1.2.8, also in append-only mode), then drop the old format. | approved |
| V-695 | New | Build | Dependabot also proposes newer Rust toolchains (`rust-toolchain`) and crates (`cargo`), once a quarter. | Operator 2026-12-31 asked how AXIOM stays current: today only actions and the compiler for the release are renewed regularly, crates only on security updates. | open |

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
| V-683 | Web / Security | Ban an address by hand. | Operator 2026-12-31: not needed. |
| V-684 | Web / Security | Show the `regulation` settings of Authelia (the list and lifting of its bans are built). | Operator 2026-12-31: the settings are not wanted. |
| V-685 | Web / Network | AXIOM measures the speed of the line itself. | Operator 2026-12-31: entering the value is enough. |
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
