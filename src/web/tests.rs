use super::caddy::{Rules, follow, parse as parse_line, parse_live, stack_of};
use super::place::Places;
use super::stacks::{Found, links, parse as parse_ps};
use super::store::{Store, quantile};
use super::*;
use crate::testing::{Bench, json_fixture};
use serde_json::{Value, json};
use std::io::Write as _;

/// 2026-12-23 12:00 in Berlin.
const NOW: i64 = 1_798_023_600;
const PS: &str = "docker ps -a --no-trunc --format json";
const LOG: &str = "opt/caddy/log/authelia-access.log";

const FAR: &str = "203.0.113.9";
const FIREFOX: &str = "Mozilla/5.0 (X11; Linux)";

/// One bridge of Docker.
const IP: &str =
    r#"[{"ifname":"br-1","addr_info":[{"local":"172.20.0.1","prefixlen":16,"scope":"global"}]}]"#;

fn on() -> Settings {
    Settings {
        enabled: true,
        host: Some("axiom.example.org".to_owned()),
        unlock_days: 7,
        proxy: "caddy".to_owned(),
        caddy_logs: vec![PathBuf::from("/opt/caddy/log")],
        home: vec!["198.51.100.7".to_owned()],
        devices: BTreeMap::from([("192.0.2.7".to_owned(), "Laptop".to_owned())]),
        logs: BTreeMap::from([("blog".to_owned(), "wordpress-alpha".to_owned())]),
        countries: true,
        ports: Some(vec![22, 443]),
        line: [None, None],
    }
}

fn run(b: &Bench, settings: &Settings, now: i64) -> Result<()> {
    let zone = TimeZone::get("Europe/Berlin").unwrap();
    update(&Env {
        paths: &b.paths,
        runner: b.runner.as_ref(),
        logger: &b.logger,
        history: Some(&b.history),
        settings,
        hostname: "server",
        now,
        zone: &zone,
        fetch: &|_, _| Err(Error::failure("no network in tests")),
    })
}

fn data(b: &Bench) -> Value {
    serde_json::from_str(&b.read("var/lib/axiom/web/data.json")).unwrap()
}

fn parse(text: &[u8], stack: &str, settings: &Settings) -> Option<super::store::Request> {
    let places = Places::parse(IP);
    let rules = Rules {
        settings,
        places: &places,
    };
    parse_line(text, stack, &rules)
}

fn pair(source: &str, verdict: &str) -> (String, String) {
    (source.to_owned(), verdict.to_owned())
}

/// A line as Caddy writes it.
fn line(time: i64, ip: &str, uri: &str, status: u16, agent: &str) -> String {
    let location = if status == 302 {
        json!({"Location": ["https://auth.example.org/?rd=https%3A%2F%2Fx.example.org%2F&rm=GET"]})
    } else {
        json!({"Server": ["Caddy"]})
    };
    json!({
        "level": "info", "ts": time, "logger": "http.log.access.log0",
        "msg": "handled request",
        "request": {
            "remote_ip": ip, "remote_port": "4711", "client_ip": ip, "proto": "HTTP/2.0",
            "method": "GET", "host": "x.example.org", "uri": uri,
            "headers": {"User-Agent": [agent], "Cookie": ["REDACTED"]},
        },
        "bytes_read": 0, "user_id": "", "duration": 0.042, "size": 1000, "status": status,
        "resp_headers": location,
    })
    .to_string()
        + "\n"
}

fn found() -> Found {
    let stacks = parse_ps(&json_fixture("srv", "docker-ps-a-format-json.txt")).unwrap();
    Found {
        links: links(&stacks, "caddy"),
        stacks,
        details: BTreeMap::new(),
        problem: None,
    }
}

#[test]
fn the_live_view_shows_the_whole_path_and_the_user() {
    let settings = on();
    let places = Places::default();
    let rules = Rules {
        settings: &settings,
        places: &places,
    };
    let live = |uri: &str, status: u16, header: Option<&str>| {
        let mut entry: Value = serde_json::from_str(&line(NOW, FAR, uri, status, FIREFOX)).unwrap();
        if let Some(user) = header {
            entry["resp_headers"]["X-User-Id"] = json!([user]);
        }
        parse_live(entry.to_string().as_bytes(), "nextcloud-aio", &rules)
            .unwrap()
            .1
    };
    let seen = live(
        "/remote.php/dav/files/anna/Photos/2026/a%20b.jpg?x=1",
        207,
        None,
    );
    assert_eq!(
        seen.line,
        "GET /remote.php/dav/files/anna/Photos/2026/a%20b.jpg"
    );
    assert_eq!(seen.user, "anna");
    assert_eq!(live("/apps/files/", 200, Some("ben")).user, "ben");
    // A name nobody has proven is not shown.
    assert_eq!(live("/remote.php/dav/files/anna/", 401, None).user, "");
    // What opens a link by itself stays hidden.
    for (uri, shown) in [
        (
            "/index.php/s/AbCdEf123456/download",
            "/index.php/s/…/download",
        ),
        (
            "/public.php/dav/files/AbCdEf123456/x.pdf",
            "/public.php/dav/files/…/x.pdf",
        ),
        (
            "/lostpassword/reset/form/abc123/anna",
            "/lostpassword/reset/…/…/…",
        ),
    ] {
        assert_eq!(live(uri, 200, None).line, format!("GET {shown}"));
    }
}

