# Changelog

Every version has the same sections: "Before the update" (what to do), "New", "Changed" (behaves differently), "Fixed", "Docs", "Internal". An entry is one line: area, what changes, number of the proposal.

## Unreleased

## 0.71.1 (2027-01-02)

### Before the update
- Nothing to do.

### Fixed
- **Web:** the arrow that opens a row of a night no longer stands alone on a second line on a phone.
- **Web:** "Away last night" shows the standstill of the backup; what a restart added stands beside it and no longer marks a service as long.
- **Web:** the Pi's fetch counts all sessions of a night; a session of a second that found nothing has no row of its own.
- **Web:** "New" says what it counts; the guess about "compact" is shown only for a large rest.
- **Web:** the newest point of a curve names its programs too, from the minute noted last.
- **Web:** Resources scrolled to its end no longer jerks up and down with every new value.
- **History:** opening it is tried again when another run holds the database, and the warning names the step.

### Internal
- **CI:** `taiki-e/install-action` 2.91.13.

## 0.71.0 (2027-01-02)

### Before the update
- Nothing to do.

### Changed
- **Web:** in the card of a running night the bars mean time: one scale for all, the full width being the whole night, each part where it happened and as long as it took, with a mark at what is usual (V-750).
- **Updates:** projects the backup does not stop get their new image while the others start again, and are checked with them, so every restart of the night lies in one window; in the cockpit the row "Container updates" is gone (V-752).
- **Backup:** while Borg writes an archive, one line with what is read and written renews itself in the terminal and the live view, and one line sums up the archive afterwards instead of Borg's JSON (V-747).
- **Log:** the lists AXIOM asks Docker for (containers, images, volumes, services) no longer stand in the log and the live view; the line about the container update names the containers with a new image (V-751).
- **Web:** under "Backup", the copies are shown once per archive instead of one row per service: the chain Original, Borg, Pi with size, new data and time to read back, and the services it holds; below, how long each service was away last night against what is usual, and what it holds on the disk (V-786).
- **Web:** in the card of a running night "Services offline" lasts from the first stop to the last start, and durations show seconds from 10 minutes on too (V-749, V-754).
- **Web:** in the card of a running night the running bar pulses, and running and waiting steps show their usual time, on a phone too.
- **Nextcloud:** AXIOM looks every 5 s instead of every 30 s whether AIO is ready, with the same longest wait; the progress note comes every minute instead of every 5.

### Fixed
- **Web:** what is not new in the last fetch of the Pi is named as an assumption.
- **Pi:** what a fetch brought is counted against the last snapshot, so a fetch that was paused counts whole, not only its last session.
- **Web:** nothing on the backup disk counts as the space of a service; a helper of AIO that mounted it while the space was measured made a night show 1 TB more for Nextcloud and the next 1 TB less.
- **Web:** a shared folder stays a row of its own while one of its services is gone at the moment of the measurement, instead of moving to another service for a night.
- **Web:** under the copies, each one has its date and time; under "Who uses the space", services with a bar too short to read name their parts as numbers; under "Read and written", "System and AXIOM" is explained as what could be given to no service.
- **Nightly:** the restart no longer leaves its step recorded as failed with status 143.
- **Web:** the card of a running night showed "Services offline 0 s" and no running bar: the live state gave the start of the backup as the start of its current phase; the running bar now also pulses.

### Internal
- **Test:** the browser test draws the card of a running night (V-748); its map and chart checks no longer fail by chance on a busy machine.

## 0.70.2 (2027-01-01)

### Before the update
- Nothing to do.

### Changed
- **Web:** under "Resources", the programs of a container, project or service of the host are shut until its row is tapped; before, those of the three largest were open.
- **Web:** the ranges of 10 minutes to 1 hour under "Resources" are drawn anew every 5 or 10 seconds instead of every second, and not while a finger is on the screen or the page is being scrolled.

### Fixed
- **Web:** "Resources" no longer stutters on a phone with many containers: every second, and at every move of a finger over a chart, everything measured was gathered again.

## 0.70.1 (2027-01-01)

### Before the update
- Nothing to do.

### Fixed
- **Web:** choosing a range under "Resources" no longer makes the page stand still for a second or two with many containers. That came with 0.70.0: for every point of a curve, everything measured was gone through again. The charts are also no longer drawn twice when there is nothing new.

## 0.70.0 (2027-01-01)

### Before the update
- Nothing to do.

### New
- **Pi:** `axiom status` says whether a due restart needs a full one (new kernel or firmware). If not, it names the command for a soft restart, during which USB disks keep their power (V-778).

### Changed
- **Security:** what goes to an `https://` address (Matrix, ntfy, heartbeat, GitHub) no longer follows a redirect to plain `http://` (V-780). An address set as `http://` works as before.
- **Web:** on a phone or a narrow window, a tap on the map marks the service and the map stays in view; the marked name then shows "Details ›", which leads to them. Before, every tap scrolled the map away (V-785).
- **Web:** a map that became flat because the browser took its graphics away is drawn in space again at the next look at the page, at most twice per visit (V-782).
- **Web:** in the light look, text in green, orange and red is darker and easier to read; points, lines and areas keep their colours (V-783).
- **Web:** "Who talks to the outside" says the most connections at one moment over all countries, no longer the highest values of every country added up. For the hours before the update it knows only the highest of a single country (V-784).

### Fixed
- **Monitor:** a dismissed finding that is over is closed, and told again if it comes back. Before, it stayed in the list for good, and the same problem later was silent: a full disk, a missing mount, a missed night.
- **Commands:** started in a folder that no longer exists, such as the cgroup of a service that was restarted since, AXIOM goes on in `/`. Before, every `docker compose` failed there, so services could be neither stopped nor started.
- **Status:** "services running in …: unknown" says why.
- **Web:** the map that falls back to the flat one no longer runs over what stands below it on a phone, and the wheel scrolls the page again.
- **Web:** on a screen with fine pixels a slow device drew the map twice per picture after the first step down and never got the flat one. The map also rests while its next point is not due, drops points that were due while nobody saw it, fits new services and the edges of its plates into the picture, leaves Ctrl, Cmd and Alt shortcuts to the browser, and has a name for screen readers.
- **Web:** on a phone, a finger that lands on a name of the map turns, zooms and scrolls as beside it; before, nothing happened, or the map turned instead of zooming. Names are easier to hit, and fewer of them are hidden.
- **Web:** sums over a range ("added up", "In the time shown") count the running day or step only as far as it has passed; before, a day that had just begun counted whole.
- **Web:** "Time spent waiting" of a project is that of its container that waited longest; before, its containers were added up, also beyond 100 %.
- **Web:** explanations under "Resources" fit what is measured and the view shown: projects, one way of the network, containers on top of the host, mirrors (queue, time of reads and writes), temperature of whole devices, requests in five minutes.
- **Web:** the map of the world starts with the country that asked most, stays away if its shapes cannot be loaded, and writes days in the language of the page. In the flat map and the chosen service "running" is translated.
- **Web:** small things of the look: distance between a text and the choices below it, the field for the restart time, the sign for "did not run" and the status in the live log in the light look.

### Internal
- The page check also loses the graphics of the map on a phone and looks at the flat one after it, drags it by a name, and checks the translation of every explanation.
- The release tries again when GitHub fails while it is published; before, one HTTP 500 cost the whole run. It stops if it was not started from `main` (V-781).

## 0.69.0 (2027-01-01)

### Before the update
- Nothing to do.

### New
- **Web:** an action of the cockpit that fails (restart, backup, job, unblock and so on) sends a message with the reason, and every page shows it for an hour or until the same is asked for again. Before, it stood only in the log (V-773).

### Changed
- **Web:** "Programs and logs" counts the RAM of a program as "Resources" does: only its own memory.
- **Web:** the nightly measurement of the space also counts what lies in subvolumes of the same Btrfs (`/home` as `@home`, a folder of its own for photos) for its service; before, it stood under "rest". Snapshots stay out. Where there are such subvolumes, the first night shows one jump at these services, also in their growth a day (V-777).
- **Live data:** a log shown for 1 h or 24 h is read from Docker once and then only for what is new, beside the values of the seconds, which no longer wait for it and get no gaps (V-774).
- **Setup:** with the cockpit switched off in `config.toml`, `axiom setup --enable-timers` stops and removes its units, and `axiom check` names those still there (V-776).

### Fixed
- **Setup:** after an update systemd reads changed units anew and the services of the cockpit start with them. Before, new limits and settings, such as those of 0.68.1 for the memory of the live data, counted only after a restart of the server.
- **Web:** paged back while the second lock is closed, "Resources" asked for the same values hundreds of times a second and never said why nothing came.
- **Web:** in ranges over about five months, where a point is several days, its list of programs is that of all these days, not of the first one.
- **Web:** a list of programs that could not be loaded once is asked for again.
- **Web:** two actions of the same kind at once, such as two restarts, are both done; before, the second failed unseen.
- **Web:** a broken link to "Resources" or "Services" opens the view instead of stopping it.
- **Restore:** `axiom restore system` fills the new disk compressed, as the system was. Before, a system mounted with `compress=zstd` came back uncompressed and could fill a disk of the same size before it was done.
- **Monitor:** the message about an endpoint of `healthcheck.urls` says what was expected ("below 400"), not "expected: ".
- **Pi:** an all-clear that could only be delivered later no longer says "0 pulls in a row".
- **Status:** `axiom status` marks a late pull after `OFFSITE_PULL_OVERDUE_SECONDS`, as the monitor does; before, it always took 3 days.
- **Dry run:** `axiom backup run --dry-run` says so when the Borg repository is busy; before, it promised a start.
- **History:** `axiom updates run --only …`/`--skip …` by hand is recorded like `axiom updates run`.
- **Versions, monitor:** the image of a service is also found if a block such as `environment:` or `ports:` stands before `image:` in the Compose file.

### Internal
- The page check also checks the translation of the explanations of "Host".
- The page check answers as an open second lock with invented values and once more as a closed one; a question repeated without end fails it (V-775).
- The disk test "beside a backup defrag waits" looks for the words the program says today; it failed although defrag waited.

## 0.68.1 (2027-01-01)

### Before the update
- Nothing to do.

### Changed
- **Web:** paged back, the time between the arrows of "Resources" no longer wraps and "Now" is no longer cut off; a time without values says so.
- **Live data:** the service gives back the memory it needed for large container logs; before, it stayed near its limit of 256 MB.
- **Web:** the grey "Kernel and short-lived" of "Host" is now "Kernel and unassigned": for RAM it is no short-lived processes but what no container and service is charged for.

## 0.68.0 (2027-01-01)

### Before the update
- Nothing to do.

### Changed
- **Web:** the RAM of containers and services is counted as the server's: files kept in RAM no longer count, so the parts no longer add up to more than what is used. Values are lower than before; older curves keep the old way. A program counts only its own memory, the rest is "Shared memory and kernel".
- **Web:** the list of a point is shorter: open are only the largest three with a program worth a look, small programs are one line, rows at 0.0 % are folded, what no program accounts for is named for each measure, the programs of the page job stand under "AXIOM: web page", and the list stays where it was scrolled to.
- **Web:** colours that are easy to tell apart, no list of names above a split chart, "1 h" instead of "61 min", a "Kernel and short-lived" area that does not look like a gap. In the ranges of seconds swap, disks and waiting of the services of the host are no longer left out.
- **Web:** "What happened" says runs in plain words, and names on the map of a phone are no longer cut off.
- **Web:** what `axiom-feed` notes of the processes in memory is limited to 12 MB.
- **Web:** on a phone the heads of "Resources" and of the live lines are compact: the explanation is behind "?", the name filter behind a sign, the comparison under "⋯", two rows of log sources with "All", and every log line has the address on a line of its own.
- **Web:** in ranges under a day the arrows of "Resources" have "Now" or the time between them, not a date: they step by the length of the range.

## 0.67.0 (2027-01-01)

### Before the update
- Nothing to do.

### Changed
- **Web:** tap a moment and one list stands below the chart, for exactly the time of that point of the curve, marked as a stripe and named, with ‹ and › to step on: the containers, projects or services of the view, each with its programs and bars. Under "Total" it leads to Containers and Host.
- **Web:** every process is noted, not only the busiest: each minute for seven days; in the ranges of seconds every few seconds for the last hour (behind the second lock); and what each program used a day, on average and at most, for good, so the list works for months too. `axiom-feed` looks every ten seconds, also while no page is open (about 0.1 % of one core).
- **Web:** at "100 %" RAM and swap show what is free as a light area up to the top and in the list.
- **Web:** an enlarged chart fits the screen.
- **Web:** above a split chart only the containers, projects or services of the view are named. "?" and the enlarge button stand level with the title, the RAM sum has its own line, "100 %" looks like a button, dates no longer break, states of system services are translated and AXIOM units are named as elsewhere.

## 0.66.0 (2027-01-01)

### Before the update
- Nothing to do.

### Changed
- **Web:** a button "100 %" beside the zoom of "Resources" scales up to what there is: 100 % for percentages, all of the RAM, all of the swap. In the Host view the containers then show in full. It replaces "Percent scale" under "⋯".

## 0.65.0 (2027-01-01)

### Before the update
- Nothing to do.

### Changed
- **Web:** "Resources" has four views: Total, Containers, Projects and the new **Host**, split by the services of the host for processor, RAM, swap, disks and waiting. Its scale fits the host; all containers lie on top as one grey block and may reach beyond the picture. The network is not measured per service.
- **Web:** tap a moment, then a name, to see its processes with bars, path, and processor, RAM, swap or disk; in the Host view all processes of the host stand there at once. The grey block switches between Containers and Host.
- **Web:** "What uses the most" follows the view; the five largest programs and "Services on the host" below the containers are gone, and the programs are no longer measured apart.

## 0.64.0 (2027-01-01)

### Before the update
- Nothing to do.

### Changed
- **Web:** everything of AXIOM among the services and processes is called "AXIOM: …" in the same way.
- **Web:** instead of the live list of all processes: tap a moment in the processor or RAM chart and the processes of that time stand below it, with path and container or unit, the 30 busiest by processor and by memory, kept for 7 days from this update on (V-767).
- **Web:** the power is one line under "System" with its versions; the block and its chart on "Resources" are gone. The folded "What uses the most" is a plain line.

## 0.63.0 (2027-01-01)

### Before the update
- Nothing to do.

### New
- **Web:** "All processes" under the processor and RAM charts lists every program with its path and container or unit, live, never with arguments (V-767).

### Changed
- **Web:** "What uses the most" and "Power" on "Resources" are folded until they are opened.
- The night report names only what is newly open since the last one (V-766).
- **Web:** on a phone the page's name is the title and the state stands below it; a tap no longer draws a square behind round buttons.
- **Web:** writing the cockpit page is its own line among the services on the host, apart from the tick (V-768).

### Fixed
- **Web:** the note about the backup takes the time the services really stood still, not the whole backup.
- **Web:** a share of nearly all data is no longer rounded up to 100 %.

## 0.62.0 (2027-01-01)

### Before the update
- Nothing to do.

### New
- The log of a container can show the last hour or 24 hours, and "Copy" takes what is shown (V-759).
- "Copy" on the output of a job (V-760).
- "axiom watch" says how long a job took last time; the space measurement says which of its three parts it is in, defrag and tidy count their folders, and "axiom watch JOB" shows how far Borg and the Pi's scrub are (V-761).
- **Command:** `axiom watch` names every job at work, also one that runs beside maintenance, and `axiom watch JOB` follows its output. (V-756)

### Changed
- The Borg check reads all data twice a year (first week of January and July) instead of every quarter.
- **Web:** "Resources" opens all services on the host with "All", and shows AXIOM's own feed unless "Show" is set to leave it out.
- **Web:** the service "axiom-tick, mostly the cockpit" is called "AXIOM: tick and web page".
- **Web:** a scheduled job among the services on the host is called by its name, without the long number of its unit.
- The night report ends with date, time and how long the night took; the host name is gone, and only a step that did not simply go well is listed.
- **Web:** databases that do not answer share one line; on a phone a service takes two lines; the state and last scrub of a mirror stand with its pool only (V-763 to V-765).
- The storage page no longer draws the read and written curves per disk; they are under "Resources" (V-758).
- **Web:** the line "Last scrub" is red only for a day when everything it found was repaired, like the state of the mirror; the numbers stay. (V-757)
- **Web:** "Programs and logs" of a container has a button that copies all it shows. (V-755)

