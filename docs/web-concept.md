# Web cockpit: overall concept

Concept for V-384 and V-388, approved and started on 2026-12-25 (operator). What is built leaves this file.

## Idea

- One place per question, one place per service. No curve and no list twice.
- All curves share one time range (hour to years) and one cursor (mouse and finger); events are marked on them: backup, update, restart, disturbance.
- Calm dark console by default, colour mainly for problems; optional colourful mode (one area per container). English by default (V-387). The draft of the design is not final; other drafts are to be tried.

## Light on the server

As little processor and disk work as possible, without cutting features.

- Read cgroup files, `/proc` and `/sys` in the running `axiom-feed`; start no program per measurement.
- Collect seconds in memory and write them in one block about every ten seconds (about 70 MB a day).
- Calculate hours, days and months once and keep them; the browser draws and sorts.
- What only matters while somebody looks (largest processes, live logs) is collected only then.
- Measure processor, memory and writes of AXIOM before and after each stage; target for measuring: under 1 % of one core on average.

## Sections

| New | Content | From today |
|-----|---------|------------|
| Overview | state in one sentence, open problems, running job, map (live: stopped services grey, arrows to the backup disk, V-385), what AXIOM works out | Overview |
| Resources | curves of the whole server, ranking of containers below, largest processes | Server: "One day", "months", "RAM", "Power"; "All values"; the pulse strip |
| Services | list with state, restarts and memory kills, open update; one page per service: curves, requests, size, copies, database, disturbances, logs, later actions (V-325) | Server: "Containers"; parts of Storage, Backup, Traffic |
| Traffic | live flows, answers per service, what fails and what is slow, world, outside, search | Traffic |
| Storage | disks with forecast, RAID and SMART, who uses the space, unused, folders, databases, read and written | Storage |
| Backup | last nights, duration of the steps, copies | Backup |
| Events | disturbances, updates and what followed, journal, changes by hand, in one timeline with filters | Disturbances; Server: "What happened"; Security: "Who changed something" |
| Security | ports, unlocked browsers, CrowdSec, SSH | Security |
| System | versions, packages, last system start, AXIOM itself (schedule, locks, messages, own files) | Server: rest; AXIOM |

## To remove or merge

| What | Proposal | Instead |
|------|----------|---------|
| Playback of nights | remove (approved, V-385) | the live map; step durations stay |
| Pulse strip on the overview | remove | Resources |
| "All values" page | remove | curves and search in Resources; the raw data stays downloadable |
| "RAM" section | merge | RAM curve and ranking |
| "One day" and "The server over months" | merge | one set of curves with a range switch |
| "What happened" | merge | Events |

3D map, flat map and world map stay.

## Measurements

| Value | Server | Per container | Today | Order |
|-------|--------|---------------|-------|-------|
| Processor, I/O wait, load | yes | processor | server; containers per project | 1 |
| Memory with file cache and limit | yes | yes | server; per project | 1 |
| Swap | yes | yes (`memory.swap.current`) | server only | 1 |
| Temperatures | every sensor, fans | no | hottest processor and disk | 1 |
| Disk read and written, busy | yes | yes (`io.stat`) | server busy; per service | 1 |
| Network of the server | yes | | yes | 1 |
| Pressure (`/proc/pressure`): time waited for processor, memory, I/O | yes | yes | no | 2 |
| Disk latency, free inodes | yes | | no | 2 |
| Largest processes (name only, never arguments) | yes | | no | 2 |
| Seconds (rolling file, about 24 hours) | yes | yes | no | 2 |
| Network per container | | yes | no | last |

One value per minute stays for good, with average and peak. Sources are cgroup files, `/proc` and `/sys`, not `docker stats`.

## Also approved

| What | How |
|------|-----|
| Events marked on the curves | backup, update, restart, disturbance |
| Comparison | yesterday or last week as a faint second line |
| Link to a moment | range, cursor and chosen container stand in the address; alert messages carry it |
| Pressure | see the measurements above |
| The Pi | its own curves, temperatures and disk, its values sent along with its state (taken from V-348) |
| Curves as CSV | only if it stays small: the values the page already shows, saved as a file |
| Warning from the trend | before a disk, swap or memory runs out; in the monitor |

Not wanted for now: one search over services, events and requests.

## Taken over from V-348

The former list "later" is part of this rebuild (operator 2026-12-25), each item in its section.

| Section | Also shows |
|---------|------------|
| Overview | the order of the sections and the logos of the services; a weekly report as a message |
| Resources | all temperatures and fans, the network |
| Services | per service: domains, protection, networks and mounts, rights of the containers, what fails when one part fails, slow queries, end of support of the database, release notes before an update, versions that may be hidden |
| Traffic | unusual traffic, single devices at home |
| Storage | what can be cleaned up |
| Backup | what the backup covers, the Borg disk per series |
| Security | logins at the login service |
| System | the Pi as a page of its own |

## Stages

1. Measurements of order 1, and the Resources page with range, cursor and ranking.
2. Seconds, processes, pressure, event marks, comparison; the sections above, removals included.
3. One page per service; live logs behind the second lock (V-325).
4. The Pi, the warning from the trend.
