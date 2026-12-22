use super::*;
use crate::aio::tests::idle_routes;
use crate::exec::{RoutedRunner, Runner};
use crate::lock::Locks;
use crate::log::memory::Buffer;
use crate::log::{Logger, RunId, Verbosity};
use crate::record::Facts;
use crate::redact::Redactor;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// 2026-12-12 (a Saturday), 10:00 UTC.
const SATURDAY: i64 = 1_797_069_600;
const LIST: &str =
    "docker exec -u www-data nextcloud-aio-nextcloud php occ app:update --all --showonly";
const UPDATE: &str = "docker exec -u www-data nextcloud-aio-nextcloud php occ app:update --all";
const STATUS: &str = "docker exec -u www-data nextcloud-aio-nextcloud php occ status";
const MAINTENANCE_OFF: &str =
    "docker exec -u www-data nextcloud-aio-nextcloud php occ maintenance:mode --off";
const UPGRADE: &str = "docker exec -u www-data nextcloud-aio-nextcloud php occ upgrade";
const ENABLE: &str =
    "docker exec -u www-data nextcloud-aio-nextcloud php occ app:enable nextcloud-aio --force";

/// Answers in order for a command line that is asked more than once.
struct Seq<'a> {
    base: &'a RoutedRunner,
    queues: Mutex<HashMap<String, VecDeque<Output>>>,
}

impl Runner for Seq<'_> {
    fn run(&self, command: &Command) -> Result<Output> {
        if let Some(queue) = self.queues.lock().unwrap().get_mut(&command.display())
            && let Some(next) = queue.pop_front()
        {
            return Ok(next);
        }
        self.base.run(command)
    }
}

struct Rig {
    logger: Logger,
    text: Buffer,
    bench: Bench,
    locks: Locks,
    seq: Seq<'static>,
    facts: Facts,
    now: i64,
}

fn leak(runner: &std::sync::Arc<RoutedRunner>) -> &'static RoutedRunner {
    // A test double that lives as long as the process is enough here.
    let boxed: &'static RoutedRunner = Box::leak(Box::new(RoutedRunner::new()));
    let _ = runner;
    boxed
}

