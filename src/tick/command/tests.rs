//! Tests of `axiom schedule`.

use super::*;
use crate::log::memory::Buffer;
use crate::log::{RunId, Verbosity};
use crate::redact::Redactor;
use crate::testing::Bench;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Mutex;

#[derive(Default)]
struct Spawned(Mutex<Vec<Vec<String>>>);

impl Spawner for Spawned {
    fn spawn(
        &self,
        _program: &Path,
        _env: &[(&str, &str)],
        args: &[&str],
        _inherit: Option<OwnedFd>,
    ) -> bool {
        self.0
            .lock()
            .unwrap()
            .push(args.iter().map(|a| (*a).to_owned()).collect());
        true
    }
}

struct Rig {
    bench: Bench,
    locks: Locks,
    spawner: Spawned,
    logger: Logger,
    log: Buffer,
    exe: PathBuf,
}

fn rig() -> Rig {
    let bench = Bench::new();
    bench.write("etc/axiom/config.toml", "ROLES = [\"service-node\"]\n");
    let exe = bench.write("bin/axiom", "#!/bin/sh\n");
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    let log = Buffer::default();
    let logger = Logger::new(
        RunId::from_string("r1".to_owned()),
        Redactor::new(),
        Verbosity::default(),
        Some(Box::new(log.clone())),
        Box::new(Buffer::default()),
        Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    );
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    Rig {
        bench,
        locks,
        spawner: Spawned::default(),
        logger,
        log,
        exe,
    }
}

/// 2026-12-10 (Thursday) 10:30 in Berlin.
const NOW: i64 = 1_796_895_000;