### Fixed
- **Web:** on "Resources" the chart no longer jumps up and down while a finger moves over it; the legend has fixed columns.
- The night report no longer names a dismissed or muted finding under "Still open".
- **Web:** the storage page no longer calls the disks healthy while a pool counts errors; a German percentage in "The last seven days" has its comma; an empty timetable draws no hours.
- **Web:** "Read and written" on the storage page shows disks with Btrfs again; their device was looked up by a number no disk has, so they were missing.

## 0.61.0 (2027-01-01)

### Before the update
- Nothing to do.

### New
- **Web:** on the storage page, "In which night it grew": one bar per night of the last 30; a tapped night lists the services with the folder that moved most (V-747), and for the system disk what only snapshots hold, images nobody runs and the rest (V-753; these three from the first night after the update).
- **Web:** on the page of a service, "Programs and logs" of a container shows with the second lock the programs inside it with processor and memory (names only, never arguments) above its live log. (V-745)
- **Web:** the backup page says what the Pi's last fetch was made of: how much it moved, how much of that is new data and by how much the repository grew or shrank; the running fetch names its new data. (V-748)

### Changed
- **Monthly report:** how full a disk is on the day of the report, with the change since the first night of the month and, if clearly higher in between, the highest value and its night. (V-750)
- **Schedule:** a dry run of the tick leaves the recorded tick status alone. (V-749)
- **Web:** "Details" and an enlarged chart scroll to the first chart, not up to the heading and the choice of the time range.

### Fixed
- **Schedule:** one note says that a job is still open, for every job. A `storage-apt` that was put off once is no longer started again every minute, and one that a restart cuts off is started again. (V-751)
- **Monitor:** a job that is at work is not reported as waiting for more than a day. (V-752)
- **Storage:** a night that ends early, fails or never runs no longer leaves a gap: after 30 hours without one the monitor takes the measurement of the disks and says so in the log. (V-754)

## 0.60.2 (2026-12-31)

### Before the update
- Nothing to do.

### Changed
- **Schedule:** `axiom schedule` shows in a column `MAINTENANCE` whether a job runs beside it, waits, blocks it or is it, instead of lists below; `LAST SLOT` names the start only where it differs from the slot. Only the nightly run keeps a rule of its own. (V-744)

### Fixed
- **Setup:** a deleted `NIGHTLY_LATEST_START` is not added again. (V-738)

## 0.60.1 (2026-12-31)

### Before the update
- Nothing to do.

### Fixed
- **Backup:** a new image that does not come up goes back right after the start, while Borg still reads, instead of after the backup. (V-741)
- **Schedule:** one start check reads the declared rule of every job, for the tick, by hand and from the cockpit; no job has a check of its own. (V-743)

## 0.60.0 (2026-12-31)

### Before the update
- Nothing to do. `NIGHTLY_LATEST_START`, if set, has no effect any more.

### Changed
- **Schedule:** `axiom schedule` says which jobs run beside maintenance, wait for it or keep it out; a job that waits for more than a day is reported. `NIGHTLY_LATEST_START` has no effect any more, `NIGHTLY_LATEST_RESTART` takes its place. (V-738)
- **Nightly:** a scheduled night that is still at work after 06:00 (`NIGHTLY_LATEST_RESTART`) begins no apt updates and no reboot; they wait for the next night and an alert says so. (V-740)
- **Backup, updates:** the start after the snapshot already uses the pulled images, so containers restart once. If the backup then fails they stay, the day's snapshots are kept and no further image is pulled until a backup succeeds. (V-741)

### Fixed
- **Schedule:** what was put off survives a restart; own scripts, the backup check and `storage tidy` that a restart cuts off are started again; a storage node's apt job that meets maintenance is started again instead of failing. (V-738)
- **Storage:** a Btrfs scrub that a restart cut off goes on after the boot. (V-737)
- **Storage:** `storage tidy` that meets maintenance is started again afterwards instead of being lost for a week. (V-739)

### Internal
- **CI:** the page check presses every button of every view once, in desktop and phone width, and fails on a script error or when what a button opened cannot be closed. (V-736)

## 0.59.1 (2026-12-31)

### Before the update
- Nothing to do.

### Fixed
- **Web:** "⛶" on a chart under "Details" enlarges it instead of going back to all charts; from there one step back returns to the details.

## 0.59.0 (2026-12-31)

### Before the update
- Nothing to do.

### Changed
- **Web:** the main view shows only "Network: internet"; "Network: home network" is behind "Details", with a sum of its own, "Home network, added up". (V-735)

### Internal
- **Web:** `axiom-count` asks `nft` for the counters only, which takes less processor time.

## 0.58.0 (2026-12-31)

### Before the update
- Nothing to do.

### New
- **Web:** internet and home network are measured every few seconds like the other live curves, by a new small service, `axiom-count`, that may only administer the network. (V-728)

### Changed
- **Web:** "Network: internet" and "Network: home network" replace "Network to the outside" and "Internet and home network"; "Internet, added up" counts the internet only, the VPN is a line of its own in no sum. (V-722)
- **Web:** one card per disk, "… read and written", replaces "Disks: read and written". (V-723)
- **Web:** "Network of the containers" shows only under "Per container" and "Per project". (V-727)
- **Web:** "By day and month" shows internet and home network apart; earlier days have the sum. (V-729)
- **Web:** on a phone the tables of "Services" and "Traffic" show each row as a card. (V-732)
- **Web:** on a phone, full screen of the live lines shows nothing but the lines and a button to leave, and an enlarged chart takes the whole screen; the back gesture leaves both.

### Fixed
- **Web:** one minute without a measurement is filled from the next and logged, and what is measured once a minute reaches the right edge of the short ranges. (V-724)
- **Web:** a device of the home network that reaches the server by its public IPv6 address counts as home network. (V-725)
- **Web:** explanations fit the view shown, "Server only" also stands on the network cards, the text above the charts no longer promises a hidden line, and "?" and "⛶" no longer lie over an explanation. (V-726)
- **Web:** while CrowdSec does not answer, "Security" no longer says that nobody is blocked. (V-730)
- **Web:** one of something is named in the singular. (V-731)

### Internal
- **CI:** the page check opens every view in the width of a phone in German and fails on a covered or missing explanation, a sideways scroll, a cut table or a text without translation. (V-733)

## 0.57.0 (2026-12-31)

### Before the update
- Nothing to do.

### Changed
- **Monitoring:** "Details" and an enlarged chart are a page inside the view instead of a window over it: the navigation, the choice of containers and projects and the time range stay usable. (V-721)

### Fixed
- **Tick:** `tick --dry-run` judges by the record of the real tick and writes none of its own, so the self-update no longer logs "missed its slot" for jobs that ran. (V-720)

## 0.56.0 (2026-12-31)

### Before the update

- Nothing to do.

### Changed

- **Cockpit:** after a restart the overview shows the night before it and which services are not running yet, until you close it (V-714).
- **Cockpit:** in the night view a phase that repeats is one line, and only the step that failed is marked, with its status (V-716).

### Fixed

- **Night:** a planned restart no longer ends as a failed night with false findings and an undeliverable forecast: a night that restarts does its measurements, forecast and health checks after the verified restart, and a run that is being stopped reports nothing (V-715).
- **Cockpit:** "failed" of the last night was not translated (V-717).
- **Storage:** no warning about "nofail" for subvolumes of the system's own file system (V-718).
- **Messages:** a failed mailer is named with its status, not with `Some(1)` (V-719).

## 0.55.0 (2026-12-31)

### Before the update

- Nothing to do.

### New

- **Cockpit:** under "Network", "Details": a chart of what has added up in the time shown, received and sent (V-713).
- **Cockpit:** "Security" shows the city of an address, read on the server from the database of CrowdSec; no address is sent to anybody (V-707).
- **Cockpit:** in the log of "Traffic", older requests load by themselves when scrolling up, and after a jump to a date newer ones when scrolling down; no button (V-711).

### Changed

- **Cockpit:** the sum under a chart of traffic or disks is of the time shown and moves with it, no longer since the start of the server (V-712).
- **Cockpit:** requests and the slowest answers also show in the ranges up to one hour, in steps of five minutes (V-710).
- **Cockpit:** an action that needs a fresh unlock leads straight to it and runs when you are back, without a second click (V-705).
- **Cockpit:** "Security" shows one dense table of everything blocked or noticed, by CrowdSec, the login service and Nextcloud: blocked first, with origin, reason, requests, times and the button to unblock; a tap on an address shows what it asked (V-703, V-706).
- **Cockpit:** what a container exchanged with the outside is no longer counted; the counting table is made anew (V-702).
- **Cockpit:** the three folded tables of "Traffic" are one, "Volume", with a choice of the view (V-698).

### Fixed

- **Cockpit:** in the views of the last hour, "Received" or "Sent out" made the chart of the containers disappear; the live feed counts each way now, and a choice without values is not offered.

### Internal

- **Build:** the long run of the scenarios before a release is split over two machines (V-708).
- **Build:** Rust 1.101.0, newer libraries (rusqlite, sha2, signal-hook, flate2 and others) and install tool (V-709).

## 0.54.0 (2026-12-31)

### Before the update

- Nothing to do.

### New

- **Cockpit:** "Security" shows the addresses Nextcloud slows down and can forget their failed tries (V-681).

### Changed

- **Cockpit:** the network of the containers lies under "Details" of "Network", also in the split by container; what they exchange with the outside is a choice there instead of a chart of its own (V-698).

### Fixed

- **Cockpit:** in the live views "Network to the outside" stayed at 0, because the feed counted in a network of its own.

## 0.53.0 (2026-12-31)

### Before the update

- On the server: `sudo apt-get install -y btrfs-compsize` (V-654).

### New

- **Storage:** once a week the folders of the databases, or those in `DEFRAG_FOLDERS`, are measured and rewritten where much is allocated but in no file; folders a defragmentation left out are reported (V-654).
- **Cockpit:** the network of the containers shows received and sent together or each on its own; each way counted from this version on (V-677).
- **Cockpit:** under "Network": received and sent by internet, home network and VPN, and per container with the outside, counted by a table of AXIOM in nftables that only counts (V-674, V-673).
- **Cockpit:** "Traffic" shows per month how often the line was free, partly used or full; needs `line_down_mbit` and `line_up_mbit` under `[web]` (V-678).
- **Cockpit:** "Security" lists the addresses CrowdSec noticed in 30 days, one row each with its reasons, the paths it asked for and a way to unblock, and counts them by reason, country and network (V-681).

## 0.52.0 (2026-12-31)

### Before the update

- An archive still named `<host>-YYYY-MM-DD_HH-MM[-name]` is no longer seen by retention and restore; rename it first with `borg rename` to `YYYYMMDD_HHMM00-<host>[-name]` (V-612).
- On the Pi: `sudo apt-get install -y borgbackup`, or the scrub warns that the repository was not checked (V-694).
- Otherwise nothing to do. For the limit of the line in the network chart, set `line_down_mbit` and `line_up_mbit` under `[web]`.

### New

- **Cockpit:** "Security" lists whom Authelia blocks (users and addresses), and both its blocks and those of CrowdSec can be lifted there, after asking back (V-682, V-684).
- **Cockpit:** the speed of the internet line, down and up, as a limit in "Network to the outside" (V-676).
- **Cockpit:** countries on "Security" carry their flag.
- **Cockpit:** "Traffic" shows, folded away, what each service received and sent over 24 hours, 7 and 30 days, all, from the internet or at home; counted from this version on (V-672).
- **Cockpit:** "Traffic" shows, folded away, what the server received and sent per day and month (V-675).
- **Pi:** once a quarter it checks the repository it copied and alerts if it is damaged (V-694).

### Changed

- **Storage:** a server defragments every quarter (15 January, April, July, October), not twice a year; a Pi once, in April (V-689). A time set with `axiom schedule` stays (V-687).
- **Pi:** 2 monthly snapshots are kept, not 6; older ones go at the next pull (V-688).
- **Backup:** the old archive-name format is no longer read (V-612).

### Docs

- **Web:** the outdated concept of the cockpit is removed (V-692).

### Internal

- **Release:** the notes hold every version since the last release; a release fails while "Unreleased" has entries (V-690).
- **Build:** Dependabot proposes newer crates and Rust toolchains once a quarter (V-695).
- **Code:** a check that a newer Clippy rejects is rewritten (V-680).

## 0.51.4 (2026-12-31)

### Before the update

- Nothing to do.

### New

- **Cockpit:** under "Network to the outside", how much was received and sent in all over the chosen range (V-675).

## 0.51.3 (2026-12-31)

### Before the update

- Nothing to do.

### Changed

- **Cockpit:** stacked charts of containers or projects name their five largest with values; their explanation says what is stacked.

### Fixed

- **Cockpit:** the live access logs offer every service that ever had a request, the busiest first, not only those among the lines loaded; choosing a quiet one looks further back.

## 0.51.2 (2026-12-30)

### Before the update

- Nothing to do.

### Changed

- **Cockpit:** "Network to the outside" shows received and sent as two lines of the server's network cards, under every split, with average and peak of each; the containers have their own chart behind "Details", no longer in the same picture.

## 0.51.1 (2026-12-30)

### Before the update

- Nothing to do.

### Changed

- **Cockpit:** "repaired" after a scrub leaves the picture of the disks 24 hours after the scrub, if all was repaired; the details of the mirror keep it (V-671).
- **Setup:** asks to fill in settings only when one is missing (V-670).

## 0.51.0 (2026-12-30)

### Before the update

- Nothing to do.

### New

- **Cockpit:** the version of AXIOM heads "Versions" on the System page and stands at the end of the Overview (V-669).
- **Storage:** `axiom history forecast-skip system|data|backup|pi` lists the changes of a disk; with a date it leaves that one, such as a clean-up, out of the forecast and keeps all other data; `--undo` takes it back (V-668).

## 0.50.2 (2026-12-30)

### Before the update

- Nothing to do.

### Fixed

- **Cockpit:** the disk forecast counts what is used now, not what the last night saw: after a clean-up the days and the pace change at once, and fit the line of the chart. No `forecast-reset` needed (V-667).
- **Cockpit:** under "Resources", a container or program that did not always run is no longer shown too high on average: a minute in which it did not run counts as zero, as for the services on the host (V-665). Days already summed up keep their old value.
- **Cockpit:** "Per service" under the forecast puts the services, measured at night, beside the pace of the nights, not beside the live one (V-667).

## 0.50.1 (2026-12-30)

### Before the update

- Nothing to do.

### Changed

- **Monitor:** a run asks each Compose project once, not twice, which of its services run; same checks, less processor time (V-666).

### Fixed

- **Cockpit:** "Services on the host" no longer shows the monitor and the tick far too high: a minute in which a service did not run counts as zero, and the runs of the monitor and the tick count with what they used (V-665).

## 0.50.0 (2026-12-30)

### Before the update

- **Snapshots:** the system now keeps the snapshot of **one** night (was 3); set `SNAPSHOT_KEEP_NIGHTS = 3` first if you want the older ones kept, or they go at the next night (V-664).
- **Docker:** every night removes stopped containers of no stack, all images nothing uses or names (only those a registry can give back), and the whole build cache; volumes are never touched. Start or remove by hand what you still need (V-658, V-644, V-652).
- **Updates:** the old image of an update is kept 3 days instead of 14 (V-646).
- **Btrfs:** `axiom health` now warns if the system's Btrfs is mounted without `compress=zstd`; add it in `/etc/fstab` ([installation](docs/installation.md), V-657).

### New

