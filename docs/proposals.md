# Proposals

Proposals of **any kind** are welcome: new features, a new implementation, removal, another order, other behaviour or results, another way of doing it. Nothing about today's behaviour is sacred if something else is conceivably better. The operator decides about every proposal; only what is `approved` is implemented.

**Permanent rule:** whenever an AI has a new idea or notices how something is or works, and a change is conceivably better, it **must** propose it (not only "may"), no matter how small or large: from a tiny detail to a complete rebuild or a removal without replacement. Never keep something just because it is so. The operator always has the last word.

Status: `open`, `approved`, `in progress`, `later` (some day, neither rejected nor released), `rejected`, `done`. Implemented proposals are deleted at the next clean-up (state and reasons are in `DECISIONS.md`, `CHANGELOG.md` and the code); IDs are never used again. Rejected ones stay, so that they are not proposed again. The next free ID is V-302.

## Active

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-291 | New | Tests / security | **No secrets in recordings:** a test makes `make check` fail if a fixture contains an unredacted `…SECRET/PASSWORD/TOKEN/HMAC/_KEY=value`; in addition `gitleaks` in the workflow `check` over the history. | Incident 2026-12-22: real secrets in a fixture. Class: recordings of real machines. Replaces redacting by eye. | done |
| V-292 | New | Repository | **Publish:** history without secrets, names, domain and real installation data; fixtures with invented names; licence GPL-3.0-or-later; README for strangers; delete old branches; issues and Dependabot security updates on (operator 2026-12-22, before: off, interactions limited). | Operator 2026-12-22. | in progress (open: the steps on GitHub before and after the switch) |
| V-294 | Behaviour | Diagnosis | **`check` does not warn about AXIOM's own files:** `upstream-<name>` (upstream comparison) joins the list of known files; a test also covers composed names. AXIOM removes leftovers of removed features itself or names the command. | 2026-12-22: `unknown files in /var/lib/axiom: previews-state, upstream-immich, versions` after an update. Class: a warning without need for action. Small effort. | done |
| V-295 | Behaviour | Configuration | **Errors in `config.toml` with key and line:** instead of only `duplicate key` AXIOM names the key and both lines, never the value. | 2026-12-22: the key was already in the file, empty; `self-update` stopped and the message did not help. Class: configuration errors without a location. Small effort. | done |
| V-296 | Rework | Docs | **Docs for other readers:** all documents in English, without details of one installation; `DECISIONS.md` shortened to the decisions in force, finished rows removed from this list. | Operator 2026-12-22: everybody should be able to read it. | done |
| V-297 | Other behaviour | DynDNS / messages | **Without provider and router names:** the update address of DynDNS becomes a setting (default INWX; then every provider with the dyndns2 protocol works), likewise the router address for the public IPv4 (default `fritz.box`; empty = only the address services). Mail depends on no provider already. | Operator 2026-12-22. Replaces two fixed addresses in `dyndns.rs`. No change for an existing server. Small effort. | done |
| V-299 | New | Tests | **A scenario without AIO:** the workflow "real tests" runs boot recovery and offsite once with `AIO_ENABLED = false`. | Noticed while building V-298: this path runs only against doubles so far. Small effort, no risk. | done |
| V-300 | Rework | Docs | **English file names:** `docs/betrieb.md` becomes `docs/operations.md`, `docs/konfiguration.md` becomes `docs/configuration.md`; the program messages that name them change in the same commit. | Noticed while translating: rule 5 of `CLAUDE.md` wants English file names, these two are the last German ones. Older versions name the old file in a few messages. Small effort, no risk. | done |
| V-301 | Other behaviour | CI | **`check` also runs for pull requests:** the workflow gets the trigger `pull_request` (read-only token, no secrets). | Dependabot opens pull requests, but `check` runs only on a push to `main`: they would be merged unchecked. Small effort, no risk. | done |
| V-302 | Other behaviour | Messages / docs | **Matrix optional:** one of Matrix, mail and ntfy is enough; without Matrix ntfy also carries info messages. In addition an example of the nightly message in the README, the smallest configuration to copy, GitHub topics, and a clear note that there is no support. | Operator 2026-12-22: easier for others with little effort. Matrix was the highest hurdle. With Matrix nothing changes. | done (the topics are set by the operator on GitHub) |
| V-303 | Other behaviour | Backup / recovery / monitor | **Mount points as settings:** `/mnt/data-backup` and `/mnt/data-raid` are fixed in `paths.rs`, and the backup refuses to run unless both are mounted. Two settings with these defaults, the data disk can be switched off. | Noticed while writing the smallest configuration (V-302): a server with one data disk needs a bind mount as a workaround. Now the highest hurdle for others. Nothing changes for the present server. Medium effort, medium risk (touches backup, recovery, monitor, offsite and Timeshift). | open |

## Later

| ID | Kind | Area | Proposal | Reason | Status |
|----|------|------|----------|--------|--------|
| V-096 | Other behaviour | Backup | **Backup from a snapshot:** stop the services, snapshot, start them again at once, then `borg create` from the snapshot, delete the snapshot. Needs Btrfs (or LVM); database volumes and `/opt/docker` must be on it too or be copied there during the stop. In the end one archive with everything under `/`, with the original paths; the mapping of paths to services from `services.toml` stays usable. | Shorter downtime; one archive with everything would be nice. | later (needs a new installation on Btrfs) |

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