#[test]
fn the_real_listing_becomes_projects_with_their_connections() {
    let found = found();
    assert!(found.stacks.contains_key("matrix"));
    // The finished helpers of AIO are no failure.
    assert_eq!(found.stacks["nextcloud-aio"].state(), "up");
    assert!(found.stacks["postgres"].is_store());
    assert!(!found.stacks["authelia"].is_store());
    // Nextcloud brings its own database and cache.
    let inner = &found.stacks["nextcloud-aio"].containers;
    let inner: Vec<&str> = inner
        .iter()
        .filter(|c| c.is_store())
        .map(|c| &*c.name)
        .collect();
    assert_eq!(inner, ["nextcloud-aio-database", "nextcloud-aio-redis"]);
    let has = |a: &str, b: &str, kind: &'static str| {
        found.links.contains(&(a.to_owned(), b.to_owned(), kind))
    };
    assert!(has("caddy", "matrix", "traffic"));
    assert!(has("matrix", "postgres", "needs"));
    // Here the database is in the network of its user, not the other way.
    assert!(has("wordpress-alpha", "mariadb", "needs"));
    assert!(!has("mariadb", "wordpress-alpha", "needs"));
}

#[test]
fn a_sick_or_missing_container_marks_its_project() {
    let ps = |name: &str, state: &str, status: &str| {
        json!({"Names": name, "State": state, "Status": status, "Image": "x/y", "Networks": "a",
            "Labels": "com.docker.compose.project=a,com.docker.compose.service=s"})
        .to_string()
            + "\n"
    };
    let state = |text: &str| parse_ps(text).unwrap()["a"].state();
    let good = ps("a1", "running", "Up 2 hours (healthy)");
    assert_eq!(state(&good), "up");
    assert_eq!(
        state(&(good.clone() + &ps("a2", "running", "Up 2 hours (unhealthy)"))),
        "part"
    );
    assert_eq!(
        state(&(good + &ps("a2", "exited", "Exited (1) now"))),
        "part"
    );
    assert_eq!(state(&ps("a1", "exited", "Exited (0) now")), "down");
    assert!(parse_ps("nginx running\n").is_err());
}

#[test]
fn requests_are_told_apart() {
    let settings = on();
    let read = |uri: &str, status: u16, ip: &str, agent: &str| {
        let text = line(NOW, ip, uri, status, agent);
        let r = parse(text.trim().as_bytes(), "x", &settings).unwrap();
        (r.source, r.verdict)
    };
    assert_eq!(read("/", 200, "192.0.2.7", FIREFOX), pair("device", "ok"));
    assert_eq!(read("/", 200, "10.0.0.5", FIREFOX), pair("home", "ok"));
    // A container that asks for a service by its public name.
    assert_eq!(read("/", 200, "172.20.0.5", "x"), pair("server", "ok"));
    assert_eq!(read("/", 200, FAR, FIREFOX), pair("browser", "ok"));
    assert_eq!(read("/", 302, FAR, FIREFOX), pair("browser", "login"));
    assert_eq!(
        read("/api", 502, FAR, "Immich_Android_2.4"),
        pair("app", "failed")
    );
    // The app closed the connection: nothing failed here.
    assert_eq!(read("/sync", 0, FAR, "Immich"), pair("app", "aborted"));
    assert_eq!(read("/sync", 499, FAR, "Immich"), pair("app", "aborted"));
    assert_eq!(read("/api", 401, FAR, "curl/8"), pair("other", "refused"));
    assert_eq!(
        read("/x", 404, FAR, "Googlebot/2.1"),
        pair("bot", "missing")
    );
    assert_eq!(read("/.env", 404, FAR, FIREFOX), pair("scanner", "refused"));
    // A page that exists is no attack.
    assert_eq!(
        read("/wp-login.php", 200, FAR, FIREFOX),
        pair("browser", "ok")
    );
    assert_eq!(
        read("/_matrix/federation/v1/send/1", 200, FAR, "Synapse/1.1"),
        pair("matrix", "ok")
    );
}

#[test]
fn requests_to_the_cockpit_are_counted_apart() {
    let text = line(NOW, "10.0.0.5", "/data.json", 200, FIREFOX);
    let stack = |host: &str| {
        let settings = Settings {
            host: Some(host.to_owned()),
            ..on()
        };
        parse(text.trim().as_bytes(), "x", &settings).unwrap().stack
    };
    // The log says x.example.org.
    assert_eq!(stack("x.example.org"), "cockpit");
    assert_eq!(stack("x.example.org:8443"), "cockpit");
    assert_eq!(stack("axiom.example.org"), "x");
}

#[test]
fn neither_queries_nor_secrets_in_paths_are_kept() {
    let shown = |uri: &str| {
        parse(
            line(NOW, "10.0.0.5", uri, 200, "x").trim().as_bytes(),
            "x",
            &on(),
        )
        .unwrap()
        .line
    };
    assert_eq!(shown("/login?token=hunter2"), "GET /login");
    assert_eq!(shown("/s/abcdefgh/download"), "GET /s/…/download");
    assert_eq!(shown("/share/xYz"), "GET /share/…");
    assert_eq!(shown("/reset/a1b2c3d4e5f6"), "GET /reset/…");
    assert_eq!(
        shown("/remote.php/dav/files/anna/Tax/2026.pdf"),
        "GET /remote.php/dav/files/…"
    );
    assert_eq!(
        shown("/_matrix/client/v3/rooms/!x:example.org"),
        "GET /_matrix/client/v3/…"
    );
    assert_eq!(shown("/"), "GET /");
}

#[test]
fn long_polls_say_nothing_about_answer_times() {
    let text = line(NOW, "10.0.0.5", "/_matrix/client/v3/sync?since=1", 200, "x");
    let r = parse(text.trim().as_bytes(), "x", &on()).unwrap();
    assert_eq!(r.ms, None);
    let text = line(NOW, "10.0.0.5", "/a", 200, "x");
    assert_eq!(
        parse(text.trim().as_bytes(), "x", &on()).unwrap().ms,
        Some(42)
    );
}

