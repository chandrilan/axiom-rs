use super::*;
use crate::testing::{Bench, json_fixture};
use serde_json::json;
use std::fmt::Write as _;
#[test]
fn demo() {
    let b = Bench::new();
    let now = jiff::Timestamp::now().as_second() - 20;
    b.route(
        "docker ps -a --no-trunc --format json",
        &json_fixture("srv", "docker-ps-a-format-json.txt"),
    );
    b.route("ip -j addr show", r#"[{"ifname":"br-1","addr_info":[{"local":"172.20.0.1","prefixlen":16,"scope":"global"}]},{"ifname":"enp1","addr_info":[{"local":"2001:db8:0:2::1","prefixlen":64,"scope":"global"}]}]"#);
    b.route("df -P -B1 -- /", "h 1 400000000000 600000000000 40% /\n");
    let mut seed = 7u64;
    let mut rnd = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let found = stacks::parse(&json_fixture("srv", "docker-ps-a-format-json.txt")).unwrap();
    let ids: Vec<_> = found
        .keys()
        .filter(|k| !["caddy", "postgres", "mariadb"].contains(&k.as_str()))
        .cloned()
        .collect();
    println!("{ids:?}");
    for (n, id) in ids.iter().enumerate() {
        let mut t = String::new();
        for i in 0..(4000 / (n + 1)) as i64 {
            let at = now - 86400 + i * 86400 / (4000 / (n as i64 + 1));
            let (ip, uri, st, ua) = match rnd(20) {
                0 => ("203.0.113.66", "/.env", 404, "curl"),
                1 => ("203.0.113.5", "/x", 302, "Mozilla/5"),
                2 => ("203.0.113.8", "/robots.txt", 200, "Googlebot"),
                3 => ("192.0.2.7", "/api/a", 502, "Mozilla/5"),
                4..=9 => (
                    if rnd(3) == 0 {
                        "172.20.0.7"
                    } else {
                        "2001:db8:0:2::44"
                    },
                    "/api/assets/list",
                    200,
                    "Mozilla/5",
                ),
                10..=13 => ("203.0.113.9", "/remote.php/dav/files/x", 207, "Immich"),
                14 => (
                    "203.0.113.12",
                    "/_matrix/federation/v1/send/9",
                    200,
                    "Synapse",
                ),
                _ => ("203.0.113.44", "/photos", 200, "Mozilla/5"),
            };
            let loc = if st == 302 {
                json!({"Location":["https://a/?rd=x"]})
            } else {
                json!({})
            };
            writeln!(t, "{}", json!({"ts":at,"duration":(rnd(300)+5) as f64/1000.0,"size":rnd(200000),"status":st,"request":{"client_ip":ip,"method":"GET","uri":uri,"headers":{"User-Agent":[ua]}},"resp_headers":loc})).unwrap();
        }
        b.write(&format!("opt/caddy/log/{id}-access.log"), &t);
    }
    for d in 0..30i64 {
        let s = now - 86400 * d - 30000;
        let mut at = s;
        for (name, sec) in [
            ("preflight", 20),
            ("backup", 1700 + rnd(500) as i64),
            ("aio-backup", 900),
            ("updates", 400),
            ("cleanup", 60),
            ("reboot", 90),
        ] {
            at += sec;
            b.history.record(
                &b.logger,
                at,
                "step",
                None,
                &[
                    ("run", json!(format!("r{d}"))),
                    ("s", json!(name)),
                    ("st", json!(i32::from(d == 9 && name == "updates"))),
                    ("d", json!(sec)),
                ],
            );
        }
        for (p, u) in [("root", 400 - d), ("backup", 700 - 3 * d)] {
            b.history.record(
                &b.logger,
                at,
                "mnt",
                None,
                &[
                    ("p", json!(p)),
                    ("u", json!(u * 1_000_000_000)),
                    ("f", json!((1000 - u) * 1_000_000_000)),
                ],
            );
        }
    }
    b.write(
        "proc/meminfo",
        "MemTotal: 32000000 kB\nMemAvailable: 14000000 kB\n",
    );
    b.write("proc/stat", &format!("btime {}\n", now - 900_000));
    fsutil::create_private_dir(&b.paths.state_dir()).unwrap();
    let st = store::Store::open(&b.paths.state_dir().join("web.db")).unwrap();
    for i in 1..1500i64 {
        let mut v = vec![
            ("cpu".to_owned(), 8.0 + rnd(20) as f64),
            ("temp.disk".to_owned(), 35.0 + rnd(6) as f64),
            ("net.out".to_owned(), rnd(900_000) as f64),
            ("load".to_owned(), 0.8),
        ];
        for id in &ids {
            v.push((format!("mem:{id}"), 2e8 + rnd(90_000_000) as f64));
            v.push((format!("cpu:{id}"), rnd(9) as f64 / 3.0));
        }
        st.measure(now - i * 60, &v).unwrap();
    }
    let s = Settings {
        enabled: true,
        proxy: "caddy".into(),
        caddy_logs: vec!["/opt/caddy/log".into()],
        devices: BTreeMap::from([("192.0.2.7".into(), "Laptop".into())]),
        logs: BTreeMap::new(),
        ..Settings::default()
    };
    let zone = TimeZone::get("Europe/Berlin").unwrap();
    let t0 = std::time::Instant::now();
    for n in [now - 60, now] {
        update(&Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: Some(&b.history),
            settings: &s,
            hostname: "server",
            now: n,
            zone: &zone,
        })
        .unwrap();
    }
    println!("took {:?}", t0.elapsed());
    let out = Path::new("/tmp/claude-0/s/221229089329/scratchpad/live");
    fs::create_dir_all(out).unwrap();
    for e in fs::read_dir(dir(&b.paths)).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), out.join(e.file_name())).unwrap();
    }
}