- **Storage:** `axiom history forecast-reset system|data|backup|pi` starts the forecast of a disk anew, for example after a large clean-up; the chart keeps its history and marks from where the forecast counts (V-660).
- **Config:** a number or `true`/`false` written in quotes is accepted, with the same limits (V-661).
- **Storage:** `axiom diagnose` and the cockpit's storage page say where the space of a Btrfs went: each subvolume, only held by snapshots, and allocated but in no file (V-649).
- **Cockpit:** the charts of the storage page show a line under the pointer or finger, with time and values; the read and written curves too.
- **Updates:** the night names what the Docker clean-up removed (V-644, V-658).
- **Updates:** `axiom updates history` still names the registry digest of an old image that is deleted, so it can be pulled again (V-647).

### Changed

- **Updates:** the night cleans Docker harder: unused images at once, stopped containers of no stack, the build cache (V-658, V-652).
- **Updates:** old images of an update are kept 3 days (V-646).
- **Storage:** `axiom storage defrag` rewrites every file, not only small pieces, compresses with zstd, leaves a folder that does not fit into the free space, and says how much it freed (V-651).
- **Storage:** the system snapshot of one night is kept (V-664).
- **Storage:** the disk forecast starts anew when the file system changes its type, for example ext4 to Btrfs (V-650).
- **Cockpit:** while no page is open, the live service does not make the state of what runs (V-643).
- **Cockpit:** on a phone "What it says" shows time and line side by side (V-642).
- **Health:** a system Btrfs without `compress=zstd` is a warning (V-657).

### Fixed

- **Cockpit:** a service that a run has stopped is red at once (map, headline, service list and page, backup); before, it stayed green until the page was built again.
- **Cockpit:** on a phone each bar of a running job sits with its own step, no longer against the name of the next one.
- **Cockpit:** the disk chart ends with the use measured now, not with that of the last night (V-663).
- **Updates:** a way back whose tag is gone leaves the record instead of being removed again every night (V-645).

## 0.49.0 (2026-12-30)

### Before the update

- Nothing to do.

### Changed

- **Pi:** after its own update it tells the server the new version at once, not only at the next pull (V-641).
- **Self-update:** when the new program rejects the configuration, the closing error says why (V-639).

## 0.48.0 (2026-12-29)

### Before the update

- A machine below 0.45.0 updates to 0.47.0 first (`axiom self-update --version 0.47.0`): the old command `config validate` is gone (V-622).

### Changed

- **Storage forecast:** every change counts, also what was deleted; large cleanups are no longer left out, only a disk swap is (V-635).
- **Storage forecast:** the alert "full within 7 days in 1 case in 10" comes once and again only when the number drops (V-621).
- **Cockpit:** the curves of the last two weeks add up each finished hour once, not at every build (V-623).
- **Cockpit:** the page asks `btrfs` for the file systems and their members once per build (V-624).

### Fixed

- **Pi:** it updates itself again. Since 0.45.0 the check of a new program asked for the server's lists (`backup.targets` …), which a Pi does not have. A Pi on 0.45.0 to 0.47.0 gets this version by itself.
- **Pi:** when its own update fails, the log and the message say why.
- **Storage forecast:** measurements dated after the clock, left by a clock that ran ahead, are ignored until their time has come (V-618).
- **Cockpit:** the scale of a percent curve no longer goes to 120 % when the values are close to 100 %.

## 0.47.0 (2026-12-29)

### Before the update

- Nothing to do.

### Changed

- **Cockpit:** requests per country are counted from sums per hour that grow with the log, so the page is built sooner; the day and the week now begin at a full hour (V-631).

## 0.46.0 (2026-12-29)

### Before the update

- Nothing to do.

### Changed

- **Cockpit on the phone:** the header is two rows: page name and "View", then uptime and the state of the data. While new data loads, a ring turns, the text says how old the data is, and the "up" dot rests (V-628).
- **Cockpit:** opened after a pause, the page is written before this run's measurements, also when the minute run was just busy; the browser reports the visit at once and asks every second (V-629).

### Fixed

- **Cockpit:** Resources and Services no longer stay a minute behind the rest: `res.json` is written before `data.json` (V-630).

## 0.45.1 (2026-12-29)

### Before the update

- Nothing to do.

### Fixed

- **Check:** `axiom check` no longer calls `monthly`, `finding-lines.json` and `btrfs-rejoin-stopped` unknown files (V-626).
- **Web:** "Compare the ways" says "never" where a way finds the disk shrinking, and both ways show their typical month (V-627).
- **Web:** under a disk with only a few days of data, "today" and the first date are no longer printed over each other.

## 0.45.0 (2026-12-29)

### Before the update

- Nothing to do from 0.44.x. A machine on an older version updates to 0.44.1 first (`axiom self-update --version 0.44.1`): this version no longer converts what older ones wrote.

### Changed

- **Maintenance:** the command dispatch, the backup, the nightly message, the update run, the night and the two largest test files are split into smaller parts.
- **Old transitions removed:** run markers, web database tables, the Timeshift list, dropped settings, the old AIO Borg keys, the old container update kind and the old SMART finding keys are no longer converted; self-update checks the new program with `check --config`.
- **Maintenance:** one copy each of the boot id reader, the Compose project name, the SMART counter table and the phase recording.
- **Config:** `check --config` warns when a message server is reached by `http://` on another machine.
- **Web:** a new passkey and a newly unlocked browser are told by message.
- **Storage forecast:** one way instead of average and simulation; the look back is chosen among 14 to 365 days, without the extra weight of the last 30 days. "At least" counts the scatter and how little is known; "typical month" stands beside it (V-617, V-577, V-578, V-579, V-584, V-585, V-586, V-591).
- **Storage forecast:** a large cleanup that comes again counts against the growth, a one-off is left out; a disk swap is recognised by the file system (V-590).
- **Storage message:** it warns before the fill level of the monitor (90 %, backup disks 92 %) instead of before 100 %, also when 1 case in 10 reaches it within 7 days (V-576, V-580, V-588).
- **Cockpit:** "Compare the ways" says how many forecasts were judged and shows the plain miss; "Rest" stands by its size (V-582, V-583, V-593).
- **Monitor:** one jump of memory or swap use is no longer taken for steady growth (V-589).

### Fixed

- **Restart:** `axiom restart` leaves a run marker while it works, so a power cut in the middle is recovered at the boot.
- **Safety:** a rejoin and a snapshot rollback no longer start while the night is at work between two steps.
- **Snapshots:** the new snapshot is never removed at once after the clock was set back.
- **Pi:** a full backup disk no longer stays full: one old snapshot goes per failed pull, never below seven.
- **Diagnose:** every dotted name that is not a file name is masked as a host, whatever its ending.
- **Incidents:** only the ten newest incident files of each kind are kept, and the page counts their size.
- **Alerts:** an alert no channel accepted is sent later from one place only, and no longer twice.
- **Recovery and state:** recovery replaces the old run marker in one step; a tick state file that is garbled as a whole is reported and no longer read as empty.
- **Web:** the week before in the long view is complete; the days that are packed already are read too.
- **Web:** the folder of the cockpit's wishes is never reached through a link, and nothing but wishes in it is read or removed.
- **Log:** a full disk no longer pushes the old log generations out one by one.
- **Restore:** `latest` in `restore files` and `restore get` is AXIOM's newest archive, not one of Nextcloud AIO.
- **Snapshots:** a rollback that fails after Docker was stopped starts it again.
- **Power:** `poweroff` and `reboot now` announce only when they really start.
- **Web:** a look back with an absurd start no longer blocks search and history; a request that arrives byte by byte is dropped after 15 seconds; a passkey cannot take the id of another user's.
- **Pi:** the pull takes only plain files and folders from the server, without set-id bits.
- **Time:** after a clock that ran ahead was set right, alerts, retries, the tick, the rejoin and the Pi's fetch no longer wait for the length of the jump.

### Internal

- **Docs:** the example Caddyfile drops a `Remote-User` sent by the browser and compresses the page.
- **Web:** the sums per day of the curves are written only in runs that make the page or the long view, today's packed files of the search only hourly while nobody looks, and the usual range is kept for an hour: far fewer writes.
- **Web:** the curves of the page are added up in AXIOM instead of by `GROUP BY`, several times as fast, with the same values.
- **Release:** built without caches and only on GitHub's runners; the own-machine choice (V-376) is gone.

## 0.44.1 (2026-12-29)

### Before the update

- Nothing to do.

### Changed

- **Resources:** the values of the last ten minutes are kept in memory, so a page loaded again shows them as fine as before (V-575).
- **Resources:** `axiom-feed` is left out of the short curves, as its work grows while somebody looks; "⋯" shows it again. Files and alerts keep it (V-575).

## 0.44.0 (2026-12-29)

### Before the update

- Nothing to do.

### Changed

- **Web feed:** resource values are read every second while the page shows one minute (and two minutes after), every three seconds while it is open and every ten seconds otherwise; the files keep one line per ten seconds. The page asks again for values it missed. The list of the latest requests is written only for an open page, and where the values of a container lie is asked once (V-574).
- **Last nights:** long names such as "Nextcloud-Update" and "Container-Updates" no longer wrap, all rows are equally high.

## 0.43.0 (2026-12-29)

### Before the update

- Nothing to do.

### Changed

- **Cockpit:** opened after a pause, it asks for the new data every 2 s until it is there, and says so (V-570).
- **Cockpit:** during the night and other maintenance runs the page is made every minute, also while nobody looks (V-571).
- **The night in the cockpit:** the same parts in the running night, its times and "The last nights": services offline, Nextcloud update, Borg backup, package updates, container updates; the system snapshot only where it failed or took long (V-572).
- **Cockpit:** in a narrow window the sections go into a second row instead of being cut off; the uptime dot stays round (V-566).
- **Cockpit:** the date and time fields on the resources page and in the live view are buttons like the others; they open the browser's own picker (V-567).
- **The night in the cockpit:** shorter names; what only earlier versions ran is no longer shown (V-568).
- **Less work of the web feed:** while no page is open the state is made once a minute instead of every second (V-564); Borg and the serving rsync are looked for every 5 s, Borg only while a repository is held (V-565).

### Fixed

- **Cockpit:** a night that still runs is no longer shown on the Backup page as one that is through and was as usual (V-573).

## 0.42.0 (2026-12-29)

### Before the update

- Nothing to do. The new step times of a night appear from the first night after the update. A Pi whose scheduled jobs are stuck: `sudo systemctl stop axiom-job-storage-pull.scope` there.

### New

- **Monitor:** an alert when the tick started a job that never ran, with the last line of `cron.log` (V-548).
- **Uptime** (V-554): every page of the cockpit says in its head, with a green dot, how long the server has been running.
- **Older requests in the live view** (V-551): scrolling up loads what came before, "Older" does the same, and a date and time jumps there. While you read further up, new lines only wait.
- **Looking back on the resources page** (V-552): 1 h to 7 d page back with ‹ › or start at a chosen day; a line says how much is shown, from when to when. Needs the second lock.
- **Monitor:** a warning when the Pi has not asked the server for 12 hours (`offsite:silent`, V-547).

### Changed

- **Schedule:** a job whose start failed is tried again every minute within its catch-up window (V-556).
- A service with an empty or missing path is named with that path instead of only "never backed up" (V-553).
- **The night in the cockpit** (V-550): "Services offline", "Borg backup" and "Borg prune and compact" instead of one "Backup"; a tap opens the single steps. The step times of prune, compact, snapshots and updates are recorded from now on. Old step names are merged, what runs only when needed is folded away.
- "Who looked for weak spots" is at the bottom of the traffic page.
- The 2xx to 5xx filters of the live view say at the pointer what they mean.
- **Btrfs rejoin:** the job `btrfs-rejoin` runs every 3 minutes instead of every minute; an own line in the schedule stays.
- **Pools:** each disk is named by its serial number, with model, device and USB port; a missing disk says what was last in its place (not for one already missing at the update).
- **Shutting down is faster:** AIO and the service groups stop side by side also for the planned restart, `axiom poweroff` and `reboot now`, Docker updates, the Btrfs rejoin, `axiom restart` and `axiom stop all`, as in the backup. A busy AIO is still waited for before anything goes down.

### Fixed

- **Schedule:** in the repeated hour of the autumn night an "every" job no longer records an earlier slot as missed or runs it again (V-561).
- **Schedule:** with an unreadable state no new schedule is written, and `schedule run` no longer fails after the job started (V-562).
- **Schedule:** an unreadable list of moved runs is not written over (V-563).
- **Schedule:** a state file that cannot be read is no longer taken as empty and overwritten, which dropped all pauses; the tick starts nothing and reports it (V-558).
- **Nightly:** no reboot while the schedule state cannot be written, with an alert (V-560).
- **Schedule:** with a state file that cannot be written (disk full or read-only) no job starts a second time for its slot (V-555).
- **Scheduled jobs:** a process that a run leaves behind no longer blocks all later runs of the job (on a Pi no copy was fetched for 33 h after a self-update). Every start has a systemd scope of its own name.

### Docs

- **New:** concepts, every run step by step with flowcharts, a generated command list and cockpit pictures; long table cells are split up.

### Internal

- The scenarios with real programs wait less for the images that are broken on purpose.
- **Schedule:** an idle tick reads `config.toml` less often (V-557).
- **Schedule:** the tick split into smaller parts, its status file has one type (V-559).

## 0.41.0 (2026-12-28)

### Before the update

- Nothing to do.

### New

- **Monthly message** on the first night of a month: how the disks filled, backups, second copy, one line about the incidents (V-544).
- **Cockpit:** a kernel finding shows its log lines, to copy (V-545); "System" lists the last restarts: planned by AXIOM, shut down properly, unexpected (V-542).
- **Self-update:** two minutes afterwards one health check runs, so that findings come from the rules of the new version (V-541).

### Changed

- **Cockpit job** takes less processor time: indexes for the queries of the page, the databases read once for all, the finished steps of the last day kept (V-536, V-539). The country statistics are up to 10 minutes old; the databases, the comparisons, slowest and failed paths up to 5 minutes.

### Fixed

- **Cockpit buttons** (delete, mute, start, …) act at once instead of with the next run of the minute.

## 0.40.0 (2026-12-28)

### Before the update

- Nothing to do. `self-update` installs the new unit `axiom-look.path` by itself.

### New

- **Home screen app:** a long press offers "Resources", "Storage" and "Backup"; an icon that Android can cut to its shape (V-538). An already installed app takes it over after a while or when installed again.

### Changed

- **Cockpit job:** the page is made every minute only while it is open and visible (with the second lock), else every ten minutes, and at once when somebody opens it (new unit `axiom-look.path`). Measuring goes on every minute (V-536).
- **Cockpit:** an unlocked browser goes from the lock page straight to the cockpit, without "Open the cockpit". "Lock" in "View" still shows the page with passkeys and locking.

## 0.39.0 (2026-12-28)

### Before the update

- Nothing to do. The Pi follows the server by itself.

### New

- **Backup disk of the Pi:** the Pi tells the server how much is used and free after each new copy. "Storage" shows it with the same forecast as the other disks, and the night warns before it is full. Needs this version on both machines; the line appears after the first new copy.
- **The Pi follows the server more reliably:** it installs exactly the server's version (`axiom self-update --version X.Y.Z`), tries again after an hour instead of six, finishes a `setup` that did not get through, and alerts from the third failed try.

### Changed

- **A USB disk that drops out** and leaves I/O errors is one finding (`kernel:usb-dropout`) with the name of the disk and the times, instead of two counts of kernel messages (V-535).
- **Network per container** also draws what the whole server really sent and received.
- **Cockpit:** the start page is chosen for all devices (within a minute, with the second lock). "Percent scale" and "Peak line" moved from "View" to "⋯" on "Resources"; the peak line is hidden unless chosen. "Network" per container says that this is traffic inside Docker, not the upload. The chart under "Storage" says day and value under the pointer or finger.
- **Forecast:** "Compare the ways" shows from the second judged night how far each way missed, night by night. `sudo axiom web update` also times the parts of the page.
- **Messages** no longer end with a link into the cockpit.

### Fixed