#[test]
fn a_log_finds_its_project() {
    let found = found();
    let of = |log: &str| stack_of(log, &on(), &found);
    assert_eq!(of("blog").as_deref(), Some("wordpress-alpha"));
    assert_eq!(of("vaultwarden").as_deref(), Some("vaultwarden"));
    assert_eq!(of("matrix-element").as_deref(), Some("matrix"));
    assert_eq!(of("synapse").as_deref(), Some("matrix"));
    assert_eq!(of("nextcloud").as_deref(), Some("nextcloud-aio"));
    assert_eq!(of("stranger"), None);
}

#[test]
fn a_log_is_read_once_also_over_a_rotation() {
    let b = Bench::new();
    let settings = on();
    let zone = TimeZone::UTC;
    let env = Env {
        paths: &b.paths,
        runner: b.runner.as_ref(),
        logger: &b.logger,
        history: None,
        settings: &settings,
        hostname: "server",
        now: NOW,
        zone: &zone,
        fetch: &|_, _| Err(Error::failure("no network in tests")),
    };
    let store = Store::open(&b.dir.path().join("web.db")).unwrap();
    let found = found();
    let count = || -> i64 {
        store
            .db
            .query_row("SELECT COUNT(*) FROM req", [], |r| r.get(0))
            .unwrap()
    };
    let one = line(NOW, "10.0.0.5", "/", 200, "x");
    // The second line is not finished yet.
    let file = b.write(LOG, &format!("{one}{}", &one[..40]));
    assert_eq!(
        follow(&env, &store, &found, &Places::default())
            .unwrap()
            .lines,
        1
    );
    assert_eq!(
        follow(&env, &store, &found, &Places::default())
            .unwrap()
            .lines,
        0
    );
    let mut open = fs::OpenOptions::new().append(true).open(&file).unwrap();
    write!(open, "{}{one}", &one[40..]).unwrap();
    // Rotated before the next run, and already new lines in the new file.
    fs::rename(
        &file,
        b.dir
            .path()
            .join("opt/caddy/log/authelia-access-2026-12-23T12-00-00.000.log"),
    )
    .unwrap();
    b.write(LOG, &format!("{one}not json\n"));
    let outcome = follow(&env, &store, &found, &Places::default()).unwrap();
    assert_eq!((outcome.lines, outcome.unread, outcome.logs), (3, 1, 1));
    assert_eq!(count(), 4);
    assert_eq!(
        follow(&env, &store, &found, &Places::default())
            .unwrap()
            .lines,
        0
    );
    // Emptied in place: from the start again.
    fs::write(&file, &one).unwrap();
    assert_eq!(
        follow(&env, &store, &found, &Places::default())
            .unwrap()
            .lines,
        1
    );
}

#[test]
fn old_logs_are_read_once_and_nothing_counts_twice() {
    const DAY: i64 = 86_400;
    let gz = |text: &str| {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        out.write_all(text.as_bytes()).unwrap();
        out.finish().unwrap()
    };
    let hours = |from: i64, until: i64| -> String {
        (from..until)
            .map(|h| {
                line(
                    NOW - h * 3600,
                    FAR,
                    "/old",
                    if h % 7 == 0 { 502 } else { 200 },
                    "x",
                )
            })
            .rev()
            .collect()
    };
    let b = Bench::new();
    b.route(PS, &json_fixture("srv", "docker-ps-a-format-json.txt"));
    let folder = b.dir.path().join("opt/caddy/log");
    b.write(LOG, &hours(0, 30));
    run(&b, &on(), NOW).unwrap();
    // Read while it was live, then rotated and packed: known already.
    fs::write(
        folder.join("authelia-access-2026-12-23T11-00-00.000.log.gz"),
        gz(&hours(0, 30)),
    )
    .unwrap();
    fs::remove_file(b.dir.path().join(LOG)).unwrap();
    b.write(LOG, "");
    // From before the cockpit; the two share a day.
    fs::write(
        folder.join("authelia-access-2026-12-22T05-00-00.000.log.gz"),
        gz(&hours(30, 480)),
    )
    .unwrap();
    b.write(
        "opt/caddy/log/authelia-access-2026-12-03T11-00-00.000.log",
        &hours(480, 2300),
    );
    // Broken for good: named once, then left alone.
    let broken = folder.join("authelia-access-2026-09-01T00-00-00.000.log.gz");
    fs::write(&broken, &gz(&hours(2300, 2400))[..200]).unwrap();
    fs::File::options()
        .write(true)
        .open(&broken)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    for minute in 1..=30 {
        run(&b, &on(), NOW + minute * 60).unwrap();
    }
    let store = Store::open(&b.dir.path().join("var/lib/axiom/web.db")).unwrap();
    let number = |sql: &str| -> i64 { store.db.query_row(sql, [], |r| r.get(0)).unwrap() };
    let mut all: Vec<_> = pack::packed_days(&store)
        .unwrap()
        .into_iter()
        .chain(pack::fresh_days(&store).unwrap())
        .flat_map(|day| pack::whole_day(&store, day).unwrap())
        .collect();
    all.sort_by_key(|r| r.time);
    let times: Vec<i64> = all.iter().map(|r| r.time).collect();
    let wanted: Vec<i64> = (0..2300).rev().map(|h| NOW - h * 3600).collect();
    assert_eq!(times, wanted);
    // The sums per day follow, the old addresses are shortened.
    assert_eq!(number("SELECT SUM(n) FROM daily"), 2300);
    assert_eq!(number("SELECT SUM(failed) FROM daily"), 2300 / 7 + 1);
    assert_eq!(all[0].ip, "203.0.113.0");
    assert_eq!(all[2299].ip, FAR);
    assert_eq!(number("SELECT COUNT(*) FROM pos"), 5);
    // The search has the whole of a day that two files share.
    let shared = (NOW - 480 * 3600) / DAY * DAY;
    let file = fs::read(search::dir(&b.paths).join(format!("{shared}p"))).unwrap();
    assert_eq!(pack::unpack_requests(&file).unwrap().len(), 24);
}