impl Rig {
    fn schedule(&self) -> Schedule<'_> {
        Schedule {
            paths: &self.bench.paths,
            logger: &self.logger,
            locks: &self.locks,
            spawner: &self.spawner,
            exe: Some(self.exe.clone()),
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            now: NOW,
            owner: OwnerCheck::Ignore,
            lock_wait: Duration::from_millis(100),
            style: Style::PLAIN,
        }
    }

    fn run(&self, words: &[&str]) -> (Result<()>, String) {
        let mut out = Vec::new();
        let result = self.schedule().command(words, &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    fn ok(&self, words: &[&str]) -> String {
        let (result, out) = self.run(words);
        result.unwrap_or_else(|e| panic!("{words:?}: {e}"));
        out
    }

    fn err(&self, words: &[&str]) -> Error {
        self.run(words).0.unwrap_err()
    }
}

#[test]
fn the_overview_lists_all_jobs_with_their_next_run() {
    let rig = rig();
    let out = rig.ok(&[]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        "JOB             SCHEDULE                       NEXT                       LAST SLOT"
    );
    assert_eq!(
        lines[1],
        "nightly         03:00                          tomorrow 03:00             none"
    );
    assert_eq!(
        lines[2],
        "recovery-check  every 10m at :03               in 3 min                   none"
    );
    assert_eq!(
        lines[3],
        "borg-check      sun 06:00                      2026-12-13 (Sun) 06:00     none"
    );
    assert_eq!(
        lines[4],
        "storage-scrub   day 1 06:00                    2027-01-01 (Fri) 06:00     none"
    );
    assert_eq!(
        lines[5],
        "storage-defrag  day 15 04:30 jan,apr,jul,oct   2027-01-15 (Fri) 04:30     none"
    );
    assert_eq!(
        lines[6],
        "storage-tidy    sun 01:30                      2026-12-13 (Sun) 01:30     none"
    );
    assert_eq!(
        lines[7],
        "storage-balance every 10m at :04               in 4 min                   none"
    );
    // V-738: each job's rule, then the tick.
    assert_eq!(lines[8], "");
    assert_eq!(
        &lines[9..12],
        [
            "beside maintenance: storage-scrub, storage-balance",
            "wait for maintenance: storage-defrag, storage-tidy",
            "own rule (docs): nightly, recovery-check, borg-check",
        ]
    );
    assert!(
        lines[12].starts_with("tick: no run recorded since the boot"),
        "{}",
        lines[12]
    );
}

#[test]
fn the_overview_shows_the_last_slot_pauses_and_the_tick_status() {
    let rig = rig();
    rig.bench.write(
        "var/lib/axiom/schedule-state",
        &format!(
            "format=1\nnightly|2026-12-10T03:00|{}|started|\nborg-check|2026-12-10T10:25|{}|missed|{}\n",
            NOW - 27_000,
            NOW - 300,
            NOW + 3_600
        ),
    );
    rig.bench.write(
        "run/axiom/tick-status",
        &format!("format=1\nlast_tick={}\nstate=ok\nmode=run\n", NOW - 20),
    );
    let out = rig.ok(&[]);
    assert!(
        out.contains("nightly         03:00                          tomorrow 03:00             2026-12-10T03:00 started, started 2026-12-10 03:00\n"),
        "{out}"
    );
    assert!(
        out.contains("borg-check      sun 06:00                      paused until 2026-12-10 11:30 2026-12-10T10:25 missed, started 2026-12-10 10:25\n"),
        "{out}"
    );
    assert!(
        out.ends_with("tick: last run 20s ago, state ok, mode run\n"),
        "{out}"
    );
}

#[test]
fn show_is_the_overview_for_the_json_form() {
    let rig = rig();
    assert_eq!(rig.ok(&["show"]), rig.ok(&[]));
}

#[test]
fn one_job_shows_its_five_next_runs() {
    let rig = rig();
    let out = rig.ok(&["borg-check"]);
    assert_eq!(
        out,
        "job:        borg-check (runs \"axiom backup check\")\nschedule:   sun 06:00\ncatchup:    24h\ndefault:    sun 06:00 (catchup 24h)\nlast slot:  none\nnext runs:  2026-12-13 (Sun) 06:00\n            2026-12-20 (Sun) 06:00\n            2026-12-27 (Sun) 06:00\n            2027-01-03 (Sun) 06:00\n            2027-01-10 (Sun) 06:00\n"
    );
    let out = rig.ok(&["nightly"]);
    assert!(
        out.contains("next runs:  tomorrow 03:00\n            2026-12-12 (Sat) 03:00\n"),
        "{out}"
    );
    assert!(
        rig.err(&["backup"])
            .message()
            .starts_with("Unknown job 'backup'. Jobs: nightly, recovery-check")
    );
    assert_eq!(rig.err(&["backup"]).exit_code(), 2);
}

#[test]
fn a_new_schedule_is_written_and_counts_from_now() {
    let rig = rig();
    let out = rig.ok(&["nightly", "02:30"]);
    assert_eq!(out, "nightly: 02:30; next run tomorrow 02:30\n");
    assert_eq!(
        rig.bench.read("etc/axiom/schedule.conf"),
        "# AXIOM schedule, written by 'axiom schedule'. Jobs not listed use their defaults.\nnightly = 02:30\n"
    );
    let state = State::read(&State::file(&rig.bench.paths)).job("nightly");
    assert_eq!(state.slot.as_deref(), Some("2026-12-10T02:30"));
    assert_eq!(state.result, "rescheduled");
    assert!(
        rig.log
            .text()
            .contains("INFO  [r1] Schedule of nightly changed from '03:00' to '02:30'.")
    );
    // case does not matter, 'default' goes back
    rig.ok(&["nightly", "default"]);
    assert_eq!(
        rig.bench.read("etc/axiom/schedule.conf"),
        "# AXIOM schedule, written by 'axiom schedule'. Jobs not listed use their defaults.\n"
    );
    rig.ok(&["borg-check", "MON,THU", "22:15"]);
    assert!(
        rig.bench
            .read("etc/axiom/schedule.conf")
            .contains("borg-check = mon,thu 22:15\n")
    );
}

#[test]
fn a_bad_expression_is_a_usage_error_with_the_forms() {
    let rig = rig();
    let error = rig.err(&["nightly", "noon"]);
    assert_eq!(error.exit_code(), 2);
    assert!(
        error.message().contains(". Forms: 03:00 | sun 06:00"),
        "{}",
        error.message()
    );
    assert!(
        !rig.bench
            .dir
            .path()
            .join("etc/axiom/schedule.conf")
            .exists()
    );
}

#[test]
fn guarded_jobs_need_force_to_go_off() {
    let rig = rig();
    for job in ["nightly", "recovery-check"] {
        let error = rig.err(&[job, "off"]);
        assert_eq!(error.exit_code(), 2);
        assert!(
            error
                .message()
                .contains("Add --force if that is really wanted."),
            "{}",
            error.message()
        );
    }
    assert_eq!(
        rig.err(&["nightly", "off"]).message(),
        "Taking nightly off the schedule means no backup, no system snapshot, no updates and no reboot. Add --force if that is really wanted."
    );
    rig.ok(&["borg-check", "off"]);
    let out = rig.ok(&["nightly", "off", "--force"]);
    assert_eq!(out, "nightly: off; next run never (off)\n");
    assert!(rig.log.text().contains(
        "WARN  [r1] nightly is off: no backup, no system snapshot, no updates and no reboot."
    ));
}

#[test]
fn the_catch_up_window_is_changed_and_validated() {
    let rig = rig();
    rig.ok(&["nightly", "catchup", "6h"]);
    assert!(
        rig.bench
            .read("etc/axiom/schedule.conf")
            .contains("nightly = 03:00 catchup 6h\n")
    );
    assert!(
        rig.log
            .text()
            .contains("Catch-up window of nightly changed from '2h' to '6h'.")
    );
    rig.ok(&["nightly", "catchup", "default"]);
    assert!(
        !rig.bench
            .read("etc/axiom/schedule.conf")
            .contains("catchup")
    );
    let error = rig.err(&["nightly", "catchup", "soon"]);
    assert_eq!(
        error.message(),
        "Usage: axiom schedule nightly catchup 0|<N>h|<N>d|any|default (for example 2h)."
    );
}

#[test]
fn a_change_whose_state_cannot_be_written_puts_the_old_schedule_back() {
    let rig = rig();
    rig.ok(&["nightly", "02:00"]);
    let before = rig.bench.read("etc/axiom/schedule.conf");
    // A directory in the place of the state file: the atomic write fails.
    let state = State::file(&rig.bench.paths);
    fs::remove_file(&state).unwrap();
    fs::create_dir(&state).unwrap();
    let error = rig.err(&["nightly", "04:15"]);
    assert!(
        error.message().starts_with("Cannot write"),
        "{}",
        error.message()
    );
    assert_eq!(rig.bench.read("etc/axiom/schedule.conf"), before);
}

#[test]
fn a_broken_file_is_never_overwritten_by_a_change() {
    let rig = rig();
    rig.bench
        .write("etc/axiom/schedule.conf", "nightly = noon\n");
    let error = rig.err(&["borg-check", "every 10m"]);
    assert_eq!(error.exit_code(), 3);
    assert!(
        error.message().contains("is invalid (line 1: "),
        "{}",
        error.message()
    );
    assert_eq!(
        rig.bench.read("etc/axiom/schedule.conf"),
        "nightly = noon\n"
    );
}

#[test]
fn pause_resume_and_reset_change_the_state() {
    let rig = rig();
    rig.ok(&[
        "pause",
        "borg-check",
        "--for",
        "2h",
        "--reason",
        "import | big",
    ]);
    let state = State::read(&State::file(&rig.bench.paths));
    let job = state.job("borg-check");
    assert_eq!(job.paused, Some(NOW + 7200));
    assert_eq!(job.pause_since, Some(NOW));
    assert_eq!(job.pause_reason, "import   big");
    assert!(
        rig.log
            .text()
            .contains("Paused borg-check until 2026-12-10 12:30; nothing is made up afterwards.")
    );
    // Without a duration the pause lasts until `resume`, however long.
    rig.ok(&["pause", "all", "--reason", "import"]);
    let state = State::read(&State::file(&rig.bench.paths));
    assert!(
        SPECS
            .iter()
            .all(|s| state.job(s.name).paused == Some(PAUSE_FOREVER))
    );
    assert!(
        rig.ok(&["nightly"]).contains(
            "pause:      paused until 'schedule resume', since 2026-12-10 10:30 (import)"
        ),
    );
    rig.ok(&["resume", "all"]);
    assert!(rig.log.text().contains("Pause of all ended."));
    let state = State::read(&State::file(&rig.bench.paths));
    // The end stays recorded, the pause no longer holds.
    assert!(SPECS.iter().all(|s| state.job(s.name).paused == Some(NOW)));
    rig.bench.write(
        "var/lib/axiom/schedule-state",
        "format=1\nnightly|2026-12-10T03:00|5|started|\n",
    );
    rig.ok(&["reset", "nightly"]);
    assert_eq!(rig.bench.read("var/lib/axiom/schedule-state"), "format=1\n");
}

#[test]
fn a_pause_has_no_limit_and_a_wrong_form_shows_the_usage() {
    let rig = rig();
    rig.ok(&["pause", "nightly", "--for", "30d"]);
    rig.ok(&["pause", "nightly", "2d"]);
    for bad in [
        &["pause", "borg-check", "--for", "soon"][..],
        &["pause", "borg-check", "--for"],
        &["pause", "borg-check", "--what"],
        &["pause"],
    ] {
        assert!(
            rig.err(bad)
                .message()
                .starts_with("Usage: axiom schedule pause <job|all>"),
            "{bad:?}"
        );
    }
    assert_eq!(rig.err(&["pause", "nope"]).exit_code(), 2);
}

#[test]
fn run_starts_the_job_like_the_tick_and_records_it() {
    let rig = rig();
    rig.ok(&["run", "borg-check"]);
    assert_eq!(
        *rig.spawner.0.lock().unwrap(),
        vec![vec!["backup".to_owned(), "check".to_owned()]]
    );
    let state = State::read(&State::file(&rig.bench.paths)).job("borg-check");
    assert_eq!(state.result, "started-by-hand");
    assert_eq!(state.start, Some(NOW));
    assert_eq!(
        state.slot.as_deref(),
        Some("2026-12-06T06:00"),
        "a slot is kept"
    );
    assert!(
        rig.log
            .text()
            .contains("Started borg-check by hand; its output goes to ")
    );
}

#[test]
fn run_refuses_a_job_that_runs_already() {
    let rig = rig();
    let _held = rig
        .locks
        .acquire("job-borg-check", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    let error = rig.err(&["run", "borg-check"]);
    assert!(
        error
            .message()
            .starts_with("borg-check is running already; see 'axiom status' and "),
        "{}",
        error.message()
    );
    assert!(rig.spawner.0.lock().unwrap().is_empty());
}

#[test]
fn a_change_gives_up_when_the_tick_keeps_its_lock() {
    let rig = rig();
    let _tick = rig
        .locks
        .acquire("tick", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    let error = rig.err(&["resume", "all"]);
    assert_eq!(error.message(), "The tick is busy; try again in a minute.");
}

#[test]
fn check_shows_what_the_tick_would_do() {
    let rig = rig();
    rig.bench.write(
        "var/lib/axiom/schedule-state",
        &format!(
            "format=1\nnightly|2026-12-09T03:00|{}|started|\nrecovery-check|2026-12-10T10:13|{}|started|\nborg-check|2026-12-10T10:30|{}|started|\nborg-check|2026-12-06T06:00|{}|started|{}\n",
            NOW - 100_000,
            NOW - 1000,
            NOW - 10,
            NOW - 400_000,
            NOW + 5000,
        ),
    );
    let out = rig.ok(&["check"]);
    assert_eq!(
        out,
        "nightly         slot 2026-12-10T03:00 would be recorded as missed (27000s late)\n\
         recovery-check  slot 2026-12-10T10:23 would be recorded as missed (420s late)\n\
         borg-check      nothing due (last slot 2026-12-06T06:00)\n\
         storage-scrub   first sight: counts from slot 2026-12-01T06:00, starts nothing now\n\
         storage-defrag  first sight: counts from slot 2026-10-15T04:30, starts nothing now\nstorage-tidy    first sight: counts from slot 2026-12-06T01:30, starts nothing now\nstorage-balance first sight: counts from slot 2026-12-10T10:24, starts nothing now\n"
    );
    assert!(
        rig.log
            .text()
            .contains("INFO  [r1] The schedule file is valid.")
    );
}

#[test]
fn check_fails_with_exit_3_for_an_invalid_file_but_still_shows_the_jobs() {
    let rig = rig();
    rig.bench
        .write("etc/axiom/schedule.conf", "nightly = noon\n");
    fs::set_permissions(
        rig.bench.dir.path().join("etc/axiom/schedule.conf"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let (result, out) = rig.run(&["check"]);
    let error = result.unwrap_err();
    assert_eq!(error.exit_code(), 3);
    assert_eq!(
        error.message(),
        "The schedule file is invalid; the tick uses the default schedules until it is fixed."
    );
    assert!(out.starts_with("nightly         "), "{out}");
    assert!(rig.log.text().contains("ERROR [r1] "), "{}", rig.log.text());
}

#[test]
fn the_status_lines_report_the_tick_and_problems_only() {
    let rig = rig();
    let mut out = Vec::new();
    rig.schedule().status(&mut out).unwrap();
    assert!(out.is_empty(), "nothing before the tick ran");
    rig.bench.write(
        "var/lib/axiom/schedule-state",
        &format!("format=1\nnightly|2026-12-10T03:00|1|missed|\nrecovery-check|2026-12-10T10:25|1|started|{}\nborg-check||||\n", NOW + 600),
    );
    rig.bench.write(
        "run/axiom/tick-status",
        &format!(
            "format=1\nlast_tick={}\nstate=overrun\nmode=run\n",
            NOW - 61
        ),
    );
    let mut out = Vec::new();
    rig.schedule().status(&mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "tick: overrun, last tick 61s ago\n  nightly: last slot missed\n  recovery-check: paused until 2026-12-10 10:40\n"
    );
    std::fs::remove_file(rig.bench.dir.path().join("run/axiom/tick-status")).unwrap();
    let mut out = Vec::new();
    rig.schedule().status(&mut out).unwrap();
    assert!(
        String::from_utf8(out)
            .unwrap()
            .starts_with("tick: no tick recorded since the boot\n")
    );
}

#[test]
fn the_settings_check_rejects_an_invalid_file_only() {
    let rig = rig();
    assert!(rig.schedule().check_settings().is_ok());
    rig.ok(&["nightly", "02:00"]);
    assert!(rig.schedule().check_settings().is_ok());
    rig.bench
        .write("etc/axiom/schedule.conf", "nightly = 25:00\n");
    fs::set_permissions(
        rig.bench.dir.path().join("etc/axiom/schedule.conf"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let error = rig.schedule().check_settings().unwrap_err();
    assert_eq!(error.exit_code(), 3);
    assert!(
        error.message().contains("is invalid: line 1: "),
        "{}",
        error.message()
    );
}

#[test]
fn the_help_is_the_documented_text() {
    let rig = rig();
    let out = rig.ok(&["help"]);
    assert!(out.starts_with("axiom schedule                         all jobs: schedule, next run"));
    assert!(
        out.contains(
            "Jobs: nightly, recovery-check, borg-check, web, web-space, storage-pull, storage-scrub, storage-defrag, storage-tidy, storage-balance, btrfs-rejoin, storage-apt, and your own scripts: "
        )
    );
    assert_eq!(out.lines().count(), 22);
}

#[test]
fn durations_are_minutes_hours_or_days() {
    assert_eq!(parse_duration("30m"), Some(1800));
    assert_eq!(parse_duration("2H"), Some(7200));
    assert_eq!(parse_duration("3d"), Some(259_200));
    for bad in ["", "m", "0h", "05m", "1w", "100000m", "-1h", "1.5h"] {
        assert_eq!(parse_duration(bad), None, "{bad}");
    }
}

#[test]
fn an_ended_pause_is_not_shown_as_a_pause() {
    // 2026-12-20: `axiom status` kept saying "nightly: paused until
    // 2026-12-19 16:40" the morning after.
    let rig = rig();
    rig.bench.write(
        "var/lib/axiom/schedule-state",
        &format!("format=1\nnightly|2026-12-10T03:00|1|ok|{}\n", NOW - 3600),
    );
    rig.bench.write(
        "run/axiom/tick-status",
        &format!("format=1\nlast_tick={}\nstate=ok\nmode=run\n", NOW - 5),
    );
    let mut out = Vec::new();
    rig.schedule().status(&mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "tick: ok, last tick 5s ago\n"
    );
}

/// V-304: scripts are listed below the jobs of AXIOM, whether planned or not.
#[test]
fn own_scripts_stand_apart_and_a_missing_one_can_be_forgotten() {
    let rig = rig();
    let demo = rig
        .bench
        .write("opt/scripts/demo.sh", "# axiom: time=mon 05:00\n");
    let plain = rig.bench.write("opt/scripts/plain.py", "pass\n");
    for (file, mode) in [
        (demo.parent().unwrap(), 0o755),
        (&demo, 0o644),
        (&plain, 0o666),
    ] {
        fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    }
    let out = rig.ok(&[]);
    let title = out.find("\n── Scripts · ").expect("title");
    assert!(out.find("borg-check").unwrap() < title, "{out}");
    let own = &out[title..];
    assert!(own.contains("\ndemo            mon 05:00 "), "{out}");
    assert!(own.contains("\nplain           off "), "{out}");
    assert_eq!(own.matches("cannot start").count(), 1, "{out}");
    assert!(own.contains("\ntick: "), "{out}");

    // Several folders: one block each.
    let more = rig.bench.write("more/extra.sh", "true\n");
    let folders = [demo.parent().unwrap(), more.parent().unwrap()].map(|f| f.display().to_string());
    rig.bench.write(
        "etc/axiom/config.toml",
        &format!("ROLES = [\"service-node\"]\n[scripts]\nfolders = {folders:?}\n"),
    );
    let out = rig.ok(&[]);
    let block = |folder: &str| out.find(&format!("── Scripts · {folder} ──")).unwrap();
    assert!(block(&folders[0]) < out.find("\ndemo ").unwrap(), "{out}");
    assert!(out.find("\nplain ").unwrap() < block(&folders[1]), "{out}");
    assert!(block(&folders[1]) < out.find("\nextra ").unwrap(), "{out}");

    // Changed, then gone: the line survives other changes until `default`.
    rig.ok(&["demo", "sun", "04:00"]);
    fs::remove_file(&demo).unwrap();
    rig.bench
        .write("var/lib/axiom/script-state-demo", "format=1\nstatus=ok\n");
    rig.ok(&["nightly", "02:30"]);
    let file = Config::file(&rig.bench.paths);
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains("demo = sun 04:00")
    );
    assert!(rig.ok(&[]).contains("the script demo is gone"));
    rig.ok(&["demo", "default"]);
    assert!(!fs::read_to_string(&file).unwrap().contains("demo"));
    assert!(!rig.ok(&[]).contains("demo"));
    assert_eq!(rig.err(&["demo", "default"]).exit_code(), 2);
}

#[test]
fn a_run_moved_once_is_recorded_shown_and_taken_back() {
    let rig = rig();
    // 10:30 now: tonight at 22:00 instead of the next regular run.
    let out = rig.ok(&["nightly", "once", "22:00"]);
    assert!(
        out.contains("runs once at 2026-12-10 22:00, instead of 2026-12-11"),
        "{out}"
    );
    let pending = crate::tick::once::Once::read(&rig.bench.paths).job("nightly");
    assert!(pending.at.is_some() && pending.skip.is_some());
    assert!(
        rig.ok(&["nightly"])
            .contains("once:       runs once at 2026-12-10 22:00")
    );
    assert!(rig.ok(&[]).contains("once 2026-12-10 22:00"));
    let out = rig.ok(&["nightly", "once", "off"]);
    assert!(out.contains("no moved run"), "{out}");
    assert_eq!(
        crate::tick::once::Once::read(&rig.bench.paths),
        crate::tick::once::Once::default()
    );
}

#[test]
fn a_new_schedule_ends_a_moved_run_and_wrong_times_are_refused() {
    let rig = rig();
    rig.ok(&["nightly", "once", "22:00"]);
    rig.ok(&["nightly", "04:15"]);
    assert_eq!(
        crate::tick::once::Once::read(&rig.bench.paths),
        crate::tick::once::Once::default()
    );
    for words in [
        &["nightly", "once", "25:00"][..],
        &["nightly", "once", "soon"],
        &["nightly", "once", "04:15"],
        &["recovery-check", "once", "22:00"],
    ] {
        assert!(rig.run(words).0.is_err(), "{words:?}");
    }
}

/// Takes the right to read away; `false` where that does not help (root).
fn lock_up(file: &Path) -> bool {
    fs::set_permissions(file, fs::Permissions::from_mode(0o000)).unwrap();
    fs::read(file).is_err()
}

#[test]
fn an_unreadable_state_keeps_the_schedule_and_does_not_fail_a_start() {
    let rig = rig();
    let file = rig
        .bench
        .write("var/lib/axiom/schedule-state", "format=1\n");
    if !lock_up(&file) {
        return;
    }
    rig.err(&["nightly", "02:30"]);
    assert!(!rig.bench.paths.config_dir().join("schedule.conf").exists());
    rig.ok(&["run", "nightly"]);
    assert!(rig.log.text().contains("Cannot record the start"));
}

#[test]
fn an_unreadable_moved_run_is_not_written_over() {
    let rig = rig();
    let text = "format=1\nborg-check|1796900000|\n";
    let file = rig.bench.write("var/lib/axiom/schedule-once", text);
    if !lock_up(&file) {
        return;
    }
    rig.err(&["nightly", "once", "12:00"]);
    rig.ok(&["reset", "nightly"]);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}