fn rig() -> Rig {
    let bench = Bench::new();
    let locks = Locks::open(bench.paths.lock_dir()).unwrap();
    let base = leak(&bench.runner);
    idle_routes(base);
    base.route(
        STATUS,
        Output::exited(0, "maintenance: false\nneedsDbUpgrade: false\n", ""),
    );
    base.route(UPDATE, Output::exited(0, "", ""));
    let text = Buffer::default();
    let logger = Logger::new(
        RunId::from_string("r1".to_owned()),
        Redactor::new(),
        Verbosity::default(),
        Some(Box::new(text.clone())),
        Box::new(text.clone()),
        Box::new(|| "2026-12-12T11:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    );
    let rig = Rig {
        logger,
        text,
        bench,
        locks,
        seq: Seq {
            base,
            queues: Mutex::default(),
        },
        facts: Facts::none(),
        now: SATURDAY,
    };
    rig.marker(SATURDAY - 3600);
    rig
}

impl Rig {
    fn marker(&self, at: i64) {
        self.bench.write(
            "var/lib/axiom/last-successful-aio-backup",
            &format!("format=1\ntimestamp={at}\n"),
        );
    }

    fn queue(&self, line: &str, answers: &[(i32, &str)]) {
        self.seq.queues.lock().unwrap().insert(
            line.to_owned(),
            answers
                .iter()
                .map(|(code, out)| Output::exited(*code, out, ""))
                .collect(),
        );
    }

    fn run(&self, setting: Option<u64>, now_flag: bool) -> Result<()> {
        let env = Env {
            paths: &self.bench.paths,
            runner: &self.seq,
            logger: &self.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &self.facts,
            now: self.now,
            zone: TimeZone::UTC,
            nightly_run_id: None,
            aio: self.bench.aio(),
        };
        let sleep = |_: Duration| {};
        let clock = || self.now;
        let preflight = || Ok(());
        Apps {
            env: &env,
            locks: &self.locks,
            sleep: &sleep,
            clock: &clock,
            weekday_setting: setting,
            preflight: &preflight,
        }
        .run(now_flag)
    }

    fn sent(&self) -> Vec<(Level, String, String)> {
        self.bench.notify.sent()
    }

    fn calls(&self) -> Vec<String> {
        self.seq.base.calls().iter().map(Command::display).collect()
    }
}

#[test]
fn the_pending_list_counts_only_lines_of_the_known_form() {
    let text = "calendar new version available: 5.0.1\nnot a line\ndeck new version available: 1.16.0-beta.1\nbad new version available: x1\nspaced name new version available: 1.0\n";
    assert_eq!(
        parse_pending(text),
        [
            ("calendar".to_owned(), "5.0.1".to_owned()),
            ("deck".to_owned(), "1.16.0-beta.1".to_owned())
        ]
    );
}

#[test]
fn names_are_cut_after_eight() {
    let items: Vec<Pending> = (1..=10)
        .map(|n| (format!("a{n}"), "1".to_owned()))
        .collect();
    assert_eq!(names(&items[..2]), "a1, a2");
    assert_eq!(names(&items), "a1, a2, a3, a4, a5, a6, a7, a8, +2 more");
}

#[test]
fn the_weekday_setting_falls_back_to_saturday() {
    assert_eq!(weekday(None), (6, true));
    assert_eq!(weekday(Some(0)), (0, true));
    assert_eq!(weekday(Some(7)), (7, true));
    assert_eq!(weekday(Some(9)), (6, false));
}

#[test]
fn a_wrong_weekday_or_switched_off_ends_before_lock_and_docker() {
    let rig = rig();
    // This week's update worked today already.
    rig.bench
        .write("var/lib/axiom/apps-last-success", "2026-12-12\n");
    rig.run(Some(1), false).unwrap();
    rig.run(Some(0), false).unwrap();
    assert!(rig.calls().is_empty());
    assert!(rig.sent().is_empty());
    let log = rig.text.text();
    assert!(
        log.contains("No Nextcloud app update today; it is due on weekday 1 (1 = Monday), and again on the following days if it did not work."),
        "{log}"
    );
    assert!(
        log.contains("Nextcloud app updates are switched off (NEXTCLOUD_APP_UPDATE_WEEKDAY=0)."),
        "{log}"
    );
}

#[test]
fn without_updates_nothing_is_sent() {
    let rig = rig();
    rig.seq.base.route(LIST, Output::exited(0, "", ""));
    rig.run(None, false).unwrap();
    assert!(rig.sent().is_empty());
    assert!(!rig.calls().iter().any(|c| c == UPDATE));
    assert!(
        rig.text
            .text()
            .contains("All Nextcloud apps are up to date.")
    );
}

#[test]
fn an_update_that_worked_is_recorded_and_a_deferred_one_is_not() {
    // V-213: the record decides whether the next night tries again.
    let rig = rig();
    rig.seq.base.route(LIST, Output::exited(0, "", ""));
    rig.run(None, false).unwrap();
    assert_eq!(
        rig.bench.read("var/lib/axiom/apps-last-success"),
        "2026-12-12\n"
    );
    let late = self::rig();
    late.marker(SATURDAY - 3 * 86_400);
    late.run(None, false).unwrap();
    assert_eq!(late.bench.read("var/lib/axiom/apps-last-success"), "");
}

#[test]
fn a_list_of_only_blank_lines_means_no_updates() {
    let rig = rig();
    rig.seq.base.route(LIST, Output::exited(0, "\n  \n", ""));
    rig.run(None, false).unwrap();
    assert!(rig.sent().is_empty());
    assert!(!rig.calls().iter().any(|c| c == UPDATE));
}

#[test]
fn the_real_up_to_date_text_of_occ_means_no_updates() {
    // 2026-12-20: this line stopped the step as "unknown format".
    let rig = rig();
    rig.seq.base.route(
        LIST,
        Output::exited(
            0,
            "All apps are up-to-date or no updates could be found\n",
            "",
        ),
    );
    rig.run(None, false).unwrap();
    assert!(rig.sent().is_empty(), "{:?}", rig.sent());
    assert!(!rig.calls().iter().any(|c| c == UPDATE));
}

#[test]
fn an_unknown_list_text_is_an_error_that_shows_the_text() {
    let rig = rig();
    rig.seq
        .base
        .route(LIST, Output::exited(0, "Something new happened\n", ""));
    let _ = rig.run(None, false);
    let sent = rig.sent();
    assert!(
        sent.iter()
            .any(|(_, _, body)| body.contains("unknown format")
                && body.contains("Something new happened")),
        "{sent:?}"
    );
    assert!(!rig.calls().iter().any(|c| c == UPDATE));
}

#[test]
fn updated_apps_are_reported_and_become_nightly_facts() {
    let mut rig = rig();
    let file = rig.bench.dir.path().join("facts");
    std::fs::write(&file, "").unwrap();
    rig.facts = Facts::at(file.clone());
    rig.queue(
        LIST,
        &[
            (
                0,
                "calendar new version available: 5.0.1\ndeck new version available: 1.16.0\n",
            ),
            (0, ""),
        ],
    );
    rig.run(None, false).unwrap();
    assert_eq!(
        rig.sent(),
        [(
            Level::Info,
            "AXIOM Nextcloud apps updated".to_owned(),
            "2 app(s): calendar, deck".to_owned()
        )]
    );
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "app_update\tcalendar|5.0.1\napp_update\tdeck|1.16.0\n"
    );
}

#[test]
fn an_app_that_stays_pending_is_a_partial_update() {
    let rig = rig();
    rig.queue(
        LIST,
        &[
            (
                0,
                "calendar new version available: 5.0.1\ndeck new version available: 1.16.0\n",
            ),
            (0, "deck new version available: 1.16.0\n"),
        ],
    );
    rig.run(None, false).unwrap();
    let sent = rig.sent();
    assert_eq!(sent[0].1, "AXIOM Nextcloud apps updated");
    assert_eq!(sent[0].2, "1 app(s): calendar");
    assert_eq!(
        (
            sent[1].0,
            sent[1].1.as_str(),
            crate::testing::headline(&sent[1].2)
        ),
        (
            Level::Info,
            "AXIOM Nextcloud apps partly updated",
            "1 app update(s) did not install: deck. The others were updated."
        )
    );
}

#[test]
fn a_failing_occ_reports_the_state_and_fails() {
    let rig = rig();
    rig.queue(
        LIST,
        &[
            (
                0,
                "calendar new version available: 5.0.1\ndeck new version available: 1.16.0\n",
            ),
            (0, "deck new version available: 1.16.0\n"),
        ],
    );
    rig.seq.base.route(UPDATE, Output::exited(1, "", ""));
    let error = rig.run(None, false).unwrap_err();
    assert_eq!(error.message(), "occ app:update failed with exit status 1.");
    let sent = rig.sent();
    let last = sent.last().unwrap();
    assert_eq!(last.1, "AXIOM Nextcloud app update failed");
    assert_eq!(
        crate::testing::headline(&last.2),
        "occ app:update failed with exit status 1. Still pending: deck. Updated: calendar. Nextcloud is not in maintenance mode and needs no upgrade."
    );
}

#[test]
fn a_pending_upgrade_is_finished_like_the_aio_entrypoint() {
    let rig = rig();
    rig.queue(
        LIST,
        &[(0, "calendar new version available: 5.0.1\n"), (0, "")],
    );
    rig.queue(
        STATUS,
        &[
            (0, "maintenance: false\n"),
            (0, "maintenance: true\n"),
            (0, "needsDbUpgrade: true\n"),
            (0, "maintenance: false\n"),
        ],
    );
    rig.seq
        .base
        .route(MAINTENANCE_OFF, Output::exited(0, "", ""));
    rig.seq.base.route(UPGRADE, Output::exited(0, "", ""));
    rig.seq.base.route(ENABLE, Output::exited(0, "", ""));
    rig.run(None, false).unwrap();
    let calls = rig.calls();
    let at = |line: &str| calls.iter().position(|c| c == line).unwrap();
    assert!(at(UPDATE) < at(MAINTENANCE_OFF));
    assert!(at(MAINTENANCE_OFF) < at(UPGRADE));
    assert!(at(UPGRADE) < at(ENABLE));
}

#[test]
fn a_failed_upgrade_alerts_that_the_apps_may_be_half_updated() {
    let rig = rig();
    rig.queue(LIST, &[(0, "calendar new version available: 5.0.1\n")]);
    rig.queue(
        STATUS,
        &[
            (0, "maintenance: false\n"),
            (0, "maintenance: false\n"),
            (0, "needsDbUpgrade: true\n"),
        ],
    );
    rig.seq.base.route(UPGRADE, Output::exited(1, "", ""));
    let error = rig.run(None, false).unwrap_err();
    assert_eq!(error.message(), "occ upgrade failed after the app update.");
    assert_eq!(
        crate::testing::headline(&rig.sent().last().unwrap().2),
        "occ upgrade failed after the app update. The apps may be half updated; check 'axiom aio status' and the Nextcloud log."
    );
}

#[test]
fn without_an_aio_backup_of_today_the_apps_wait() {
    let rig = rig();
    rig.marker(SATURDAY - 2 * 86_400);
    rig.run(None, false).unwrap();
    let sent = rig.sent();
    assert_eq!(sent[0].0, Level::Info, "V-157: the first night is no alert");
    assert_eq!(sent[0].1, "AXIOM app updates deferred");
    assert_eq!(
        crate::testing::headline(&sent[0].2),
        "The last confirmed AIO backup is from 2026-12-10, not from today. The Nextcloud apps were not updated; run 'axiom aio backup' first or wait for the next run."
    );
    assert!(!rig.calls().iter().any(|c| c.contains("occ")));
    std::fs::remove_file(rig.bench.paths.aio_success_file()).unwrap();
    rig.run(None, false).unwrap();
    assert!(
        rig.sent()[1]
            .2
            .starts_with("No confirmed AIO backup is recorded.")
    );
}

#[test]
fn a_busy_repository_defers_with_an_info() {
    let rig = rig();
    let held = rig
        .locks
        .repository("aio-borg", Mode::Shared)
        .unwrap()
        .unwrap();
    // the same process cannot take it twice; a second Locks object stands
    // for another AXIOM task
    drop(held);
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _other = other
        .repository("aio-borg", Mode::Exclusive)
        .unwrap()
        .unwrap();
    rig.run(None, false).unwrap();
    let sent = rig.sent();
    assert_eq!(
        (sent[0].0, sent[0].1.as_str()),
        (Level::Info, "AXIOM app updates deferred")
    );
}

#[test]
fn a_busy_maintenance_lock_is_a_failure() {
    let rig = rig();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _held = other.maintenance().unwrap().unwrap();
    let error = rig.run(None, false).unwrap_err();
    assert_eq!(
        error.message(),
        "Another AXIOM maintenance run is active; the Nextcloud app update was deferred."
    );
}

#[test]
fn now_ignores_the_weekday() {
    let mut rig = rig();
    rig.now = SATURDAY - 86_400; // Friday; the marker of "today" is stale
    rig.marker(rig.now - 60);
    rig.seq.base.route(LIST, Output::exited(0, "", ""));
    rig.run(Some(6), true).unwrap();
    assert!(
        rig.text
            .text()
            .contains("All Nextcloud apps are up to date.")
    );
}

#[test]
fn the_update_is_due_on_its_weekday_and_after_it_until_it_worked() {
    let day = |text: &str| text.parse::<jiff::civil::Date>().unwrap();
    // Saturday (6) 2026-12-12: due on the day, not when it worked today.
    assert!(is_due(day("2026-12-12"), 6, None));
    assert!(is_due(day("2026-12-12"), 6, Some(day("2026-12-05"))));
    assert!(!is_due(day("2026-12-12"), 6, Some(day("2026-12-12"))));
    // Sunday and Monday after a failed Saturday: still due.
    assert!(is_due(day("2026-12-13"), 6, Some(day("2026-12-05"))));
    assert!(is_due(day("2026-12-14"), 6, Some(day("2026-12-05"))));
    // It worked on Sunday: not due on Monday.
    assert!(!is_due(day("2026-12-14"), 6, Some(day("2026-12-13"))));
    // Midweek without a failure to catch up: not due.
    assert!(!is_due(day("2026-12-16"), 6, Some(day("2026-12-12"))));
    // Due again the next Saturday.
    assert!(is_due(day("2026-12-19"), 6, Some(day("2026-12-12"))));
}

#[test]
fn without_aio_there_are_no_apps_to_update() {
    // V-298: quiet at the end of the update run, an error by hand.
    let rig = rig();
    rig.bench.without_aio();
    rig.run(None, false).unwrap();
    let error = rig.run(None, true).unwrap_err();
    assert_eq!(error.message(), crate::aio::SWITCHED_OFF);
    assert!(rig.bench.notify.sent().is_empty());
}
