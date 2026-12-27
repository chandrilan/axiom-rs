# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`. **An implemented proposal is deleted at once, in the commit that implements it** (operator 2026-12-22; state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-479.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-349 | New | Web | **Dropped:** Wall display; three origins instead of the groups; requests per user of the login; certificates; age of the last dump; speed of the internet line; tested restores; scanner for known holes; skip one version. | Choice of the operator 2026-12-23 from a list of 90 proposals. | rejected |
| V-325 | New | Web | **Full control from the cockpit, in stages.** Needed (choice of the operator 2026-12-23): start, stop and restart a stack; live logs; update one stack now and put the previous image back; start a job or the backup now; restart the server now or tonight; edit compose with check, difference and an automatic way back; commit and push to the private stacks repository; edit `.env` files, the Caddyfile (with a check), AXIOM settings and schedule; clean up old images and volumes; browse a backup, get files back, restore a whole service; install system updates now; full Borg check; ask the Pi for a copy now; see and lift CrowdSec blocks; a shell inside a container; curves by the second; manage Authelia users. Later: new stack from a template, remove a stack with its data, Timeshift, restart the Pi, terminal. Dropped: file manager for the whole server, managing Nextcloud. **Protection:** no code per action; before a change a passkey or code (those of `axiom web enroll`) unlocks changes for one hour, checked by the root side, because a stolen session could otherwise change compose files and so become root. The service listens only on a socket for the proxy and runs without root rights; the root side knows named actions only and uses the existing locks; requests from other sites are refused; every action is in the history. Stopping something others need asks once; proxy and Authelia start again by themselves if nobody signs in anew. | Operator 2026-12-23: in principle everything on the server should be possible from the web, the relevant things first. Assessment 2026-12-25: the parts that write (compose, `.env`, Caddyfile, shell) turn a stolen session and passkey into root; live logs are reading only and come with V-384, restart of a stack and muting alerts are the cheap rest. Operator 2026-12-26: for now only muting alerts. Operator 2026-12-26: also the harmless actions. | later: editing files, restoring and a shell (operator 2026-12-26: muting, stacks, jobs, backup and restart are built) |
| V-395 | New | Storage | **`dm-multipath` below each member of a Btrfs on USB disks:** one path per disk, found by serial number instead of `sdX`; `multipathd` puts a returned disk back by itself, services and mount stay. Access waits for a set time (`no_path_retry`, about 30 s) before it fails, so a short dropout loses nothing. AXIOM: package and `/etc/multipath.conf` (`allow_usb_devices yes`, `find_multipaths no`, `flush_on_last_del no`, only the listed disks, `property` exception for `ID_SERIAL`), a check that the members are the mappings and not the raw disks, scrub after a longer dropout. Can be put below existing disks, as no data changes. Price: one more layer; writes hang while it waits; a `chattr +C` file can stay old after a longer dropout (V-391). A disk that comes back after a `degraded` mount is taken up by `storage rejoin`, with a short stop. | Question of the operator 2026-12-26. Tested in QEMU (kernel 6.8, multipath-tools 0.9.4, one run per case, results in `DECISIONS.md` at V-379): short and long dropout without a write error, longest wait of a writer 10 and 20 s. Untested: a real enclosure (needs a unique, stable serial number), a real boot from the initramfs, a flaky disk. Recommendation: yes, after a test with the real enclosures. | in progress (approved, operator 2026-12-26; code and manual done; long runs of 2026-12-26/27, the last with 1461 runs: every failure explained, see `DECISIONS.md`; open: the test with the real enclosures) |
| V-408 | Other behaviour | CI / Release | **A release also needs green `disk tests`** for the storage code it contains, like the real-program scenarios (V-373). | The workflow runs on push and weekly, but `release` does not wait for it: a release can go out while it is running or red. | rejected (operator 2026-12-26: a release does not wait for the disk tests) |
| V-411 | Other implementation | AIO / Backup | **AXIOM backs up Nextcloud AIO itself, the rest.** Implemented behind `AIO_OWN_BACKUP` (off), with `axiom aio backup --own` for the trial: see `docs/operations.md`. Open: the operator's test restore with a real AIO, then the switch; once it has run for a while, remove AIO's daily backup from AXIOM with its Borg log check, the `aio-borg` lock as a lock of its own, the freshness marker and the `aio-backup` step, and let `axiom restore` restore AIO by itself (see V-398). | Question of the operator 2026-12-26: only one downtime, and short, because Nextcloud no longer waits for Borg. | in progress; the switch stays off until the operator has made a test restore (operator 2026-12-26) |
| V-477 | Other behaviour | Monitor | **Alerts that can be taken in at a glance.** The subject says the server and how many problems in plain words, not the check keys. Every problem gets a title in words, one line on what happened, since when, and what to do (the command on a line of its own, or "nothing to do"); new ones first, the other open ones as one short line each; no Host/Time head, the link once. Matrix formatted (bold titles, commands as code), mail the same as plain text. | Operator 2026-12-27: the messages can hardly be taken in and are badly laid out. | open |
| V-478 | Other behaviour | Monitor | **One slow tick is no alert.** `tick:state` overrun fails only after three slow ticks within an hour or one over 60 s; the message says how long it took, the limit (20 s) and which jobs held a lock then. The single slow one stays in the log. | Incident 2026-12-27: one slow tick, likely during heavy disk work, alerted for an hour without anything to do. | open |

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