- **Processor of the services on the host:** a job that runs for some seconds a minute (the cockpit, counted as `axiom-tick`) is averaged over the whole minute, no longer only over the seconds it ran.
- **Compare the ways:** the three column heads look alike; while the comparison is open the chart draws the line of each way, the tapped one bold.
- **Forecast:** what had been added shortly before a cleanup no longer counts as growth; a disk emptier than before is not forecast to fill up.
- **Cockpit on a phone:** moving a finger over a chart shows one line, not two, and lags less.
- **Cockpit:** "Waiting for disks" and "Files kept in RAM" are measured every 5 s like the lines beside them and no longer end earlier.
- **Pools:** a disk behind `dm-multipath` shows its size, temperature and role instead of "–".

## 0.38.0 (2026-12-28)

### Before the update

- Nothing to do.

### New

- **Storage forecast in two ways** (V-531): next to the average a simulation; each night both are compared with what really came, the closer one is shown by name, "Compare the ways" lists their hits and a "?" explains them; Theil-Sen is listed for comparison only (V-532). In their score too little growth counts double. A tap on a way shows what each service adds a day by it, and the rest (V-533).

## 0.37.0 (2026-12-28)

### Before the update

- Nothing to do. `axiom setup` / `config sync` takes the removed `[updates] ignore_units` out of `config.toml` and orders the file by topic; the files before are kept.

### New

- **Disk curves per disk** (V-519): how busy, time of reads and writes, queue depth and time for one read or write; they replace "Busiest disk" and "Slowest disk".
- **Since the start** (V-520): the network and disk charts say how much has moved since the server started.
- **Pools** on top of "Storage" (V-521): one line per Btrfs with type, state, size, used, free and last scrub; a tap opens the disks with size, temperature and error counters. "ONLINE" is green only if no disk is missing or has errors and, with several disks, everything is mirrored; a running scrub, balance or disk replacement shows with its progress.
- **Monitor:** a finding can be dismissed ("Delete" in the cockpit, `monitor dismiss KEY`); it comes back as soon as it says something new (V-526).
- **Monitor:** `monitor mute KEY` and `unmute KEY` (V-513).

### Changed

- **"Resources" shows one chart per area** (V-530): processor, RAM, network, disks, space used, temperature; the related ones open behind "Details", and "All charts at once" at the bottom lays them all out by area.
- **`config.toml` is kept in order by topic** (V-511): each setting stands below the heading of its group with the comments above it; the lines "added by AXIOM …" go. Values and own comments stay, tables are not touched; the file as it was is kept as `config.toml.before-order`.
- **Removed:** `[updates] ignore_units` (V-495): only Docker, containerd and the mounts of the services hold the updates up anyway.
- **Daily snapshots:** the mounted folder itself is named after it (`home`, `root` for `/`), not `top` (V-506).
- **Storage forecast:** from the whole history, newer changes counting more; a cleanup no longer cuts off what came before; a number from 2 days of data on, and without growth the daily rate and the earliest full date (V-523).
- **Cockpit:** what the host takes is listed by systemd service, measured from its cgroup every 5 s, with "Kernel and short-lived" for the rest, so that it adds up to "Host" (V-524, V-522).

### Fixed

- **Check:** `.axiom-daily` in the state directory is no unknown file (V-527).
- **Pi:** no `axiom-mount.service` on a storage node; `axiom setup` removes the one written before (V-529).
- **Monitor:** new kernel messages and a new failure of a job are told although the finding is muted (V-512); a failed run that no schedule repeats, like the recovery after the boot, goes after a day (V-526).
- **Cockpit:** the question mark and the full screen button of a chart are squares of the same size (V-525).

## 0.36.3 (2026-12-28)

### Changed

- **Cockpit:** one text filter beside the ranges of Resources works on every chart, the full screen and the list below, as in Beszel: what does not fit is faded, several words mean any of them; under "Total" the charts show the containers while it is filled (V-518).

## 0.36.2 (2026-12-28)

### Fixed

- **Cockpit:** a one-shot service that another one waits for no longer shows as missing once it ended with status 0 (V-516, V-517).
- **Cockpit:** long disk names no longer squeeze the values on a phone into one letter per line (V-515).

## 0.36.1 (2026-12-28)

### New

- **Backup:** `backup coverage` (and its alert) also names folders on the data disk that no target contains (V-510).

### Changed

- **Removed:** the copy of the system on the data disk and `restore system --copy`; after a dead system disk Borg brings the system back. Delete the old copies once: `sudo sh -c 'btrfs subvolume delete /.axiom-copy/*/root /.axiom-copy/*/s* /mnt/data-raid/.axiom-system/*/root /mnt/data-raid/.axiom-system/*/s*; rm -r /.axiom-copy /mnt/data-raid/.axiom-system /mnt/data-raid/axiom-binary'` (V-509).

### Fixed

- **Monitor:** a successful `boot recover` by hand also ends the report of a failed recovery after the boot (V-514).

## 0.36.0 (2026-12-28)

### Changed

- **Backup:** with `AIO_OWN_BACKUP`, AIO and the services stand once, together; all snapshots show the same stopped state (V-503).
- **Backup:** the service groups stop and start side by side, and AIO stops at the same time (V-507).
- **Offsite:** a second pull within the same minute succeeds; its snapshot name carries the seconds (V-502).

### Fixed

- **Web:** the running night names the phases of Nextcloud and its app step, and says "longer than usual" instead of an end time once a step is overdue.
- **Recovery:** after a boot without a recorded service state a one-shot service that ended with status 0 no longer fails the check (V-504).
- **Storage:** a second `storage rejoin` leaves a file system alone while one is at work on it (V-505).

## 0.35.3 (2026-12-28)

### New

- **CLI:** `axiom watch` shows the active run and follows its log; `status` and the message "another run is active" name it (V-501).

## 0.35.2 (2026-12-28)

### Changed

- **Storage:** a returned Btrfs disk is taken up after one to two minutes instead of up to twenty (V-499).
- **Storage:** a failed rejoin is tried again after an hour, three times a day at most, instead of once a day (V-500).

## 0.35.1 (2026-12-28)

### New

- **Restore:** before `axiom restore nextcloud` the state of now is kept as a Btrfs snapshot for at least 3 days (V-497).

### Fixed

- **Storage:** the rejoin of a returned Btrfs disk also stops containers outside the service list that use the file system, and says who still holds it (V-498).

## 0.35.0 (2026-12-28)

### New

- **Restore:** `axiom restore nextcloud` puts Nextcloud AIO back by itself, with AIO's own restore container (V-411).
- **CLI:** `axiom check` warns when `smartd.conf` lists a disk of a Btrfs mirror without `-d removable` (V-496).
- **CLI:** `axiom reboot now` and `axiom poweroff` stop AIO and the services cleanly and note the restart as wanted (V-494).
- **Messages:** what went out only by e-mail or ntfy because Matrix was not reachable is handed on to Matrix when it is back, with the time it was sent.
- **Web:** `axiom maintenance on|off` sets the maintenance page by hand, also in front of running services (V-415).

### Changed

- **Backup:** `axiom backup check` started by hand first says how long the last one took and that Ctrl+C stops it without harm (V-488).
- **Updates:** only a failed systemd unit the services need (Docker, containerd, a mount one of their paths lies on) holds the updates up; others are named in the report (V-491).
- **Web:** the maintenance page is only the answer of the proxy for a stopped service it cannot reach, per service; a running service is never behind it, also after an abort or a failed start. `axiom stop NAME` and a stop of Nextcloud AIO show it too, sites of services AXIOM does not manage never (V-415).

- **Config:** `config sync` adds a yes/no setting as a commented line with its default; a quoted `"true"` is refused with the way to write it (V-492).
- **Config:** the comment above settings that `config sync` adds names the version (V-493).

## 0.34.2 (2026-12-27)

### Fixed

- **CLI:** the live line stays one line whatever the title holds; a line break in it made every tick add a line.

### Docs

- Manual: how to replace a dead disk of a Btrfs mirror.

### Internal

- Disk tests: damaged blocks, no chunk left, the dead disk by the manual, defrag beside a backup (V-481).
- Night tests: whole nights with the real programs on a busy disk, each with one disturbance; weekly (V-480).
- **CI:** `real tests` no longer run on every push: at night if the program changed, on Mondays in any case, by hand and in `release` (V-489).

## 0.34.1 (2026-12-27)

### Fixed

- **CLI:** progress and result lines no longer cut a command after 72 characters; the live line uses the width of the terminal, result lines wrap.

## 0.34.0 (2026-12-27)

### Changed

- **Web:** Traffic, Live: each request shows its whole path (still without the query; share and reset links stay hidden) and, for Nextcloud, who was logged in.

### Fixed

- **Web:** Traffic, Live: "Full screen" shows the log and its controls only, on the whole screen; before, the page showed through and around it.

## 0.33.0 (2026-12-27)

### Before the update

- Run `sudo axiom setup` once after the update; from this version on `self-update` does it itself.

### New

- **CLI:** the Tab key completes commands, subcommands, options and the names of jobs, scripts and Compose projects; `axiom setup` installs it for bash (V-482).

### Changed

- **Storage:** a Btrfs with a disk missing is mounted `degraded` after 60 s instead of two minutes and more; setting `BTRFS_DEGRADED_AFTER_SECONDS` (V-484).
- **`axiom self-update`:** runs `axiom setup` of the version now in place, also after `--rollback` (V-483).
- **Web:** Resources: after a click the list below the chart follows the mouse, a second click holds the moment (V-486).
- **Web:** Resources: the dashed peaks no longer widen the scale; "View" can hide the peak line (V-487).
- **Storage:** defragmentation runs through without the 4 h limit and needs 15 % and 20 GiB free instead of 30 % (V-485).

### Fixed

- **Web:** the frame of a mirror on the map said "NaN errors" after a scrub that found something.
- **Storage:** a defragmentation that maintenance held back was never started again (V-485).

## 0.32.0 (2026-12-27)

### New

- **Web:** Resources: a click or tap on a chart split by containers lists every one of the moment below it; on a narrow screen ten and "All" (V-475).
- **`axiom setup`:** removes from `config.toml` the settings a version dropped and keeps the file as it was (`config.toml.before-dropped-settings`) (V-472).
- **Storage:** AXIOM balances by itself, within ten minutes, a Btrfs that can make no new chunk, and says what that freed (V-474; job `storage-balance`).
- **`axiom check`:** warns while a Btrfs on one disk keeps its metadata only once (V-473).
- **Monitor:** a message when a service stands longer than `MONITOR_STOPPED_MINUTES` (default 15) while a run holds the maintenance, Nextcloud too with `AIO_OWN_BACKUP` (V-469).

### Changed

- **Monitor:** messages read as one block per problem with a title, what happened, the commands to run on their own lines and since when; formatted in Matrix, no Host and Time head; the other open problems as one line each (V-477).
- **Monitor:** one slow tick is no alert any more; three within an hour or one over 60 s are, and the message says how long it took and what else ran (V-478).
- **Web:** Resources: the box beside the pointer shows the 15 largest and the sum of the rest, one value per line, names in full; on a narrow screen there is no floating box (V-475).
- **Web:** full screen of the 3D view on a phone is the model on black and nothing else; the back gesture or key leaves it (V-476).

### Fixed

- **History:** opening it writes nothing when nothing is to do, and a writer waits 30 s instead of 5 s: on a busy disk runs said "database is locked" and their events were lost (V-479).
- **Check:** `axiom check` no longer calls `system-layout.json` and `.axiom-snapshot` unknown, and names the command that removes the copies the Timeshift setup had made (V-389).

## 0.31.0 (2026-12-27)

### Changed

- **Backup:** one Borg archive per night for the system and all services (`<date>_<time>-<host>-full`) instead of one per service and one for the system; AIO's stays a second one. Older archives stay restorable and expire by days and months (V-461).
- **Web:** backup sizes and nightly growth are of the whole night's archive, no longer per service (V-461).
- **Web:** the page "Traffic" leaves out the requests to the cockpit itself (those to `host`); a switch shows them. Requests logged before the update stay counted under their log (V-468).
- **Storage / Backup:** the snapshots the backup reads stay for 1 to 30 nights (`SNAPSHOT_KEEP_NIGHTS`, default 3, now also for the system snapshots); `SNAPSHOT_PATHS` only names what else to save at that moment; with `AIO_OWN_BACKUP` the snapshots of Nextcloud stay too. The job `data-snapshot` and `axiom storage snapshot` are gone (V-470).

### Fixed

- **AIO / Backup:** AIO's restore of an archive of AXIOM's own AIO backup failed for an AIO without full-text search; AXIOM now makes the empty volume as AIO does (V-411, found by V-440).

### Internal

- **Tests:** `scripts/aio-test.sh` (workflow `aio tests`) backs a real Nextcloud AIO up with AXIOM and restores it with AIO's restore (V-440).

## 0.30.0 (2026-12-27)

### Before the update

- Run `sudo axiom setup` after the update: it renames `timeshift-excludes.list` to `rollback-keep.list`. The Timeshift package and its old snapshots can be removed by hand (V-389).
- A `.axiom-stage` folder on the backup disk is a leftover of the copy without Btrfs and can be deleted (V-389).
- Run `sudo axiom setup` after the update: it writes the udev rule that compares the disks of a mirror (V-466).

### New

- **Storage / Monitor:** after the monthly scrub AXIOM balances a Btrfs with little unallocated space, and every quarter its half empty data chunks; a message and a monitor alert only if space stays short (V-456).
- **Storage:** `axiom setup` writes a second udev rule with `ata_id`, so that a USB disk has its own name and not the one of its enclosure; only where no name in `multipath.conf` changes by it (V-453).
- **Storage:** every April and October the job `storage-defrag` defragments every Btrfs at night, only while 30 % are free; by hand `axiom storage defrag [--dry-run]` (V-462).
- **Storage:** every night a read-only snapshot of each subvolume in `SNAPSHOT_PATHS`, kept for 1 to 3 nights (`SNAPSHOT_KEEP_NIGHTS`, default 2); job `data-snapshot`, by hand `axiom storage snapshot` (V-457).
- **Monitor:** a Btrfs that can make no new chunk at all (less than 1 GiB unallocated on the disks it needs) is an alert at once (V-467).
- **Storage / Monitor:** before a Btrfs mirror is mounted, its superblocks are compared; disks with the same generation and a different log are reported, as files saved just before the last crash may be gone (V-466, V-464).
- **Boot:** `axiom check` warns while the kernel command line has no `panic=` (V-465).

### Changed

- **Backup:** all service groups stop at once, all snapshots are taken, all start again, instead of group by group (V-458).
- **Backup:** a group with a pulled update starts right after its snapshot, with the images it ran before; the new ones come after the confirmed archive (V-459).
- **Removed:** Timeshift and everything around it: the command `axiom timeshift`, the `TIMESHIFT_*` settings, its monitor check and the restore by hand for a system without Btrfs. The night step is `snapshot` (V-389).
- **Removed:** the copy of a system disk without Btrfs and the switch `BACKUP_SNAPSHOT`; what has no snapshot is read while its services stand (V-389).
- **Tests:** `restore-tests` also runs a server with the subvolumes `@docker`, `@containerd`, `@axiom`, `@log` and `@swap` (V-455).

### Fixed

- **AIO / Backup:** AXIOM's own AIO backup no longer refuses an AIO without full-text search, which has no volume for it (V-411, found by V-440).
- **Web:** the maintenance page covers only the sites of the services that are stopped; before, every site got it as long as any service stood (V-415). Only `axiom stop`, which stops everything, covers all.
- **Backup:** after a night with a pull, only the services that really got a new image count as updated; before, every group did, so services stood while Borg read (0.29.0), and one image that could not be held would still have done that to all of them.
- **Restore:** `axiom restore system --copy` finds the record of the system disk also where `/var/lib/axiom` is a subvolume of its own; before, it stopped before anything was written (V-455).

## 0.29.0 (2026-12-27)

### New

- **Storage:** `axiom check` warns when a disk name in `/etc/multipath.conf` matches no connected disk; the manual reads the names only after the udev rule is there (V-452).
- **Storage:** `axiom check` says when the system is on Btrfs but not as `@` (or `/home` not as `@home`), so that the snapshot functions are left out; the manual names the steps to rename (V-454).

### Changed