#[test]
fn nothing_is_deleted_and_days_and_hours_are_summed_up() {
    let b = Bench::new();
    b.route(PS, &json_fixture("srv", "docker-ps-a-format-json.txt"));
    b.write(LOG, &line(NOW, "203.0.113.9", "/", 200, "x"));
    run(&b, &on(), NOW).unwrap();
    let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
    let count = |table: &str| -> i64 {
        store
            .db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!((count("req"), count("agg")), (1, 1));
    // Years later everything is still there, also after a run.
    let later = NOW + 800 * 86_400;
    b.write(
        LOG,
        &(line(NOW, "203.0.113.9", "/", 200, "x")
            + &line(later - 60, "203.0.113.9", "/", 502, "x")),
    );
    run(&b, &on(), later).unwrap();
    // The old day is packed now, the address of the stranger shortened.
    assert_eq!((count("req"), count("daily")), (1, 2));
    let day = NOW - NOW.rem_euclid(86_400);
    let old = super::pack::requests(&store, day).unwrap();
    assert_eq!((old.len(), &*old[0].ip), (1, "203.0.113.0"));
    let long: Value =
        serde_json::from_slice(&fs::read(b.paths.state_dir().join("web/long.json")).unwrap())
            .unwrap();
    // Local midnight, project, not the server itself, requests, failed.
    let first = &long["days"][0];
    assert_eq!(
        first[0].as_i64().unwrap(),
        NOW - (NOW + 3600).rem_euclid(86_400)
    );
    assert_eq!(
        (&first[2], &first[3], &first[4]),
        (&json!(0), &json!(1), &json!(0))
    );
    assert_eq!(long["days"][1][4], 1);
    // A day that is not over yet is calculated again.
    let zone = TimeZone::UTC;
    let hour = NOW - NOW.rem_euclid(86_400) + 900 * 86_400;
    for (at, v) in [(hour + 60, 10.0), (hour + 120, 30.0)] {
        store.measure(at, &[("cpu".to_owned(), v)]).unwrap();
        store.summarize(at, &zone, true).unwrap();
    }
    let sum: (f64, f64, f64) = store
        .db
        .query_row(
            "SELECT avg, low, high FROM dayline WHERE k = 'cpu' AND t = ?1",
            [hour],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(format!("{sum:?}"), "(20.0, 10.0, 30.0)");
}

#[test]
fn a_day_is_compared_with_the_same_hours_before_and_errors_are_grouped() {
    let b = Bench::new();
    b.route(PS, &json_fixture("srv", "docker-ps-a-format-json.txt"));
    let day = 86_400;
    let at = |t: i64, status| line(t, "203.0.113.9", "/a", status, "x");
    b.write(
        LOG,
        &(at(NOW - 2 * day, 200)
            + &at(NOW - day - 600, 200)
            // After the same time of yesterday: belongs to today.
            + &at(NOW - day + 600, 502)
            + &at(NOW - 900, 502)
            + &at(NOW - 600, 200)
            + &at(NOW - 500, 200)),
    );
    run(&b, &on(), NOW).unwrap();
    let traffic = &data(&b)["traffic"];
    let before = traffic["before"].as_object().unwrap();
    // A week ago nothing was recorded: no comparison, not a zero.
    assert_eq!(before.keys().collect::<Vec<_>>(), ["day"]);
    assert_eq!(before["day"][0][2], 1);
    let error = &traffic["errors"][0];
    assert_eq!(
        (&error[2], &error[3], &error[4], &error[5]),
        (
            &json!(502),
            &json!(2),
            &json!(NOW - day + 600),
            &json!(NOW - 900)
        )
    );
    assert_eq!(traffic["slowest"][0][3], 4);
}

#[test]
fn a_newer_database_is_left_alone() {
    let b = Bench::new();
    let file = b.dir.path().join("web.db");
    let store = Store::open(&file).unwrap();
    store.db.pragma_update(None, "user_version", 9).unwrap();
    assert!(Store::open(&file).is_err());
}

/// The copy for the backup is complete although the database is in use.
#[test]
fn the_backup_gets_copies_of_the_databases() {
    let b = Bench::new();
    let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
    for at in 1..=2 {
        store.measure(at, &[("cpu".to_owned(), 1.0)]).unwrap();
        store::copies(&b.paths, &b.logger);
        let copy = b.paths.state_dir().join("web.db.copy");
        let n: i64 = rusqlite::Connection::open(&copy)
            .unwrap()
            .query_row("SELECT COUNT(*) FROM sample", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, at);
        let mode = fs::metadata(&copy).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert!(b.paths.state_dir().join("history.db.copy").exists());
}

#[test]
fn quantiles_are_read_from_classes() {
    let mut counts = [0; 12];
    assert_eq!(quantile(&counts, 50), None);
    counts[3] = 90; // 20 to 50 ms
    counts[7] = 10; // 500 to 1000 ms
    assert_eq!(quantile(&counts, 50), Some(36));
    assert_eq!(quantile(&counts, 95), Some(750));
}

/// Gives `matrix-synapse` a process and its cgroup: the answer to the
/// inspect call that the run before this one has asked.
fn one_running_container(b: &Bench) {
    let asked = b
        .runner
        .calls()
        .into_iter()
        .find(|c| c.program == "docker" && c.args.first().is_some_and(|a| a == "inspect"))
        .expect("a run has asked Docker about the containers");
    b.route(
        &asked.display(),
        "/matrix-synapse|abc|7|0|false|2026-12-10T00:00:00Z|bridge|\n",
    );
    let group = "system.slice/docker-abc.scope";
    b.write("proc/7/cgroup", &format!("0::/{group}\n"));
    for (file, content) in [
        ("cpu.stat", "usage_usec 5000000\n"),
        ("memory.current", "1073741824\n"),
        ("memory.stat", "inactive_file 0\n"),
        ("memory.swap.current", "4096\n"),
        ("io.stat", "8:0 rbytes=4096 wbytes=8192 rios=1 wios=2\n"),
    ] {
        b.write(&format!("sys/fs/cgroup/{group}/{file}"), content);
    }
}

#[test]
fn an_update_writes_page_and_data_for_the_web_server() {
    let b = Bench::new();
    b.route(PS, &json_fixture("srv", "docker-ps-a-format-json.txt"));
    b.route("df -P -B1 -- /", "h 1 400 600 40% /\n");
    b.write("proc/meminfo", "MemTotal: 1000 kB\nMemAvailable: 400 kB\n");
    b.write(
        LOG,
        &(line(NOW - 30, "192.0.2.7", "/a?x=secret", 200, "x")
            + &line(NOW - 20, "203.0.113.77", "/.env", 404, "x")),
    );
    b.history.record(
        &b.logger,
        NOW - 100,
        "step",
        None,
        &[
            ("run", json!("r")),
            ("s", json!("backup")),
            ("st", json!(0)),
            ("d", json!(60)),
        ],
    );
    run(&b, &on(), NOW - 60).unwrap();
    one_running_container(&b);
    run(&b, &on(), NOW).unwrap();
    let data = data(&b);
    assert_eq!(data["offset"], "+01:00");
    assert_eq!(data["disks"][0]["used"], 400);
    assert_eq!(data["disks"][0]["full_in"], Value::Null);
    // Not mounted: unknown, not the numbers of the disk below.
    assert_eq!(data["disks"][2]["used"], Value::Null);
    assert_eq!(
        data["nights"][0],
        json!(["r", "backup", 0, NOW - 160, NOW - 100])
    );
    let traffic = &data["traffic"];
    assert_eq!(traffic["addresses"], 2);
    assert_eq!(traffic["tail"][1][2], "Laptop");
    assert_eq!(traffic["guests"][0][0], "203.0.113.77");
    assert_eq!(traffic["guests"][0][6], json!(["GET /.env"]));
    let newest = data["measured"]["now"].as_array().unwrap();
    assert!(newest.contains(&json!(["mem:matrix", 1_073_741_824.0])));
    assert!(newest.contains(&json!(["mem.used", 614_400.0])));
    assert!(!data.to_string().contains("secret"));
    let dir = b.dir.path().join("var/lib/axiom/web");
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o755);
    assert_eq!(mode(&dir.join("data.json")), 0o644);
    assert_eq!(mode(&dir.join("index.html")), 0o644);
    assert_eq!(mode(&b.dir.path().join("var/lib/axiom/web.db")), 0o600);
    let (strange, _) = crate::registry::unknown_in_state_dir(&b.paths);
    assert!(strange.is_empty(), "{strange:?}");
}

#[test]
fn a_maintenance_run_keeps_the_page_fresh_without_a_viewer() {
    let b = Bench::new();
    // The second lock is in use and nobody looks.
    b.write("var/lib/axiom/web-gate.json", "{}");
    b.write("var/lib/axiom/web/data.json", "{}");
    let zone = TimeZone::UTC;
    let settings = on();
    let env = Env {
        paths: &b.paths,
        runner: b.runner.as_ref(),
        logger: &b.logger,
        history: None,
        settings: &settings,
        hostname: "server",
        now: NOW,
        zone: &zone,
        fetch: &|_, _| Err(Error::failure("no network in tests")),
    };
    let store = Store::open(&b.dir.path().join("web.db")).unwrap();
    store
        .put("page-made", &format!("{NOW} {}", env!("CARGO_PKG_VERSION")))
        .unwrap();
    let dir = b.dir.path().join("var/lib/axiom/web");
    let due = || super::page_due(&env, &dir, &store, false);
    let locks = crate::lock::Locks::open(b.paths.lock_dir()).unwrap();
    let held = locks.maintenance().unwrap();
    assert!(due());
    drop(held);
    assert!(!due());
}

/// V-629: a wake newer than the page makes the next run write it first.
#[test]
fn a_wake_counts_until_the_page_is_made_again() {
    let b = Bench::new();
    b.write("run/axiom-gate/wake", "");
    b.write("run/axiom-gate/look", "");
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    let store = Store::open(&b.dir.path().join("web.db")).unwrap();
    assert!(super::woken(&b.paths, &store, now));
    store.put("page-made", &format!("{} 1", now - 300)).unwrap();
    assert!(super::woken(&b.paths, &store, now));
    store.put("page-made", &format!("{} 1", now + 1)).unwrap();
    assert!(!super::woken(&b.paths, &store, now));
    // Nobody looks any more: nobody waits.
    store.put("page-made", &format!("{} 1", now - 300)).unwrap();
    assert!(!super::woken(&b.paths, &store, now + 600));
}

#[test]
fn a_machine_that_answers_nothing_still_gets_a_page() {
    let b = Bench::new();
    run(&b, &on(), NOW).unwrap();
    let data = data(&b);
    assert!(data["map"]["problem"].is_string());
    assert_eq!(data["map"]["stacks"], json!([]));
}

#[test]
fn the_table_is_checked() {
    let read = |text: &str| settings(&text.parse().unwrap(), "config.toml");
    assert_eq!(read("").unwrap(), Settings::default());
    assert!(!read("[web]\n").unwrap().enabled);
    let full = read(
        "[web]\nenabled = true\nhost = \"axiom.example.org\"\ncaddy_logs = [\"/opt/caddy/log\"]\nhome = [\"198.51.100.7\"]\ndevices = { \"192.0.2.7\" = \"Laptop\" }\nlogs = { blog = \"wordpress-alpha\" }\nports = [22, 443]\n",
    )
    .unwrap();
    assert_eq!(full, on());
    for (text, part) in [
        ("web = 1\n", "must be a table"),
        ("[web]\nenabled = \"yes\"\n", "enabled"),
        ("[web]\nhost = \"https://x\"\n", "without https"),
        ("[web]\nunlock_days = 0\n", "unlock_days"),
        ("[web]\nport = 1\n", "unknown key port"),
        ("[web]\nports = [70000]\n", "port numbers"),
        ("[web]\ncaddy_logs = [\"log\"]\n", "absolute"),
        ("[web]\nhome = [\"here\"]\n", "home must hold"),
        ("[web]\ndevices = { laptop = \"x\" }\n", "no IP address"),
        ("[web]\nlogs = { a = 1 }\n", "web.logs"),
    ] {
        let error = read(text).unwrap_err();
        assert!(error.message().contains(part), "{}", error.message());
    }
}

/// The page may load nothing from elsewhere; the web server forbids it too.
#[test]
fn the_page_is_complete_in_itself() {
    for (name, bytes) in ASSETS {
        assert!(!bytes.is_empty(), "{name} is empty");
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        for bad in [
            "src=\"http",
            "url(http",
            "@import",
            "fetch(\"http",
            "innerHTML",
            "style=\"",
        ] {
            assert!(!text.contains(bad), "{name} contains {bad}");
        }
    }
}

/// Invented data for every page of the cockpit; `make page` opens the result
/// in a real browser (V-372). Without `AXIOM_PAGE_DIR` only the data is built.
#[test]
#[allow(clippy::too_many_lines)] // one long list of data
fn the_page_for_the_browser() {
    const DAY: i64 = 86_400;
    let target = std::env::var_os("AXIOM_PAGE_DIR").map(PathBuf::from);
    // The page compares the data with the clock of the browser.
    let now = target.as_ref().map_or(NOW, |_| {
        jiff::Timestamp::now().as_second().div_euclid(60) * 60
    });
    let b = Bench::new();
    // The second lock is in use (V-775).
    b.write(
        super::gate::secret_file(&b.paths)
            .strip_prefix(b.paths.root())
            .unwrap()
            .to_str()
            .unwrap(),
        "",
    );
    // Somebody has a page open, or it would be made every ten minutes only.
    b.write("run/axiom-gate/look", "");
    b.route(PS, &json_fixture("srv", "docker-ps-a-format-json.txt"));
    b.route(
        "df -P -B1 -- /",
        "h 1 400000000000 600000000000 40% /\nx 1 4 6 40% /\n",
    );
    b.route("ip -j addr show", IP);
    b.write("proc/meminfo", "MemTotal: 1000 kB\nMemAvailable: 400 kB\n");
    b.write("proc/stat", &format!("btime {}\n", now - 5 * DAY));
    b.write("proc/uptime", "432000.0 1.0\n");
    b.write(
        "etc/axiom/services.toml",
        "[[service]]\nname = \"matrix\"\ncompose = \"/opt/docker/matrix/docker-compose.yml\"\npaths = [\"/opt/docker/matrix\"]\n[[service]]\nname = \"blog\"\ncompose = \"/opt/docker/blog/docker-compose.yml\"\npaths = [\"/opt/docker/blog\"]\n",
    );
    // V-786: two services in the one archive, so that the copies are drawn.
    b.write("etc/axiom/config.toml", "HOSTNAME = \"srv\"\n");
    b.write(
        "var/lib/axiom/last-successful-aio-backup",
        &format!("timestamp={}\n", now - 8 * 3600),
    );
    b.write("opt/docker/matrix/data", "x");
    b.write("opt/docker/blog/data", "x");
    b.write(
        "var/lib/axiom/last-backup-archives",
        &format!("format=1\nblog\t{0}\nmatrix\t{0}\n", now - 8 * 3600),
    );
    let sources = [
        ("192.0.2.7", "/", 200, FIREFOX),
        ("10.0.0.5", "/photos", 200, "Immich_Android_2.4"),
        ("172.20.0.5", "/health", 200, "curl/8"),
        (FAR, "/.env", 404, FIREFOX),
        (FAR, "/", 302, FIREFOX),
        ("203.0.113.77", "/api", 502, "Immich_Android_2.4"),
    ];
    let mut requests: Vec<(i64, String)> = (0..600)
        .flat_map(|n| {
            let at = now - 5 - n * 290;
            let (ip, uri, status, agent) = sources[usize::try_from(n).unwrap() % sources.len()];
            [(at, line(at, ip, uri, status, agent))]
        })
        .collect();
    requests.sort_by_key(|r| r.0);
    b.write(LOG, &requests.into_iter().map(|r| r.1).collect::<String>());
    let note = |at: i64, kind: &str, fields: &[(&str, Value)]| {
        b.history.try_record(at, kind, None, fields).unwrap();
    };
    for night in (0..6).rev() {
        let start = now - 8 * 3600 - night * DAY;
        let run = json!(format!("run{night}"));
        let mut at = start;
        for (step, took) in [("pull", 90), ("backup", 1500), ("updates", 400)] {
            at += took;
            let status = i32::from(night == 2 && step == "updates");
            note(
                at,
                "step",
                &[
                    ("run", run.clone()),
                    ("s", json!(step)),
                    ("st", json!(status)),
                    ("d", json!(took)),
                ],
            );
        }
        for (after, what) in [(200, "stop"), (900, "start")] {
            note(
                start + after,
                "svc",
                &[("n", json!("matrix")), ("st", json!(what))],
            );
        }
        let sizes = [
            ("o", 9_000_000_000_i64),
            ("c", 5_000_000_000),
            ("w", 70_000_000),
            ("f", 4000),
            ("d", 600),
        ];
        let mut fields = vec![("n", json!(""))];
        fields.extend(sizes.map(|(k, v)| (k, json!(v + night * 1000))));
        note(start + 850, "arc", &fields);
        // Nextcloud AIO has an archive of its own (V-786).
        fields[0] = ("n", json!(crate::aio::control::PROJECT));
        note(start + 900, "arc", &fields);
        note(at + 300, "offg", &[("st", json!("ok"))]);
        note(at + 900, "pip", &[("st", json!("ok"))]);
        note(
            at,
            "mnt",
            &[
                ("p", json!("root")),
                ("u", json!(400_000 + (6 - night) * 900)),
                ("f", json!(600_000)),
            ],
        );
    }
    // V-773: an action that failed.
    let wish = [("what", "restart"), ("key", "blog"), ("by", "anna")];
    let mut wish = wish.map(|(k, v)| (k, json!(v))).to_vec();
    wish.push(("why", json!("port 8080 is in use")));
    note(now - 600, "action", &wish);
    // A mirror of two disks, so that the page has one to show.
    b.route(
        "findmnt -J -l -t btrfs -o TARGET,UUID",
        "{\"filesystems\":[{\"target\":\"/mnt/data-raid\",\"uuid\":\"0a1b\"}]}",
    );
    let member = |id: u64, disk: &str| {
        json!({"device": format!("/dev/{disk}"), "devid": id, "write_io_errs": 0, "read_io_errs": 0,
            "flush_io_errs": 0, "corruption_errs": 0, "generation_errs": 0})
    };
    b.route(
        "btrfs --format json device stats /mnt/data-raid",
        &json!({"__header": {"version": "1"}, "device-stats": [member(1, "sdb"), member(2, "sdc")]})
            .to_string(),
    );
    b.route(
        &format!("systemctl {}", crate::failedunits::ALL.join(" ")),
        &json!([{"unit": "docker.service", "load": "loaded", "active": "active", "sub": "running", "description": "Docker"}, {"unit": "old.service", "load": "loaded", "active": "failed", "sub": "failed", "description": "Old job"}, {"unit": "fstrim.service", "load": "loaded", "active": "inactive", "sub": "dead", "description": "Discard unused blocks"}]).to_string(),
    );
    b.route(
        "df -P -B1 -- /mnt/data-raid",
        "h 1 4000000000000 4000000000000 40% /\nx 1600000000000 2400000000000 4000000000000 40% /\n",
    );
    b.write("sys/fs/btrfs/0a1b/allocation/data/raid1/total_bytes", "1\n");
    // A scrub that repaired something: its error summary is text, and the
    // map once showed "NaN errors" for it.
    b.route(
        "btrfs scrub status /mnt/data-raid",
        "UUID: 0a1b\nScrub started:    Sun Dec 27 12:17:00 2026\nStatus:           finished\nError summary:    super=3 verify=404 csum=461\n  Corrected:      865\n  Uncorrectable:  0\n",
    );
    for disk in ["sdb", "sdc"] {
        b.write(&format!("dev/{disk}"), "");
        b.write(
            &format!("sys/class/block/{disk}/device/model"),
            "Disk 4TB\n",
        );
    }
    b.write(
        "sys/fs/btrfs/0a1b/devinfo/2/error_stats",
        "write_errs 0\nread_errs 0\nflush_errs 0\ncorruption_errs 3\ngeneration_errs 0\n",
    );
    b.write("sys/fs/btrfs/0a1b/devices/sdb/size", "7814037168\n");
    b.write("sys/fs/btrfs/0a1b/devices/sdc/size", "7814037168\n");
    b.write(
        "sys/fs/btrfs/0a1b/allocation/data/disk_used",
        "1180000000000\n",
    );
    fs::create_dir_all(b.paths.state_dir()).unwrap();
    let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
    let idle = json!({"at": now, "volumes": [["blog_data", "blog", 3_000_000_000_u64]],
        "images": [[["x/old:1"], "sha256:0123456789abcdef", 900_000_000], [[], "sha256:fedcba9876543210", 5_000_000]]});
    store.put("unused", &idle.to_string()).unwrap();
    // V-733: for the browser an hour of every curve, so that each card is
    // drawn and looked at.
    if target.is_some() {
        curves_of_an_hour(&store, now);
    }
    for ago in [3, 2, 1, 0] {
        databases::pretend(&b, "postgres", 1_000_000 - ago * 2400);
        // The clock of the page is the real one: without this the value kept
        // for five minutes would be the first one, in some minutes of the hour.
        store.put("kept:databases", "").unwrap();
        run(&b, &on(), now - ago * 60).unwrap();
        if ago == 3 {
            one_running_container(&b);
        }
    }
    let data = data(&b);
    let work = data["databases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["container"] == "postgres");
    assert_eq!(work.unwrap()["rate"], 40.0);
    assert_eq!(data["unused"], idle);
    assert_eq!(data["gate"], true);
    assert_eq!(
        data["failed"],
        json!([[now - 600, "restart", "blog", "port 8080 is in use"]])
    );
    assert_eq!(
        (&data["raid"][0]["id"], &data["raid"][0]["state"]),
        (&json!("data"), &json!("UU"))
    );
    assert_eq!(data["raid"][0]["disks"][1]["model"], "Disk 4TB");
    assert_eq!(data["units"][0][0], "old");
    let pool = &data["pools"][0];
    assert_eq!(pool["size"], 8_001_574_060_032_u64);
    assert_eq!(pool["used"], 1_180_000_000_000_u64);
    assert_eq!(pool["disks"][1]["checksum"], 3);
    assert_eq!(pool["disks"][1]["model"], "Disk 4TB");
    assert_eq!(
        (&pool["unmirrored"], &pool["doing"]),
        (&json!(false), &Value::Null)
    );
    assert_eq!(
        (&pool["id"], &pool["level"], &pool["scrub"]["state"]),
        (&json!("data"), &json!("raid1"), &json!("finished"))
    );
    assert_eq!(data["backups"]["away"].as_array().unwrap().len(), 6);
    assert_eq!(data["fetches"].as_array().unwrap().len(), 6);
    assert_eq!(data["nights"].as_array().unwrap().len(), 18);
    assert!(data["traffic"]["flows"].as_array().unwrap().len() >= 5);
    let Some(target) = target else {
        return;
    };
    fs::create_dir_all(&target).unwrap();
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/web");
    for folder in [b.paths.state_dir().join("web"), assets] {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            // The files of the processes are fetched only for a moment.
            if entry.file_type().unwrap().is_dir() {
                continue;
            }
            fs::copy(entry.path(), target.join(entry.file_name())).unwrap();
        }
    }
}

/// Invented values for every curve of the resources.
fn curves_of_an_hour(store: &Store, now: i64) {
    let mut keys: Vec<String> = [
        "cpu",
        "iowait",
        "mem.used",
        "mem.cache",
        "mem.all",
        "swap.used",
        "load",
        "psi.cpu",
        "psi.mem",
        "psi.io",
        "disk.read",
        "disk.write",
        "net.in",
        "net.out",
        "temp.cpu",
        "temp.disk",
        "temp.board",
        "fan.case",
    ]
    .map(str::to_owned)
    .to_vec();
    for place in ["internet", "home", "vpn"] {
        keys.extend(["in", "out"].map(|way| format!("net.{place}.{way}")));
    }
    for volume in ["system", "data", "backup"] {
        keys.extend(
            ["read", "write", "busy", "time", "queue", "await"]
                .map(|what| format!("vol.{what}.{volume}")),
        );
        keys.push(format!("use.{volume}"));
    }
    keys.extend(
        ["cpu", "mem", "swap", "io", "net", "rx", "tx", "psi"].map(|k| format!("c.{k}:app")),
    );
    let values: Vec<(String, f64)> = keys.into_iter().map(|k| (k, 12.0)).collect();
    for minute in 4..60 {
        store.measure(now - minute * 60, &values).unwrap();
    }
}

/// V-631: the sums per hour say what the single requests say, also for those
/// that were there before the sums.
#[test]
fn the_sums_per_hour_follow_the_requests() {
    let b = Bench::new();
    let file = b.dir.path().join("web.db");
    let store = Store::open(&file).unwrap();
    let request = |time: i64, source: &str, verdict: &str| super::store::Request {
        time,
        stack: "blog".to_owned(),
        source: source.to_owned(),
        who: String::new(),
        ip: FAR.to_owned(),
        program: String::new(),
        verdict: verdict.to_owned(),
        line: "GET /x".to_owned(),
        status: 200,
        ms: None,
        bytes: 1,
        up: 0,
    };
    let list = [
        request(NOW, "scanner", "failed"),
        request(NOW + 1, "browser", "ok"),
        request(NOW + 2, "server", "ok"),
    ];
    store.add(&list, "f", 1, 1).unwrap();
    let sums = |store: &Store| {
        let one = |sql: &str| super::view::rows(store, sql, &[], 3).unwrap();
        (
            one("SELECT SUM(n), SUM(failed), SUM(scanner) FROM hits"),
            one("SELECT ip, line, n FROM tries"),
        )
    };
    let added = sums(&store);
    assert_eq!(added.0, [[json!(2), json!(1), json!(1)]]);
    assert_eq!(added.1, [[json!(FAR), json!("GET /x"), json!(1)]]);
    store
        .db
        .execute_batch("DROP TABLE hits; DROP TABLE tries;")
        .unwrap();
    drop(store);
    assert_eq!(sums(&Store::open(&file).unwrap()), added);
}

/// V-672: what came in and went out is summed by service and side; the server
/// asking itself is left out.
#[test]
fn volume_is_summed_by_service_and_side() {
    let b = Bench::new();
    let store = Store::open(&b.dir.path().join("web.db")).unwrap();
    let request = |source: &str, up: u64, bytes: u64| super::store::Request {
        time: NOW,
        stack: "blog".to_owned(),
        source: source.to_owned(),
        who: String::new(),
        ip: FAR.to_owned(),
        program: String::new(),
        verdict: "ok".to_owned(),
        line: "PUT /x".to_owned(),
        status: 200,
        ms: None,
        bytes,
        up,
    };
    let list = [
        request("browser", 10, 100),
        request("app", 1, 2),
        request("device", 5, 7),
        request("server", 1000, 1000),
    ];
    store.add(&list, "f", 1, 1).unwrap();
    let sums = super::view::rows(
        &store,
        "SELECT side, received, sent FROM volume ORDER BY side",
        &[],
        3,
    )
    .unwrap();
    assert_eq!(
        sums,
        [
            [json!("home"), json!(5), json!(7)],
            [json!("internet"), json!(11), json!(102)],
        ]
    );
}
