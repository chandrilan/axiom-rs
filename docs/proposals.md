# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Of the rejected ones only those stay that somebody is likely to propose again; the rest are deleted (operator 2026-12-29). The next free ID is V-787.

## Open wishes (operator, 2026-12-30/31)

What no row below says. Delete an entry when it is done or decided.

- **Goal:** what goes out of the server and what comes in is readable at a glance, with values, apart from each other; traffic between containers never in the same picture. Container and project views are as clear as the others, and every explanation fits the view shown, in all of the monitoring. Open: the operator's judgement after the release.
- **Not yet looked at:** the new views with real data on a phone; explanations outside the view "Resources".
- **Release:** only after a batch of changes, not after each one. The AI starts the release workflow, never the operator (operator 2026-12-31).
- **Not proven in use:** what came with 0.60.0 to 0.60.2 is tested against recorded output only.
- **Line speed:** a detail of the installation, see `docker-stacks`.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-750 | Change | Web | In the card of a running run the length of a bar means time: all rows on one scale, a done step as long as it took, its usual time as a mark; the running one grows towards the mark. Decided (operator 2027-01-02): the full width is the whole night, like a timeline; each bar begins after the one before. | Operator 2027-01-02: every done step is a full bar, so 3 minutes and 7 minutes look the same, and the running bar means "share of its usual time". | approved |
| V-751 | Change | Log | Output that only AXIOM reads (container, volume, image and service lists) stays out of the log and the live view; a summary line says what was found, such as which images have an update. Decided (operator 2027-01-02): a short summary with the names of the images that have an update, in as few lines as possible. | 2027-01-02: hundreds of lines of names and ids in the log of one night bury what happens. | approved |
| V-752 | Change | Updates / Web | Every container with a new image is recreated in the window of the backup: the stopped ones start with it (so today), the ones that keep running are recreated right then. The check and the rollback follow at once; the row "Container updates" goes, `updates` keeps apt and the checks. Decided (operator 2027-01-02): the projects whose data the backup takes are stopped and started as today (`up -d`, which takes the new image). Every other project (the proxy above all) keeps running and is only recreated, if its image is new, when the others start again, so that it is away for seconds only. | Operator 2027-01-02: a step of its own makes little sense when most projects are stopped and started anyway. To settle while building: a Docker update by apt still restarts everything, and a rollback still needs the confirmed backup. | approved |
| V-747 | Change | Log / Backup | While `borg create` runs, one line with the bytes read and written that updates itself in place (terminal and live view), not a new line each time; the JSON result becomes one summary line. | Incident 2027-01-02: minutes without a line looked like a hang, then some 70 lines of JSON came at once. | approved |
| V-748 | New | Web / Test | A test that feeds a recorded running night (page data from before it, live state) to the script of the card and checks its rows. | Incident 2027-01-02: "Services offline 0 s" while a night ran; no test covers the card of a running run. | approved |
| V-786 | Change | Web | The copies are shown once per archive, not once per service: one block for the shared archive and one for AIO, each with original, Borg and Pi, size, new, change and time to read back. Below, a short list of the services with what differs between them: size on disk (from the measurement of the space) and time away last night; a service that a copy lacks is named in its block. Replaces the table of one row per service. | Operator 2027-01-02: most of the table is empty and every row shows the same ages; since V-461 one archive holds all services. | open |
| V-742 | Change | Backup / Updates | When a new image of V-741 fails and the old one does not start either on the changed data, AXIOM brings data and image of that group back from the snapshot, only while nothing from outside could write; until that is certain, the alert names the snapshot and the steps by hand. | Operator 2026-12-31 asked whether data should go back right after the start. Open: how to know that nothing was written. Operator 2027-01-01: going back with the data and image of minutes before sounds sensible and should work cleanly, but needs tests and is not urgent. | later |

## Rejected

| ID | Area | Proposal | Reason for the rejection |
|----|------|----------|--------------------------|
| V-746 | Backup | AXIOM reads when Immich's integrity checks run and names them if they fall into the night. | Operator 2027-01-01: set in Immich by hand and written down with the stack's configuration; no special case in the code. |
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
| V-394 | Web / Pi | A page in the cockpit for the Pi: processor, memory, temperature and SMART of its disk, measured and sent by the Pi. | Operator 2026-12-27: not wanted. |
| V-464 | Storage / Tests | Mount the data mirror with `notreelog` against the fsync that btrfs can lose when a disk of the mirror drops out just before a power cut; and the case as a test that fails until the kernel is fixed. | 2026-12-27: every fsync would become a full commit, for a rare case; AXIOM reports it (V-466), listed under "Known risks" in `docs/operations.md`. |
| V-023 | Schedule | One systemd timer per job instead of AXIOM's own tick. | rejected 2026-12 |
| V-025 | Log | Log to the journal instead of files. | rejected 2026-12 |
| V-062 | Backup | No emergency prune before a new archive. | the order stays: prune first, then create |
| V-355 | Backup / Web | The largest new or changed files per service of the last night, from `borg diff`. | 2026-12-23: privacy, file names do not belong into the cockpit |
| V-374 | Tests | Rehearse the total loss: a scenario that deletes everything and brings it back from the Borg repository alone. | 2026-12-24: not the job of AXIOM |
| V-697 | Notify / Web | A weekly report as a message, with what the page of the last seven days shows. | Carried over from the removed web concept (V-692). The nightly and monthly reports may be enough. Operator 2026-12-31: no need. |
| V-699 | Web | A scenario runs the live feed in its systemd sandbox and fails when a source reads nothing that the minute measurement sees (network, disks, containers). | Incident 2026-12-31: the sandbox hid the network card and the views showed 0 without any error. The unit tests read files and cannot see a sandbox. Operator 2026-12-31: probably not needed, it was noticed. |
| V-704 | Web | Keep only received and sent of each container and add them up when shown, instead of a third series `c.net`. | Self-review 2026-12-31: V-677 and V-673 added three series per container and minute. Old days keep `c.net`. Operator 2026-12-31: only without a drawback. There is one: old days hold only `c.net`, so the page would need both ways of reading; it saves one of nine series. |
| V-700 | Web / Network | In "Network of the containers" under "Outside only", one area "The server itself and the rest": what the server exchanged with the outside minus the containers. Per systemd service it can be counted too (rules of the counting table matching the cgroup of each service); single processes cannot. | Operator 2026-12-31 asked whether programs of the host show in the split; today only containers do. Operator 2026-12-31: no; counted only per service it is half a solution. |
| V-701 | Web | Take out the table "How busy the line was" (V-678) with its monthly counts. | Self-review 2026-12-31: seldom looked at, and the line in the network chart already shows the limit. Operator 2026-12-31: keep it for now, it is interesting to look at. |