- **Removed:** the checks and views of mdadm arrays; a mirror is a Btrfs (V-389).
- **Backup:** with Btrfs on `/` there is one snapshot of the system per night: the one the backup reads stays as the way back (V-460).
- **Backup:** the second copy of the system on the data disk is made from the same snapshot of `/` (V-463).

### Internal

- History: a renamed disk is carried over once when the history is opened, instead of being joined each time the page is built (V-449).

## 0.28.1 (2026-12-26)

### Changed

- **Web / Storage:** new order: forecast, who uses the space, read and written, Btrfs pools, the disks, every disk by folders, databases, and last, folded, what nobody uses.
- **Web / Storage:** a replaced sector that was there 30 days ago is no headline any more.
- **Web:** peaks widen the scale of a chart by a third at most.

### Fixed

- **Monitor / Web:** a disturbance ends when it was last seen if the monitor did not look for over 30 minutes after that; a fault of 43 minutes showed as 13 hours (V-451).

## 0.28.0 (2026-12-26)

### New

- **Web / Map:** the two disks of a mirror stand in one frame named after the volume; only when something is going on do title and colour say it: balance, scrub or rebuild with percent, data on one disk only, a disk missing; while it works, data runs between them (V-441).

### Changed

- **Web:** Resources begins with the last hour on every visit, always with two charts side by side on a computer; every stacked area has a line in its own colour; the highest values are a dashed line instead of a strip and a band (V-442).
- **Web:** the power chart says the value under the pointer.
- **Web / Storage:** a disk says how it is built: 2.5″ or 3.5″, and USB where it hangs on a cable (V-448).
- **Web / Map:** no slider over the last 24 hours and no flight button.
- **Web:** "Versions" shows the link to the release notes, no longer an extract of them.

### Fixed

- **Web:** on screens from 1300 px the charts stood one below the other.
- **Web:** the line at the pointer stands where the pointer is.
- **Web:** "The last seven days" counts days, not every run started by hand, as nights.
- **Web:** after an update the long history of the page is written at once; until then it showed disks twice.

## 0.27.0 (2026-12-26)

### New

- **Web:** the cockpit in a new look, with everything where it was: one kind of card everywhere, more width and short parts side by side on wide screens (V-442).
- **Web / Map:** the 3D map anew: glass plates with their titles, soft glow, clearer connections, flight from service to service, walking with W A S D Q E and flying through; on a phone the map is as long as it needs to be and every service is named (V-441).
- **Web / Map:** a slider over the last 24 hours shows the server as it was, play shows the last night in 20 seconds (V-441).
- The cockpit can start, stop and restart a stack, run a job or the backup now and plan or cancel a restart of the server. An action needs an unlock within the last hour; proxy and login cannot be stopped there (V-325).
- **Snapshots:** with `/` on Btrfs AXIOM takes the nightly system snapshot itself (three are kept) and `axiom snapshot rollback NAME` goes back to one without turning back data; Timeshift is not used there. Without Btrfs nothing changes. (V-397)
- `axiom start NAME` and `axiom stop NAME` switch one managed stack; the monitor does not report a stopped one (V-325).
- Every backup keeps the installed program beside it (`server-backup/axiom-binary`, and on the data disk beside the second system copy): a restore needs no download (V-429).
- `axiom status` shows the age of the second system copy, and the monitor warns when it is older than three days, also when the data disk was not mounted (V-438).
- **AIO / Backup:** AXIOM can back up Nextcloud AIO itself (`AIO_OWN_BACKUP`, off): one short downtime, the archive in AIO's own layout; `axiom aio backup --own` for the trial and the test restore. Do not switch on before your own test restore (`docs/operations.md`). (V-411)
- **AIO / Backup:** with `AIO_OWN_BACKUP` on Btrfs, AIO's snapshot stays when no archive came of it, and after an unclean stop one is taken before AIO starts again; the next archive removes them, `axiom status` names them. (V-450)

### Changed

- **Web / Storage:** a shared folder of the data disk (such as `samba`) is a row of its own with the services that use it; the colours say what takes the space, a line says on which disk (V-446).
- **Web / Storage:** folders of the system disk (not `/home`, `/root`), of shared folders and the top of the backup disk have names (V-447). The new names come with the next night's measurement.
- **Web:** disks are called by what they are for ("Data disk 1 of 2"), with size and model below (V-448).
- **Storage:** the forecast fits a line over up to a year since the last cleanup and shows its range; a surge of the last 30 days counts if it ends sooner (V-445).
- **Web:** no button for the flat map, it is only the fallback; the page "Events" is part of "System" (V-443, V-444).
- **Web:** the 3D map can be turned to every angle, also seen from below, and zoomed much further in and out, towards the fingers or the pointer.
- **Web:** the live logs have a full screen and lines can be tapped and copied; with them the short list of requests beside the graphic is gone.
- **Web:** on "Security" the long lists (browsers, SSH, logins) are folded at the end; on "System" the services of the system stand last; a legend under "The last nights".
- During the backup the login service in front of the cockpit keeps running, like the proxy: the cockpit can be opened while the services are down (V-428).
- **Storage:** `storage mount` and `storage rejoin` mount through the systemd mount unit of the `/etc/fstab` entry, so that systemd and AXIOM cannot mount the same one on top of each other (V-439); taking away a second mount is gone (V-422).

### Fixed

- **Web:** the map keeps the view you chose when its size changes (on a phone: with every show of the address bar); beside it the panel scrolls instead of stretching the tile.
- **Web:** every disk stood twice on "Storage", once under its old name without the end of the serial number.
- **Web:** charts on a phone no longer break their buttons into a line of their own; the header is opaque; the end of support of a database names the year.

### Internal

- The scenarios with real programs run after every change of the program, not only weekly and before a release (V-382).

## 0.26.0 (2026-12-26)

### New
- **Web:** Storage and the map say how much of a Btrfs mirror is on both disks, how much on one only, and what is unallocated on each disk. (V-432)
- **Backup:** on a Btrfs root, after the backup, a second copy of the system goes to the Btrfs of the data disk (`btrfs send`, only the difference); `axiom restore system --copy` restores a dead system disk from it. (V-421)
- **Restore:** `axiom restore system` brings a lost server back from a live system: partitions the new system disk as recorded every night, restores system and services from Borg and writes the boot loader. For a root on Btrfs; tested in virtual machines. (V-398)

### Changed
- **Web:** Resources: the scale of percentages fits the values; "View" can set it to 100 % again. (V-436)
- **Web:** Resources: no grey band in the split view; the box at a moment names the highest value, and the processor shows its peaks in a strip below. (V-436)
- **Web:** full screen on a phone: "Close" at the top right and the ranges in an even grid. (V-437)

### Fixed
- **Backup:** on a Btrfs root a backup target `/root` no longer fails every backup: the snapshot lay read-only over Borg's own cache. A swap file in a subvolume of its own no longer keeps the system out of the backup. (V-398)

### Internal
- **Release:** the tag points to the commit the files were built from. (V-435)

## 0.25.1 (2026-12-26)

### New
- **Web:** "View" sets which page opens first, for this browser. (V-434)

### Changed
- **Web:** on a phone the pages are behind one button that shows all of them at once, and the choices of Resources stand in an even grid. (V-433)

### Fixed
- **Storage:** a `dm-multipath` mapping without its disk is no longer taken for a returned disk; after ten minutes `btrfs-rejoin` would have stopped the services and mounted again. (V-395)

## 0.25.0 (2026-12-26)

### New
- **Web:** Storage and the map say what a Btrfs mirror is doing (scrub, balance, replace with progress), the last and next scrub, what is left after a rejoin, the last dropout and data on one disk only. (V-431)

### Changed
- **Web:** the cockpit starts in the exact view; "Show it simply" switches to the simple one.
- **Web:** Resources: "1 h" has one point a minute, keeps the highest values visible and draws small containers together as "Rest". (V-430)

## 0.24.0 (2026-12-26)

### New
- **Monitor:** warns when the processor or a disk is too warm (`TEMP_CPU_WARN`, `TEMP_DISK_WARN`) and when the processor stays above 90 % for `CPU_BUSY_MINUTES`. (V-423)
- **Web:** Security shows the newest logins and failed tries at Authelia, read from its database. (V-388)
- **Web:** Storage shows every Btrfs pool: size and use on the disks, and per disk its state and the read, write and checksum errors. (V-425)
- **Web:** an unlocked browser can pause the alerts (at most 24 h), accept the disk error counters and mute one open finding; AXIOM does it within a minute, records it and says so by Matrix. (V-325)
- **Web:** System lists every systemd service with its state, failed ones first. (V-426)

### Changed
- **Web:** Resources: brighter colours, told apart also with colour blindness, and the area below every curve is filled.
- **Web:** Resources: the curves are soft, through every measured point and never beyond it.

## 0.23.0 (2026-12-26)

### New
- **Pi:** when the server runs a newer AXIOM, the Pi updates itself (the signed release, taken back if it fails the self test). From the version after this one; this update itself is still made by hand. (V-427)
- **Web:** while AXIOM holds the services down (backup, updates, reboot, `axiom stop`) the proxy answers every site but the cockpit and its login with a maintenance page (503) that says when it is expected back. The backup and `axiom stop` leave the proxy running for it. (V-415)
- **Web:** Traffic begins with "Live": the access logs of all services in one stream, or the logs of up to eight containers merged by time, with filters and a pause. (V-414)
- **Web:** Resources: a question mark on every chart explains it, and RAM shows how much there is and how much is free.
- **Web:** Resources: read and written and used space per volume (system, data, backup) as curves. (V-424)
- **Schedule:** `axiom schedule JOB once HH:MM` moves only the next run of a job, for example tonight's nightly run; `once off` takes it back. (V-420)
- **Setup:** `axiom setup` writes the udev rule for USB disks under `dm-multipath` where `/etc/multipath.conf` allows them, and `axiom check` warns while it is missing. (V-413)
- **Storage:** after a rejoin the message names the files without a checksum (`chattr +C`), which a scrub cannot verify. (V-391)

### Changed
- **Web:** In the map in space the two disks of a mirror stand side by side and are joined by a double bar.
- **Web:** Resources: RAM is the second chart; the list at the pointer is one column; disturbances are no longer drawn under the curves.
- **Backup:** the dry run shows the snapshots, and per group whether the services wait for Borg and why. (V-418)
- **Web:** Resources: easier to read: higher charts, the scale follows the values, long ranges are smoothed, per container every one is a band in colours that run through the spectrum, without a legend.

### Fixed
- **Recovery:** a recorded service that the Compose file does not define is named in an alert and dropped, instead of failing every recovery and with it every backup. (V-417)
- **Reboot:** `needrestart` without a microcode line (virtual machines) is a warning, no longer a failed nightly run. (V-419)

### Internal
- **Tests:** The failure paths of the updates run (CrowdSec, image care, endpoints, WordPress, AIO backup, health after apt), of the control of AIO and of the Pi scrub are tested. (V-407)
- **Tests:** The scenarios fetch their images from a second and third registry when one refuses. (V-412)

## 0.22.0 (2026-12-26)

### Before the update
- If USB disks lie on `dm-multipath`: add the udev rule, step 4 of "USB disks of a Btrfs mirror" in `docs/operations.md`, and restart. Without it a boot can mount the raw disks. (V-395)

### New
- **Web:** The map shows the disks of every mirror (Btrfs or mdadm) beside their volume, as two bound disks, with a missing disk or errors, and, with the second lock, what each reads and writes at this moment.
- **Web:** Resources: every chart can be shown over the whole window, also two at a time.
- **Self-update:** A new version that fails `check` or `tick --dry-run` where the old one passed is taken back by itself, with an alert. Works from the update after this one. (V-409)

### Fixed
- **Storage:** where `docker.service` requires the data mount, Docker is started after a mount that came late, such as a degraded one. (V-416)
- **Web:** Resources: "Requests" and "Slowest 5 % of answers" (ranges of 6, 12 and 24 hours) stand at the end and no longer push the other charts down.
- **Storage:** at boot `axiom storage mount` lets systemd mount first, which waits for the `dm-multipath` mappings; before, AXIOM could mount the disks below them. (V-395)
- **Setup:** A unit that does not start no longer keeps `setup --enable-timers` from enabling the others; the failed ones are named. (V-396)

### Internal
- **Tests:** Before a release also the update from the last release and the Pi's jobs on ARM; weekly faults at every program call of a backup and many random inputs; coverage by hand. (V-396, V-404 to V-407, V-410)

## 0.21.0 (2026-12-26)

### Changed
- **Web:** Resources opens on the last hour instead of 24 hours; a range chosen before stays. (V-400)
- **Web:** Resources: one control bar that stays in view, "Total / per container / per project" instead of "Curves / one area per container", comparison as a selection, CSV in the menu "…"; charts show the value beside the title, a scale and times on the axis. "1 h" and "1 h, every 5 s" are one; new ranges of 6 and 12 hours. (V-402)
- **Web:** Resources: the split by container works in every range and on processor, RAM, swap, disk, network and waiting; the values every five seconds are kept per container, about 30 MB a day more. They are served by the second lock and no longer written to `sec.json`. (V-401)
- **Web:** Resources: in the split by container or project, processor, RAM and swap have a band "Host" for what no container takes, so that the areas add up to the server; under the pointer the largest programs outside the containers. (V-403)

## 0.20.0 (2026-12-26)

### Before the update
- After the update run `sudo axiom setup --enable-timers` once: the units of the second lock and the feed change. (V-384)

### New
- **Web:** Traffic: hours of the last day with far more requests, failures or sent bytes from outside than usual at that time of day. (V-388)
- **Web:** Open updates of watched software show the first words of the release notes, on the System page and on the page of the service. (V-388)
- **Web:** Databases and service pages say when the support of a database version ends, and point it out half a year before. (V-388)
- **Web:** Live logs of every container on the page of its service, read only and behind the second lock; nothing is kept. (V-384)
- **Storage:** USB disks of a Btrfs mirror can lie on `dm-multipath`: a dropout then needs no unmount and no stop of the services; `BTRFS_REJOIN` only scrubs after a longer one, and the monitor sees a mapping without a disk and a USB disk used directly. Setup: "USB disks of a Btrfs mirror" in `docs/operations.md`. (V-395)
- **Web:** Resources: ranges of 1, 10 and 30 minutes, 3 and 6 months, and single months or years; with one area per container every container stands at the chart with its value and share. (V-384)
- **Web:** World map: a click on a country shows its requests, attack attempts and failures, which services, when, and what was tried most often. (V-388)

### Changed
- **Web:** Processor of services and containers is shown as a share of the whole processor, not of one core; memory is written KB, MB, GB (still 1024). (V-384)

### Fixed
- **Web:** Power showed about 0.1 W on boards whose counter for the whole platform is not wired; it is used only if it says at least as much as the processor. (V-344)
- **Storage:** A disk that appears after a `degraded` mount was taken for whole, although Btrfs does not write to it; the rejoin never came. (V-379)
- **Storage:** The scrub after a rejoin reported "FOUND ERRORS" because of the old super block of the returned disk, although everything was repaired, and ran a second time. (V-379)
- **Storage:** The scrub after a rejoin skipped files written in the last seconds before the disk was back; they stayed on one disk while AXIOM reported "whole again". Everything is committed first now. (V-379)
- **Storage:** At boot systemd and `axiom storage mount` could mount the same Btrfs twice, one on the other; the scrub and the rejoin then failed. (V-379)
- **Storage / Monitor:** `system` chunks without a mirror are seen and mirrored, too. (V-378, V-379)

### Internal
- **Tests:** `scripts/disk-tests.py` and the workflow `disk tests`: pulled USB disks, power cuts and missing disks in a virtual machine with a real Debian; by hand for hours with random times. (V-395)

## 0.19.1 (2026-12-26)

### Before the update
- After the update run `sudo axiom setup --enable-timers` once more.

### Fixed
- **Storage:** On a server `storage mount`, `storage scrub` and `storage rejoin` were refused as commands of the Pi: `axiom-mount.service` failed, `axiom setup --enable-timers` stopped there, and the jobs `storage-scrub` and `storage-rejoin` would not have run. (V-378, V-379)

## 0.19.0 (2026-12-25)

### Before the update
- After the update run `sudo axiom setup --enable-timers` once: it installs `axiom-mount.service` and lets the feed write its values every five seconds. (V-379, V-384)
- A Btrfs mirror that is to come up with a disk missing needs `nofail` in its fstab line. (V-379)
- Behind a proxy with an access log also skip `/res-long.json` and `/sec.json`. (V-384)

### New
- **Monitor:** Every Btrfs is found by itself and watched: a device that dropped out or came back under another name, rising error counters, chunks that are no longer mirrored. `BTRFS_MOUNTS` names the mount points instead, or `off`. (V-378)
- **Storage:** `storage scrub` checks every Btrfs, also on a server, monthly. (V-378)
- **Backup:** Data on Btrfs is saved from a read-only snapshot: the services stop only until it exists. A root on `@` also gets the archive `system-disk`. Elsewhere nothing changes; `BACKUP_SNAPSHOT = false` turns it off. (V-096)
- **Timeshift:** A system on the Btrfs subvolume `@` is snapshotted in Btrfs mode, with `@home`; `TIMESHIFT_MODE = "rsync"` keeps the old way. `timeshift status` names folders that a rollback would reset (`/var/lib/docker`, `/var/lib/axiom`, `/var/log`). (V-383)
- **Storage:** With `BTRFS_REJOIN = true` a Btrfs device that is back under another name is taken up by itself: services stop, mount again, start, balance, scrub; `storage rejoin --dry-run` shows the plan. (V-379)
- **Web:** A name in Services opens a page for that service: curves of the last day, use, domains and login, what fails with it, backup, disturbances, and per container mounts, networks and rights. (V-384)
- **Web:** Events is one line of time of disturbances, updates, runs and changes by hand, with filters; the overview sums up the last seven days. (V-388)
- **Monitor:** Warns when memory or swap, already four fifths used, keeps filling and would be used up within six hours. (V-384)
- **Web:** A value every five seconds is kept for about a day in `/var/lib/axiom/seconds`, so that it survives a crash; Resources shows the last hour in ten seconds. (V-384)
- **Web:** Resources also shows the network per container and the largest programs (names only), zooms, and saves what it shows as CSV; disks show how many of their files are used. (V-384)
- **Backup:** Also while the system disk is ext4 the services stand only shortly: what lies on it is brought into a kept copy (`.axiom-stage` on the backup disk, only what changed), and Borg reads that copy and the Btrfs snapshots at the original paths, one archive per service. (V-096)
- **Storage:** A Btrfs mirror with a disk missing no longer keeps the services down: mounting is tried for two minutes, then with `-o degraded`, both in `storage rejoin` and at boot (new unit `axiom-mount.service` before Docker, `axiom storage mount`). The fstab entry needs `nofail`. Run `axiom setup --enable-timers` once. (V-379)
- **Web:** Resources shows the time spent waiting for processor, RAM and disks (`/proc/pressure`, per container from its cgroup), the time of the slowest disk, disturbances, updates and restarts on every curve, the day or week before as a dashed line, and keeps range, moment and container in the address. (V-384)
- **Web:** The cockpit is ordered in nine sections: Overview, Resources, Services (new list with state, restarts and open updates), Traffic, Storage, Backup, Events (disturbances, updates, journal, changes by hand), Security, System. The pulse strip, "All values", "One day", "The server over months" and "RAM" are gone; their curves and the work of the night are in Resources. Old links still lead to the right section. (V-388)
- **Web:** A page "Resources": curves of the whole server over one hour to all days with one cursor, and what containers or projects take of processor, RAM, swap and disk, optionally one area per container. The containers are read from their cgroups; `docker stats` is not started any more. Every temperature sensor and fan is measured. (V-384, first stage)
- **Web:** The playback of nights is gone. The map shows the present: stopped services are grey (all of them while the machine restarts), and during a backup or the Pi's fetch points run to the disks that receive it. (V-385)
- **Web:** The cockpit is English by default, also in a German browser; German stays as a switch. (V-387)
- **Web:** A passkey may also use RS256, for computers that offer nothing else. (V-331)

### Changed
- **Monitor:** The error counters of the backup disk of a Pi are checked at every run by the general Btrfs check (`btrfs:<mount>:errors` instead of `pi:btrfs`), no longer once a day. (V-378)

### Internal
- **Tests:** The scenarios with real programs expect the services to run while Borg reads the copy, and check the stop for the whole backup with `BACKUP_SNAPSHOT = false`. (V-096)
- **Tests:** `make check` fails when the scenarios with real programs expect a state file that no longer exists. (V-377)

## 0.18.1 (2026-12-25)

### New
- **Web:** The menu "View" links the source code, with the running version. (V-381)

### Fixed
- **Self-update:** Installed from a downloaded file, the message names the version that was replaced instead of the new one twice. (V-386)

### Internal
- **Tests:** Names cut off with `…` in recordings must be on a list of harmless ones. (V-380)

## 0.18.0 (2026-12-25)

### New
- **Versions:** An example for Headscale (`versions.d/headscale.toml`), reports every new minor version.

### Changed
- **Licence:** AGPL-3.0-or-later instead of GPL-3.0-or-later; versions up to 0.17.0 keep theirs. (V-292)
- **Self-update:** Releases are signed with a new key. **Once by hand:** 0.17.0 and older only know the old key and refuse the next release; install it on every machine as in the first installation, or with `sudo axiom self-update --build`. (V-292)

## 0.17.0 (2026-12-24)

### Before the update
- With `ports` set in `[web]`, complete the list first: every other port the Pi finds open is an alert now. (V-357)

### New
- **CLI:** `axiom restart aio|services|all|NAME` stops, applies the Compose files again and starts, in one command under one lock; for AIO also the file of the master container. The files are checked before anything stops. (V-369)
- **Monitor:** An alert when a container starts by itself again and again (three times within an hour) or runs out of memory. The count of the starts needs the cockpit. (V-358)
- **Monitor:** With `web.ports` set, an alert for every other port the Pi finds open, and when its look is older than three days. (V-357)
- **Web:** How much each database is asked, per second and as points on the map and in the film; no single queries, no texts. (V-366)
- **Web:** Any night of the last 14 days can be played on the map. (V-368)
- **Web:** The page "Storage" names volumes and images nobody uses, with size and the command that removes them, from the next measurement at night on. (V-356)

### Changed
- **Monitor:** A service that was just added to the backup is no alert until a backup that began afterwards has left it out; until then `axiom monitor status` says that it waits. (V-370)
- **Web:** Requests of the server itself have an origin of their own on the map and no longer count as "At home". (V-367)
- **CLI:** `axiom stop services|all` waits up to 300 seconds for the containers, like the backup, instead of 10. (V-375)

### Internal
- **CI:** Only the last job of a release may write; actions and the compiler of the release are pinned, Dependabot proposes newer ones once a month. (V-371)
- **CI:** The scripts of the cockpit are checked, and every page is opened in a real browser with invented data. (V-372)
- **CI:** A release is signed only if the scenarios with real programs passed for the same program; otherwise they run first. (V-373)
- **CI:** A release can run on an own machine (input `runner`), the signature too; the scenarios stay at GitHub. (V-376)
- **Tests:** The scenarios no longer look for the file with single log errors that 0.10.3 removed. (V-319)

## 0.16.0 (2026-12-24)

### Before the update
- Update the server first, then the Pi. Whoever changed the interval of `storage-pull` by hand gets the new default with `sudo axiom schedule storage-pull default` on the Pi. (V-360)

### New
- **Web:** The page "Traffic" is live: numbers, bands, tables and the world map follow every request; the points in the bands are real requests. (V-363)
- **Web:** The flat map shows every request too, as a point on the lines; without motion the line lights up instead. (V-364)
- **Web:** "Play the night" goes on until the Pi has its copy, on the flat map too. Services that are stopped sink and rise again, the text names what is stopped and what is being saved, and short moments get more time. Stops are known from the first night with 0.15.0 on. (V-365)
- **Web:** The panel of the second copy shows when the Pi was last heard of. (V-360)
- **Web:** The access logs that Caddy rotated away before the cockpit began are read once, one file a minute, so the history and the search begin up to 89 days earlier. What was an address at home then may count as outside. (V-351)

### Changed
- **Pi:** `storage-pull` asks every 5 minutes instead of 15, with one connection instead of two. An alert comes once the pulls fail for half an hour instead of after the third failure; short drops on different days no longer add up. (V-360)
- **Nightly report:** Waits 10 instead of 20 minutes for the Pi to begin. (V-360)
- **Web:** `axiom web update` and `axiom web space` say at a terminal what they did: done, switched off, or already running. (V-361)
- **Web:** The view of the space names only the main folder of every service, nothing below it, because names of users and albums stand there. Names that 0.15.0 kept are removed with the first run after the update; sizes and growth stay. (V-359)

### Docs
- The examples of `axiom schedule` have the `sudo` they need. (V-362)

## 0.15.0 (2026-12-23)

### Before the update
- Server with the web cockpit: optionally `ports = [22, 80, 443]` in `[web]` of `config.toml`, the TCP ports that shall be open from outside. The Pi needs 0.15.0 too, otherwise the open ports are missing. (V-346)

### New
- **Web:** Every service with its copies: original, backup, second copy with the age of each, size, what the last night added, change to the night before, how long it was away, and how long reading everything back would take. Sizes and times begin with the first night after the update. (V-345)
- **Web:** The film of the night shows which services are away. (V-345)
- **Web:** Databases (PostgreSQL, MariaDB, MySQL, Redis, Valkey): size of each over time with its ten largest tables, once a day; connections and their limit every 15 minutes. Asked inside the container with the access it has there; no password leaves it. (V-342)
- **Web:** Who uses the space: per service folders, volumes, data disk, database, image and what the containers wrote, with growth per month; after a jump the folder that grew. Every disk as areas to click into. Measured at 05:30 by the new job `web-space` (`axiom web space`). (V-341)
- **Web:** Read and written per disk with the services behind it, 24 hours and 30 days; state of the RAID and the SMART values over time. (V-341)
- **Web:** Server: containers that started again by themselves or ran out of memory, with their numbers in 24 hours, 7 and 30 days; the last system start step by step and per service; open packages with the ones for security; power of the processor in watts and kWh. (V-344)
- **History:** Events `svc` (a project was stopped, is back) and `arc` (one archive with its sizes). (V-345)
- **Web:** A page about security: decisions of CrowdSec, logins and refused tries over SSH, open ports, unlocked browsers, and who changed something by hand or in the second lock. (V-346)
- **Web:** Every unlocked browser can be locked on its own, from any other. (V-346)
- **Pi:** Once a day, when there is nothing to fetch, `storage pull` tries which ports of the server are open from there and tells the server. (V-346)
- **Notifications:** With the web cockpit on (`host` in `[web]`), every message ends with the link to its place there; after unlocking the browser goes on to it. (V-347)
- **Web:** A page about disturbances: a calendar of half a year, every cause with its consequences and duration, recorded from this version on; and the updates of 90 days with what failed within 24 hours after them. (V-347)

### Changed
- **Monitoring:** One message with the cause instead of many: what needs a failed service (`needs` in `services.toml`), every web address when the reverse proxy is down, and what lies on a missing mount stand below it. What still fails 15 minutes after its cause is over gets a message of its own. (V-347)
- **History:** `web enroll`, `health accept`, `monitor hold`, `monitor release` and `self-update` by hand are recorded as commands too. (V-346)

## 0.14.0 (2026-12-23)

### Before the update
- Server with the web cockpit: afterwards `sudo axiom setup --enable-timers`; it adds the service `axiom-feed`. The Caddyfile stays as it is. (V-343)

### New
- **Web:** Live: new requests after a second, on the map and in the list. The service `axiom-feed` writes them, the second lock passes them on to unlocked browsers. Without it the page works as before, once a minute. (V-343)
- **Web:** Search over all requests ever kept, by words or fields (`status:502 service:nextcloud`), with a period. (V-343)
- **Web:** During a larger run (night, backup, updates, restore, check) the first page shows that run: steps with their usual times, what the job says line by line, rate of Borg, estimated end, services away, on the map too; afterwards a summary. (V-354)
- **Web:** The fetch by the Pi with amount, rate and estimated end. (V-354)
- **Web:** A page about AXIOM itself: the next 24 hours of the schedule, last and usual time and output of every job, locks and who waits, messages sent and held back, ticks, versions, size of its own files. (V-354)
- **Web:** The map is a scene in space: zones as plates, services as pillars, every point on an arc a real request in the colour of its answer. Turn, zoom, move, full screen; coming near a service shows its containers. The flat map stays for weak devices and on request. (V-340)
- **Web:** The last night as a film over the map. (V-340)
- **Web:** World map of the requests. The country of an address comes from the lists of the address registries, fetched as a whole once a month (57 MB, kept as 4 MB in `web-countries.bin`); `[web] countries = false` switches it off. (V-340)
- **Web:** Who talks to the outside: connections that begin on the server, by service, kind (mail, DNS, web, federation) and country. (V-340)
- **Web:** Requests, processor and temperature of the last hour as a moving picture at the top. (V-340)

### Changed
- **Web:** Addresses of strangers are shortened to their network after 90 days (`203.0.113.0`, IPv6 `2001:db8::`); country and provider can still be found from it. Own devices keep theirs. (V-350)

## 0.13.0 (2026-12-23)

### New
- **Web:** Days older than ten are packed in `web.db`: requests without any loss, measurements every minute as before, rounded to 0.05 %. A day takes about 0.1 to 0.3 MB instead of about 5. A day only leaves the rows after its packed form was read back and compared. (V-352)
- **Web:** The map draws the login between the proxy and exactly the services it stands before, with the containers it guards; read every ten minutes from the configuration of Caddy (`caddy adapt` in its container). (V-353)

## 0.12.0 (2026-12-23)

### New
- **Web:** Nothing is deleted any more: requests, sums and measurements stay for good. Every day since the beginning is on the page, for all or one service, and the server over months. (V-336)
- **Backup:** Before the services stop, `history.db` and `web.db` get a consistent copy (`*.db.copy`) for the backup; so far Borg read the files while they were in use. (V-336)
- **Web:** Comparison with the same hours of yesterday and last week, failed requests grouped by path, the slowest paths, traffic of the server itself can be left out, RAM by use, time of every nightly step over the nights. (V-337)
- **Web:** Pages instead of one long page (`#traffic`, `#storage` …; `#live/NAME` opens a service), a light design, a simple and an exact way to show things, download of the raw data, installable as an app. (V-338)

## 0.11.1 (2026-12-23)

### Before the update
- Server with the web cockpit: afterwards `sudo axiom setup --enable-timers`; it removes `axiom-web.timer`. (V-332)

### New
- **Web:** Single passkeys can be deleted on `/gate/`; browsers opened with them are locked. (V-333)
- **Web:** `[web] home` names addresses, networks or files that also count as home, such as the own changing IPv4 address. (V-334)

### Changed
- **Schedule:** The web cockpit is the job `web` (`every 1m`) of `axiom schedule` instead of a systemd timer: pause, state and the alert for failures work as for every job. (V-332)
- **Web:** The map is divided into zones (Internet, entrance, login, services, databases, disks, off-site). Databases a project brings itself have a node of their own, storage follows from the mounts of the containers. (V-335)
- **Web:** New versions are only in the list of versions, not among the open findings. (V-335)

### Fixed
- **Web:** Devices at home with a public IPv6 address counted as visitors from outside, and containers that call a service by its public name as home. The networks of the interfaces decide now; the kept requests are read anew once. (V-334)
- **Web:** Requests the client cancelled (status 0 or 499) counted as failed. (V-334)
- **Web:** The forecast of the disks drew a line through every cleanup ("+40 points a month"). It is now the same calculation that raises the storage alert. (V-335)

## 0.11.0 (2026-12-23)

### New
- **Web:** Web cockpit, off by default (`[web] enabled = true`): a live map of all Compose projects and their connections, nights to replay, storage with forecast, jobs, versions and open findings. `axiom-web.timer` writes page and data once a minute to `/var/lib/axiom/web`, the reverse proxy serves them; AXIOM opens no port. (V-324)
- **Web:** The access logs of Caddy are read continuously, also over a rotation: who came, what the answer was, which service gave it, answer times, attackers. Queries and secret-looking parts of paths are never stored; single requests are kept for 2 days, sums without addresses for 35. (V-326)
- **Web:** Processor, memory, network, temperatures and use per project every minute, with the usual range of the last week, one day on one axis with traffic and nightly steps, and conclusions from it. (V-327)
- **Web:** A second lock before the cockpit: a code or a passkey per browser, valid for 7 days (`unlock_days`), checked by a service of its own without rights and network (`axiom-gate`). `axiom web enroll` makes the secret, `--new` locks every browser. (V-328)
- **Web:** The cockpit in English and German, by the language of the browser, with a switch. Texts that come from AXIOM itself (findings, history) stay English. (V-329)

## 0.10.5 (2026-12-23)

### New
- **Versions:** New source `image` for the running version: the digest of the running image is compared with that of the newest version in the registry. The lk-jwt example uses it, because that image names its version nowhere; `axiom config sync` updates the file if it was not changed. (V-322)
- **Versions:** `axiom monitor status` lists under `unreadable-versions` what runs in a version that could not be read for three days; until now only the `?` in `axiom versions` said so. (V-323)

## 0.10.4 (2026-12-23)

### Changed
- **Versions:** A new version of a watched program is no problem any more: `axiom monitor status` lists it under `new-versions` without the words of the release notes, the message is called "Versions: ..." and an installed update needs no all-clear. (V-320)

### Fixed
- **Versions:** After an update of AXIOM the newest versions are fetched again; until now a wrong one read by the old version ("Element Web: 2 is out") stayed for up to a day and the menu of a page as release notes until the next release. (V-321)

## 0.10.3 (2026-12-23)

### Before the update
- Server: `sudo rm -f /var/lib/axiom/log-errors`. (V-319)

### New
- **Messages:** A `config.toml` or `secrets.toml` that stays invalid for 30 minutes is reported, through the last valid message channel, with an all-clear afterwards. The channel with its token is kept in `/var/lib/axiom/last-channel` (0600). (V-317)

### Changed
- **Schedule:** A job that met an invalid configuration is started again once the file is valid, within its catch-up window; a run lost that way is reported. (V-316)
- **Monitor:** The failure of a planned job stays open until its next run instead of being forgotten after seven days (the scrub runs monthly). (V-316)
- **Nightly report:** "Still open" no longer names the findings of the version watcher; they stay in their own room. (V-318)
- **Nightly report:** Single log errors are no longer listed; only repeated or fatal ones are reported, by the monitor. `axiom monitor log-sample` shows the rest. (V-319)

## 0.10.2 (2026-12-23)

### Before the update
- Pi: switch off Debian's own apt updater: `sudo systemctl disable --now unattended-upgrades.service apt-daily-upgrade.timer`. (V-313)

### New
- **Checks:** `axiom check` warns if `unattended-upgrades.service` or `apt-daily-upgrade.timer` is enabled next to `storage-apt`. (V-313)

### Changed
- **Schedule:** A scheduled nightly run, pull, scrub or apt run of the Pi that finds another run at work ends quietly, without job result and alert; started by hand it ends with exit code 75 instead of 3 or 1. A lock that cannot be used at all is now reported instead of counting as "busy". (V-310)
- **Schedule:** A job that met an invalid `config.toml` is no failed job once the file is valid again. (V-315)
- **Monitor:** The finding of a failed job names the reason. (V-312)
- **Monitor:** A check that no longer exists is closed at the next full run, without a message, instead of staying open for up to seven days. (V-314)

### Fixed
- **Monitor:** A Pi without Docker no longer reports `service docker`. (V-311)

## 0.10.1 (2026-12-22)

### Before the update
- Coming from 0.9.1: the steps of 0.10.0 below apply.
- **DynDNS** is no longer part of AXIOM: have a script or a tool such as `ddclient` ready before the update, otherwise the address is no longer renewed. Then delete `[[dyndns]]`, `DYNDNS_UPDATE_URL`, `DYNDNS_ROUTER`, `CADDY_EXTRA_CONF`, `LIVEKIT_ENV_FILE` and `LIVEKIT_COMPOSE_FILE` from `config.toml`, `[dyndns]` from `secrets.toml` and `/var/lib/axiom/dyndns-state` and `dyndns-quick`. (V-308)
- **GitHub mirror** is no longer part of AXIOM: to keep it, use a script of your own (`git clone --mirror` per repository) **and enter its folder as a backup target or in a service**; AXIOM no longer adds it by itself. Then delete `GITHUB_MIRROR_DIR`, `GITHUB_MIRROR_MOUNT` and `GITHUB_TOKEN_FILE` from `config.toml` and `/var/lib/axiom/github-mirror-state`. (V-307)
- Server: `sudo rm -f /var/lib/axiom/tool-versions /var/lib/axiom/tool-changes.log`. (V-309)

### Changed
- **Schedule:** `axiom schedule` lists scripts in one block per folder below a line with its path. (V-304)
- **DynDNS:** `axiom dyndns`, its job and its settings are gone. (V-308)
- **GitHub mirror:** `axiom github-mirror`, its job and its settings are gone. (V-307)
- **Tools:** The quarterly job `tools-check` and `axiom versions tools` are gone, with the check `tools:review` of the monitor. That smartd runs is checked with `[monitor] services = ["smartmontools"]`. (V-309)

### Fixed
- **Checks:** `axiom check` names an unknown setting once instead of twice.

## 0.10.0 (2026-12-22)

### Before the update
- Own scripts: every script needs its `# axiom:` line first, 0.9.1 ignores it (`docs/configuration.md`, Own scripts). `[[job]]` tables are no longer read; after the update delete them from `config.toml`. (V-304)
- Server: `sudo rm -f /var/lib/axiom/previews-state`. (V-306)

### New
- **Nextcloud AIO:** `AIO_ENABLED = false` for a server without Nextcloud AIO; without the setting everything stays as it is. `axiom check` warns if switch and machine do not fit together. Update the Pi before switching it off. (V-298)
- **Messages:** Matrix is no longer required. One of Matrix, mail (`EMAIL_ADDRESS`) and ntfy (`NTFY_URL`) is enough; without Matrix ntfy also carries info messages. With Matrix the delivery stays as it is. (V-302)
- **Disks:** The mount points are settings: `BACKUP_MOUNT` and `DATA_MOUNT` (`"off"` without a data disk). Without them `/mnt/data-backup` and `/mnt/data-raid` as before. (V-303)
- **DynDNS:** `DYNDNS_UPDATE_URL` for another provider with the dyndns2 protocol and `DYNDNS_ROUTER` for another router (or `"off"`); without them INWX and `fritz.box` as before. Messages say "the DynDNS provider" instead of "INWX". (V-297)

### Changed
- **Schedule:** Your own scripts are found instead of entered: every `*.sh` and `*.py` in the folders of `[scripts]` (default `/opt/scripts`) is in `axiom schedule`, below the jobs of AXIOM. A line `# axiom: time=mon 05:00 timeout=2h` in the script sets its defaults and plans it; changes stay in `schedule.conf`. `.axiomignore` hides files. `[[job]]` and `axiom job` are gone. The monitor reports scripts with a bad header or that are gone (`script:NAME`). (V-304)
- **Configuration:** An error in a TOML file names the line, and a key that is there twice its name and both lines; never a value. (V-295)

### Fixed
- **Schedule:** A line in `schedule.conf` for a job that does not exist no longer switches the whole file off, and a change no longer drops the lines of own jobs that cannot be read at the moment. (V-304)
- **Checks:** `axiom check` no longer warns about `upstream-*`, a file of AXIOM's own, and for leftovers of removed features it names the command that deletes them. (V-294)

### Docs
- **README and configuration:** an example of the nightly message, the smallest configuration to copy, and the note that there is no support. (V-302)
- **All documents** are in English and no longer describe one particular installation; `DECISIONS.md` contains only the decisions in force. (V-296)
- **File names:** `docs/betrieb.md` is now `docs/operations.md`, `docs/konfiguration.md` is now `docs/configuration.md`. (V-300)

### Internal
- **Commands:** The old command names of 0.8 and the leftovers of the jobs that became scripts are removed. (V-306)
- **CI:** `check` also runs for pull requests, such as Dependabot's security updates. (V-301)
- **CI:** The workflow `secrets` runs `gitleaks` over the whole history at every push. (V-291)
- **Tests:** "real tests" run a killed backup, the recovery and the offsite pull once with `AIO_ENABLED = false`. (V-299)

## 0.9.1 (2026-12-22)

### Before the update
- Server: enter the `[[dyndns]]` entries in `config.toml` and the table `[dyndns]` in `secrets.toml`; the keys `USER_*`, `HOSTNAME_*` and `PASSWORD_*` of the two hosts are gone (V-290).
- Pi: enter `OFFSITE_TARGET` and `OFFSITE_PORT` in `config.toml`, they no longer have a personal default (V-290).

### Changed
- **Configuration:** DynDNS hosts are a list; `OFFSITE_TARGET` is mandatory on the Pi, `OFFSITE_PORT` is 22 if not given. (V-290)
- **Licence:** GPL-3.0-or-later. (V-292)
- **Monitor:** The log check no longer reports warnings. `FATAL`, `CRITICAL` and an error that comes five times a day report at once; a single error is in the nightly report. The two-minute rule after a start (V-287) is gone. (V-288)

### Fixed
- **Monitor:** Equal errors with changing memory addresses or queries count as the same kind. (V-288)

## 0.9.0 (2026-12-22)

### Before the update
- Before: `grep -n '^database' /etc/axiom/config.toml` must find nothing. Have `/opt/scripts` and the `[[job]]` tables for `previews` and `signups` ready (V-268).
- After: `sudo axiom config sync`, enter the `[[job]]` tables, `sudo axiom check`. Commands have new names (V-255).

### New
- **Checks:** Weekly (every night while a finding is open) AXIOM searches the Nextcloud data directory for files that do not belong to `www-data` and reports their number, the topmost paths and the `chown` command. It changes nothing. (V-264)
- **Backup:** After the backup and `boot recover` AXIOM checks once, as after an update, whether the containers stay up, and reports those in a crash loop or `unhealthy`. (V-276)
- **Monitor:** The monitor also checks everything in `[healthcheck] urls` (reachable, status below 400 as in the updates, certificate). `[[monitor.http]]` is only needed for other codes or patterns. (V-273)
- **GitHub mirror:** Overwritten or deleted branches and tags stay in the mirror under `refs/axiom/previous/<time>/…` and are reported; branches deleted after a merge are not. (V-265)
- **Nightly run:** Shorter nightly report: the lines "Copies: Timeshift <time>" and "Also: Nextcloud AIO backup completed" are gone. Errors of Timeshift and AIO still have lines of their own.
- **Monitor:** Dead man's switch: with `HEARTBEAT_URL` every monitor run calls an address at a service outside (e.g. healthchecks.io), which reports when the calls stop. This also reveals a server without power or network. Without the setting nothing happens. Instructions in `docs/operations.md`. (V-028)

### Changed
- **Updates:** The old image of an update stays as a way back for 14 days, then it is deleted. (V-284)
- **Schedule:** Your own jobs: `[[job]]` in `config.toml` and `/opt/scripts/NAME.sh`, `axiom job list|run`, `axiom notify send`. `previews`, `signups` and `signups-rebuild` are no longer parts of AXIOM but scripts; `axiom previews …`, `axiom signups …`, `SIGNUPS_COMPOSE_FILE` and `SIGNUPS_NOTIFY_DIR` are gone. **After the update** set up `/opt/scripts` and enter the `[[job]]` tables, otherwise these jobs do not run. (V-268)
- **Monitor:** The rules per check (`[[monitor.check]]`) were removed. If the key is still in `config.toml`, AXIOM reports it as unknown. (V-269)
- **Commands:** Commands ordered by subject, the same on server and Pi: `borg check` → `backup check`; `backup aio` → `aio status`/`aio backup`; `aio start|stop` → `start|stop aio`; `storage accept` → `health accept`; `config validate`, `lists validate` → `check --config`; `tools`, `upgrade-notes` → `versions tools|notes`; `state show` → `status --state`; `apt run` → `updates run --only system` (on the Pi also short `updates run`); `updates rollback` → `updates history`. For one version the old names only say the new name and do nothing. (V-255)
- **Versions:** One version watcher instead of two: the hints about jumps in the night come from `/etc/axiom/versions.d`; `[[monitor.version]]` and the state `versions` are gone (if the section is still in `config.toml`, `axiom check --config` reports it as unknown). New examples: `authelia.toml`, `mas.toml`, `lk-jwt.toml`. **After the update run `sudo axiom config sync` once** on the server, otherwise their hints are missing. The first night only remembers the state. (V-262)
- **Configuration:** The one-time migrations from the Bash version are removed: `config migrate`, `history import`, the `*.list` and `monitor.list` formats, the key `database` and the search for old cron lines. Whoever needs them uses 0.7.0. **Check before the update:** `grep -n '^database' /etc/axiom/config.toml` must find nothing; otherwise first run `axiom config sync` with the old version. (V-253)

### Fixed
- **Offsite:** The Pi tells the server its version at every start, not only when pulling; the nightly report no longer names an outdated version. (V-286)
- **Monitor:** Error lines from the first two minutes after a container start are no finding. (V-287)
- **Versions:** The excerpt behind a new version starts with the text of the notes instead of the menu of the web page. (V-283)
- **Updates:** A container with a new image that Docker has already restarted three times counts as broken and goes back, even if it is running at the moment. (V-282)
- **Monitor:** The upstream comparison never compared anything: GitHub redirects the release file to an address without a version number. The number is no longer needed.
- **Versions:** Tags of sub-projects (`module/banner/v2.2.0`) no longer count as a new version of the program without a `pattern` ("Element Web: 2 is out").
- **Status:** Times are never in the future; a DynDNS check that ran during `axiom status` counts as just now instead of a failure since the last full run. (V-266)
- **Commands:** Three messages named commands that do not exist (any more) (`updates rollback`, `storage check`, `updates --dry-run`). A test now checks every command named in a message against the help. (V-255)
- **Monitor:** `monitor log-sample` read nothing when given days (also the default `7d`), because Docker knows no days; Docker's error message is now shown.
- **Updates:** A crashing new image no longer counts as healthy only because `docker ps` shows it as running right after the start; without a health check a container counts only from 10 s of run time. (V-274)
- **Offsite:** After a killed session the export mount left behind is really released. The permission check before it saw the repository directory through the mount and refused every further pull. (V-274)
- **Backup:** Remains of aborted archives (`….checkpoint`) of AXIOM's own series, older than a day, are deleted after a successful run. Borg hides them, retention never saw them. AIO's archives stay untouched, AIO cleans up itself. Checked with Borg 1.4 on a real repository. (V-247)
- **Commands:** `updates run --dry-run` shows only the chosen stages with `--only` and `--skip`; retention, mounts and waiting times in the plan come from the settings and constants of the run. (V-256)
- **Commands:** `start` and `stop` refuse while the nightly run is active. `stop` does not shorten a longer pause of the monitor, `start` ends only the pause of `stop`. (V-257)
- **Restore:** `restore files ARCHIVE TEXT` searches in Borg instead of loading the whole list; the search therefore works in large archives too. (V-258)
- **Checks:** A very long kernel log no longer blocks the evaluation: at most three days back, and if it is too long, beginning and end are checked and the gap is reported (`kernel:truncated`). (V-261)
- **Offsite:** The manifest names the session limit of the server; the Pi allows an age up to this limit plus 1 h (at least 12 h as before). (V-248)

### Docs
- **Operation:** Instructions, architecture and comments brought in line with the code, finished migration instructions removed, changelog before 0.6 shortened to one line per version. (V-259)
- **Operation:** Instructions for the total loss of the server in `docs/operations.md`. `axiom check` reminds until `RECOVERY_KIT_CHECKED` confirms with a date that passphrase and accounts are kept outside the server, and yearly after that. (V-240)

### Internal
- **Tests:** "real tests" also check the offsite pull from the side of the Pi (Btrfs, `sshd`, abort in the middle) and the questions to real programs and services (`log-sample 7d`, upstream comparison, version sources, kernel log). (V-278, V-281)
- **CI:** `check` and the check in the release ran out of disk space on the runner (`target` cache carried along). Cache without `restore-keys`, without debug information.
- **CI:** The GitHub Actions raised to the current versions (Node 24). (V-277)
- **Tests:** Scenarios with real Docker, Borg, rsync and real mounts as the GitHub workflow "real tests" (weekly and by hand). (V-274)
- **Code:** Duplicated parts exist once: reader for `key=value` files (`kv`), construction of `job::Env`, SSH arguments of the Pi, `is_snapshot_name`, duration format; the loops over the one repository are gone. Visible: nightly message and progress write durations like the rest (`1 h 2 min`, `1 min 40 s`). (V-254)
- **Code:** Dead code removed (logic for units of other roles, unused Pi functions, the setting type `uuid`); `disk-check` exists only with `--boot`, and a start report that failed unattended alerts again. (V-252)
- **Release:** Releases are made only by the GitHub workflow (`--publish` is gone), and it runs `make check`. (V-249)
- **Tests:** Mutation testing removed (workflow, `reports/`, `make mutants`). (V-250)

## 0.8.1 (2026-12-22)

### Fixed
- **Monitor:** A dying backup disk on the Pi is reported. `smartctl` then ends with status 8, and AXIOM discarded the output including "FAILED". Server and Pi now read the status with the same function. New is `pi:smart-read`: SMART has not been readable for a day. (V-238)
- **Monitor:** Undelivered messages no longer multiply. When all channels failed, every monitor run doubled the files in `undelivered/`; after about an hour the monitor hit its time limit before it had saved its state. Resending now runs last, ends at the first failure and sends equal messages once. (V-239)
- **Messages:** If Matrix fails, an alert goes to mail and ntfy (if set up) instead of only mail. A job counts as reported only if the message arrived. On the Pi the reminder of the monitor names the alerts held back. (V-242)
- **Monitor:** If Docker is off, containers, stacks, endpoints and logs really stand under this one cause; the list contained keys that no check produces. (V-245)
- **Commands:** `--debug` no longer changes which command runs (`axiom --debug storage pull` checked the disk instead of pulling). (V-246)
- **Updates:** A broken new image goes back even if the preflight check is red. Until now the run ended at the hanging container before the rollback had its turn, and the next night pulled the same image again. Now the images already started are judged first; after that the apt updates go on, and the run still counts as failed. If the update stage did not run at all, the next `updates pull` puts broken images back. (V-237)
- **Updates:** No new image without a way back: a vanished container no longer costs the way back of all others, and a project whose running image cannot be kept is not pulled in that night (it is in the nightly report). (V-241)
- **Offsite:** An export mount left behind by a killed session is released under the session lock instead of refusing every further pull. (V-243)
- **Recovery:** If the boot recovery stops because Docker or a mount is missing, the run marker stays and the next check tries again. (V-244)
- **Configuration:** `config validate` and `check` name numbers outside their range; until now that showed only at night during the run. All ranges are in the schema. The monitor goes on with the default as before. (V-260)

## 0.8.0 (2026-12-22)

### New
- **Restore:** `axiom restore mount --all` names the day directories in readable form: `2026-08-31` instead of `20260831`. Both forms work as `DAY`.
- **Monitor:** A flapping check alerts once instead of at every wobble: if it fails again within 6 h after recovering, it is the same problem. The nightly report counts along ("container x (7 times, last 20 min)"). (V-226)
- **Monitor:** Reminders only for data at risk (mounts, RAID, disks, backups, critical health findings), all together in at most one message a day. The rest is in the nightly report as "Still open: …"; a machine without a nightly report (Pi) reminds weekly. `remind_hours` per check still counts. (V-227)
- **Monitor:** One cause, one message: what the job, the Borg check, the pull or the nightly report has already reported, the monitor does not report again (`job:…`, `borgcheck:…`, `pi:pull`, `run:missed`); it stays in `axiom monitor status`. If the next night is overdue as well, the monitor does report. (V-228)
- **Monitor:** New versions and differing images no longer remind daily; a version reports once, the next one again. Without `MATRIX_ROOM_VERSIONS` version messages go to the info room instead of the alert room. (V-229)
- **Messages:** `axiom notify history [DAYS]` shows which message came how often (event `msg` in the history: level, subject, channel; no text). (V-232)
- **Monitor:** A Borg state mounted by hand (`axiom restore mount`) alerts only two hours before the next nightly run or after 24 h; `axiom monitor status` shows it at once. (V-233)
- **Nightly run:** One night, one alert: the alerts of the steps are at the top of the nightly report with their reason instead of coming one by one. If a step has something to complain about despite a good end, the report is an alert ("completed, but needs attention (1)") and does not wait for the Pi. At once come only: a service or AIO does not start again, the backup disk is full, a call stands still. If the night breaks off before the report, the boot recovery (or the next night) sends what was collected. (V-234)
- **Messages:** An alert needs a reason: data at risk, service down, or the operator has to do something; then the command is included ("To do: …"). Also lowered: single Nextcloud apps not installed (alert from the third week), apt update on the Pi (third night), offsite session that cannot start (second day), unreadable Nextcloud version and replaced old restart marker (info). (V-235)

### Fixed
- **Checks:** On a machine with only the role `storage-node` (Pi) `axiom check` no longer fails because of missing `backup.targets`.
- **Checks:** `progress-*` (progress of long Borg and AIO calls) no longer counts as an unknown file; the test of the file list now also recognizes composed names.
- **Messages:** Lowered: "borg is taking very long" (info); single images not pulled, updates with warnings, Timeshift cleaning and GitHub mirror (alert from the third night); postponed Borg check (alert from the second week). (V-230)
- **Messages:** The same alert comes at most once a week instead of once a day, the nightly report names the ones held back ("Alerts not repeated: …"). Alerts about backup, offsite copy and unplanned restart still come daily, the report of a failed night always. (V-231)
- **Messages:** "3rd night in a row" instead of "3th". (V-236)
- **Monitor:** A due restart of the Pi is no longer reported (check `pi:reboot-required` and the sentence in the apt message are gone); `axiom status` on the Pi shows it as `restart: due`. (V-263)

## 0.7.0 (2026-12-21)

### New
- **Nightly run:** Nightly report and offsite copy in one message: after a good night the report waits for the Pi (20 minutes, so that its 15-minute query surely falls into it; longer if the pull is running or has just broken off, at most 3 hours) and gets the line `Offsite: 2.70 GB new · 38m 12s · 17 snapshots · disk 40% used`. If the pull takes longer or the report could not wait (failed night, restart), a short message of its own follows, "AXIOM offsite copy completed". The Pi sends its result through a new SSH request (`axiom-result …`). Without a Pi (no pull in 7 days) nothing waits. (V-189)
- **Pi:** Warnings and errors of the Pi go to the central alert room, formatted like the nightly report (heading, "Reason / Failing / Last good copy / Next", footer); raw output of rsync, findmnt and df is only in the evidence file, whose path the message names. (V-189)
- **Offsite:** A pull ends at the first error, the next start after 15 minutes continues (`rsync --partial`); the repetitions and waits inside the pull are gone. Alert only from the third failure in a row, then at most daily, all-clear after the next success. The server no longer alerts itself when a connection breaks (log, evidence file and history stay). (V-188)
- **Restore:** Mounting without a long list of paths: the repository is mounted **once** (`<directory>.parts/repo`, one process instead of one per archive), above it there is still **one** tree per day with the original paths; its sources are short references `0:1:2…`. This removes the length limit, the refusal "too many for one tree" and `LIBMOUNT_FORCE_MOUNT2`. New: `axiom restore mount --all [DIRECTORY]` shows all days as `DIRECTORY/<YYYYMMDD>/`, `--for 2h` (or `90m`, at most 72 h) unmounts by itself. `restore umount` now also works while a writer already waits for the repository, and refuses directories where nothing is mounted. (V-225, V-222)
- **Monitor:** A successful run by hand of the same command closes the open error of a job (`job nightly ended with exit code 1`); a failed run by hand opens no new one. (V-223)

## 0.6.2 (2026-12-21)

### New
- **Restore:** `axiom restore mount [DAY] [DIRECTORY]` and `umount [DIRECTORY]` like `mount SOURCE TARGET`: without arguments the newest day under `/mnt/axiom-stand`; a single word with `/` is the directory, any other the day; `--to DIRECTORY` stays. (V-224)

### Fixed
- **Restore:** `axiom restore mount` failed with ten archives with "wrong fs type, bad option, bad superblock on overlay" (Debian 13, kernel 6.12): the new mount interface of util-linux silently fails with an option string over 256 characters, `dmesg` stayed empty. AXIOM forces the old call for the overlay mount (`LIBMOUNT_FORCE_MOUNT2=always`), refuses more archives than fit into one page of options beforehand with a clear text, and the error message names the program that failed (`mount failed …` instead of `borg failed …`). In case of an error nothing stays mounted (as before).

## 0.6.1 (2026-12-21)

### New
- **Nightly run:** The result line of a failed command names the reason (last error line of the output instead of "see the output"), and the nightly report names project and reason of a failed pull ("pull failed: NAME (unauthorized: authentication required); no container was updated" instead of "no report (an earlier step failed …)"; with partial success "Not pulled, left as they were: …"). New fact `pull_failed`. (V-220)
- **Tick:** `storage-pull` runs on the Pi every 15 minutes by default (`every 15m at :07`) instead of daily at 04:30. The unattended pull first asks the server and ends at once if there is nothing to fetch; a failure or a running night is thus made up within 15 minutes. Whoever has a schedule of their own in `schedule.conf` keeps it. (V-219)

### Fixed
- **Updates:** If the pull of one Compose project fails, the others are updated all the same; the failed one stays at its old state, an alert "AXIOM could not pull some images" names it with the reason. `updates pull` ends with an error only if nothing could be pulled at all. For "unauthorized: authentication required" and "toomanyrequests" from Docker Hub a second attempt follows after a minute. (V-221)

### Internal
- **Release:** V-218 is gone: the release run no longer stops without a required reviewer; GitHub does not offer one for a private repository of a free account.
- **Release:** The release run builds x86_64 and aarch64 at the same time (matrix) instead of one after the other; it checks once beforehand (`verify`), and only the last job (`publish`) runs in the environment `release` and signs. (V-217)

## 0.6.0 (2026-12-21)

### New
- **Nightly run:** The Nextcloud app updates are no longer a nightly step of their own: `axiom updates run` calls `apps update` at the end (only with the system updates). It is due on the weekday and on every day after it until an update succeeds (`/var/lib/axiom/apps-last-success`; a missing entry counts as "never"). A failure is a warning in the log, the update night still counts as successful; the messages of the app updates (also the alert for half-updated apps) stay. The nightly run has 7 instead of 8 steps, `NIGHTLY_SKIP=apps` is gone (`NEXTCLOUD_APP_UPDATE_WEEKDAY=0` switches it off), the time limit of the step `updates` rises to 12 h. (V-213)
- **Backup:** If the `borg create` of a group fails, its services no longer start with the image pulled for this night: before the start the reference (`image:tag`) points to the old image again (`candidate` tag), and `compose up` creates the containers from it (`containers::hold_old_images`). Before, they ran with the new image until `updates run` put them back. (V-212)
- **Log:** Every command that changes something (`docker compose down|up|pull`, `docker image prune`, `systemctl restart`, `apt-get install|dist-upgrade`, `borg create|prune|compact`, `cscli hub update`, `docker exec` except queries) is always in the terminal and in `axiom.log`, even if it took less than two seconds (`exec::changes_state`); only queries (`ps`, `inspect`, `is-active`) stay invisible when fast. Compose calls read `docker compose down matrix` instead of the whole path. In addition one line per stop and start, "Stopped N Compose project(s): …" / "Started …". (V-216)
- **Updates:** The installed apt packages are in the log: one line "apt: N package(s) installed.", per package "apt: name old -> new" (with "(security)"), from 20 packages on the rest as a number. (V-214)

### Fixed
- **Nightly run:** Nightly message: (1) "N of M updated" counts the containers named, also those from an unfinished night before; (2) the number of archives comes from the backup (new fact `backup_count`); (3) the backup line reads "Backup: 1.15 TB (7.20 GB new) · 33m 28s · 10 archives" and adds up all archives of the night including AIO; (4) the message "AXIOM containers updated in a night that did not finish" is now "AXIOM found containers updated after an unfinished night" and explains what to do; (5) the footer of the announcement before the restart no longer repeats "restart pending".
- **Updates:** Container updates apply to **all** running Compose projects of the server, not only to those managed in `services.toml`. `updates pull` and the update stage find the others through the labels of the running containers (`com.docker.compose.project.config_files`), pull them with `compose pull --ignore-buildable <running services>` and restart only these services with `up -d --no-deps`; check, nightly message and rollback to the old images cover them like the managed ones. The master project of AIO stays with AIO. A running project that cannot be updated (relative path, missing file, several files) reports "AXIOM container update skipped projects" (alert) with the reason. `updates.exclude` may now name any Compose project. (V-215)

## Before 0.6 (one line per version; details in the Git history)

- **0.5.2** (2026-12-21): AIO daily backup is again one call with backup and updates (V-181); progress for long calls (V-171); more honest messages about `borg check`, the AIO gate and empty volumes.
- **0.5.1** (2026-12-20): container images without a version label appear in the nightly message with their digest.
- **0.5.0** (2026-12-20): signed releases; third message channel ntfy; time limits per nightly step; run marker with three states; `backup coverage --ignore`; CI workflow `check`; many fixes to rollback, recovery and alerts.
- **0.4.5** (2026-12-20): `start|stop aio|services|all`; the recovery starts AIO without the repository lock; alert for a stopped AIO core.
- **0.4.4** (2026-12-20): the container stage also runs with a blocked AIO gate; versions in the nightly report.
- **0.4.3** (2026-12-20): graded alerts; AIO errors with log lines; the first AIO call only backs up.
- **0.4.2** (2026-12-20): a service named `rest`; no false alarm for deferred jobs.
- **0.4.1** (2026-12-20): "run duration" alerts only when nothing moves.
- **0.4.0** (2026-12-20): `backup coverage`; AIO backup as a nightly step of its own; fewer and more honest alerts; clean abort through signals; a full Borg check no longer blocks everything.
- **0.3.1** (2026-12-19): Borg's question after renaming the repository directory is answered.
- **0.3.0** (2026-12-19): **Breaking:** one Borg repository instead of two; `services.toml`, backup per service, backup states as a unit, `restore mount`, `versions.d`, GitHub mirror, monitor on every role.
- **0.2.6** (2026-12-16): a busy offsite session does not count as an error.
- **0.2.5** (2026-12-16): shared Borg repository with AIO possible (V-121).
- **0.2.4** (2026-12-15): a pull continues after an abort; repetition and cleaning for Timeshift; safety net for silently failing jobs.
- **0.2.3** (2026-12-13): no monitor start on the Pi; new help.
- **0.2.2** (2026-12-13): all command words of the help known; `offsite` only on the server.
- **0.2.1** (2026-12-13): clearer terminal output; `notify test` without extra tools.
- **0.2.0** (2026-12-13): **Breaking:** roles `service-node`/`storage-node`, `storage pull|scrub`; container updates without Watchtower.
- **0.1.6** (2026-12-12): fixes to Timeshift exclusions and `schedule show`.
- **0.1.5** (2026-12-12): `self-update` sets mode 0755.
- **0.1.4** (2026-12-12): findings of a code review fixed; help by group.
- **0.1.3** (2026-12-12): `offsite serve` passes the SSH connection through to `rrsync`.
- **0.1.2** (2026-12-12): import of the Bash archive; lists in `config.toml` corrected.
- **0.1.1** (2026-12-12): shorter file names of the releases.
- **0.1.0** (2026-12-12): first release, AXIOM in Rust.
