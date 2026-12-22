//! Tests of the `DynDNS` update, with the network replayed.

use super::*;
use crate::aio::tests::idle_routes;
use crate::exec::{RoutedRunner, Runner};
use crate::record::Facts;
use crate::testing::Bench;
use jiff::tz::TimeZone;
use std::sync::Mutex;

const NOW: i64 = 1_796_000_000;
const V4: &str = "93.184.216.34";
const V6: &str = "2001:db8::5";
const FRITZ: &str = "igdupnp/control/WANIPConn1";
const SOAP: &str =
    "<s:Envelope><NewExternalIPAddress>93.184.216.34</NewExternalIPAddress></s:Envelope>";

/// Answers curl and ip by a part of the command line (later answers win),
/// everything else goes to the routed runner.
struct Net {
    base: RoutedRunner,
    replies: Mutex<Vec<(String, Output)>>,
    calls: Mutex<Vec<String>>,
    stdin: Mutex<Vec<String>>,
}

impl Net {
    fn new() -> Self {
        let net = Self {
            base: RoutedRunner::new(),
            replies: Mutex::new(Vec::new()),
            calls: Mutex::new(Vec::new()),
            stdin: Mutex::new(Vec::new()),
        };
        idle_routes(&net.base);
        net.on(FRITZ, 0, SOAP);
        net.on(
            "ip -j -6 addr",
            0,
            &ip_json(&[("2001:db8::5", ""), ("2001:db8::99", "temporary")]),
        );
        net.on("ipv4.icanhazip.com", 0, &format!("{V4}\n"));
        net.on("ipv6.icanhazip.com", 0, &format!("{V6}\n"));
        net.on("--config -", 0, "good 93.184.216.34\n");
        for tail in [
            "validate --config /etc/caddy/Caddyfile --adapter caddyfile",
            "reload",
        ] {
            net.base.route(
                &format!("docker exec -w /etc/caddy caddy caddy {tail}"),
                Output::exited(0, "", ""),
            );
        }
        net
    }

    fn on(&self, part: &str, code: i32, stdout: &str) {
        self.replies
            .lock()
            .unwrap()
            .push((part.to_owned(), Output::exited(code, stdout, "")));
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn count(&self, part: &str) -> usize {
        self.calls().iter().filter(|c| c.contains(part)).count()
    }
}

impl Runner for Net {
    fn run(&self, command: &Command) -> Result<Output> {
        let line = command.display();
        self.calls.lock().unwrap().push(line.clone());
        if let Some(data) = &command.stdin {
            self.stdin
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(data).into_owned());
        }
        if command.program == "curl" || command.program == "ip" {
            let replies = self.replies.lock().unwrap();
            return Ok(replies
                .iter()
                .rev()
                .find(|(part, _)| line.contains(part.as_str()))
                .map_or_else(|| Output::exited(7, "", ""), |(_, o)| o.clone()));
        }
        self.base.run(command)
    }
}

struct Rig {
    bench: Bench,
    locks: Locks,
    settings: Settings,
}

fn host(id: &str, user: &str, password: &str, hostname: &str) -> Host {
    Host {
        id: id.to_owned(),
        user: user.to_owned(),
        password: password.to_owned(),
        hostname: hostname.to_owned(),
    }
}

impl Rig {
    fn new() -> Self {
        let bench = Bench::new();
        bench.write("proc/uptime", "5000.12 9000.00\n");
        let locks = Locks::open(bench.paths.lock_dir()).unwrap();
        let settings = Settings {
            hosts: vec![
                host("home", "user1", "pa\"ss\\1", "home.example.org"),
                host("beta", "user2", "secret2", "beta.example.org"),
            ],
            own_hostname: "server.example.org".to_owned(),
            ..Settings::default()
        };
        Self {
            bench,
            locks,
            settings,
        }
    }

    fn run(&self, net: &Net, now: i64, docker: bool, force: bool) -> Result<bool> {
        let facts = Facts::none();
        let env = Env {
            paths: &self.bench.paths,
            runner: net,
            logger: &self.bench.logger,
            notify: &self.bench.notify,
            history: Some(&self.bench.history),
            facts: &facts,
            now,
            zone: TimeZone::get("Europe/Berlin").unwrap(),
            nightly_run_id: None,
            aio: self.bench.aio(),
        };
        let sleep = |_: Duration| {};
        Dyndns::new(&env, &self.settings, &self.locks, &sleep, docker).update(force)
    }

    fn state(&self, name: &str) -> String {
        std::fs::read_to_string(self.bench.paths.state_dir().join(name)).unwrap_or_default()
    }
}

#[test]
fn an_unchanged_reading_does_nothing() {
    let rig = Rig::new();
    rig.bench.write(
        "var/lib/axiom/dyndns-quick",
        &format!("format=1\nip4={V4}\nip6={V6}\nok=1\nfull_at=5\n"),
    );
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, false).unwrap());
    assert_eq!(net.count("icanhazip"), 0);
    assert_eq!(net.count("--config -"), 0);
    assert_eq!(
        rig.state("dyndns-quick"),
        format!("format=1\nip4={V4}\nip6={V6}\nok=1\nfull_at=5\nchecked_at={NOW}\n")
    );
}

#[test]
fn the_status_tells_the_last_check_from_the_last_full_run() {
    let rig = Rig::new();
    rig.bench.write(
        "var/lib/axiom/dyndns-state",
        &format!("format=1\nlast_run={}\n", NOW - 3600),
    );
    rig.bench.write(
        "var/lib/axiom/dyndns-quick",
        &format!(
            "format=1\nip4={V4}\nip6={V6}\nok=1\nfull_at=5\nchecked_at={}\n",
            NOW - 60
        ),
    );
    let mut out = Vec::new();
    status(&rig.bench.paths, NOW, None, &mut out);
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "dyndns: last check 1 min ago, last full run 60 min ago\ndyndns: no open problems\n"
    );
}

#[test]
fn right_after_the_boot_the_run_is_skipped() {
    let rig = Rig::new();
    rig.bench.write("proc/uptime", "30.50 60.00\n");
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, false).unwrap());
    assert!(net.calls().is_empty());
}

/// V-266, seen 2026-12-22: a check during `axiom status` lies after the clock
/// of the status and was dropped for the full run of 20 hours before.
#[test]
fn a_check_that_ran_while_the_status_worked_counts_as_now() {
    let rig = Rig::new();
    let full = NOW - 1217 * 60;
    rig.bench
        .write("var/lib/axiom/dyndns-state", &format!("last_run={full}\n"));
    rig.bench.write(
        "var/lib/axiom/dyndns-quick",
        &format!("checked_at={}\n", NOW + 3),
    );
    let mut out = Vec::new();
    status(&rig.bench.paths, NOW, None, &mut out);
    assert!(
        String::from_utf8(out)
            .unwrap()
            .starts_with("dyndns: last check 0 min ago, last full run 1217 min ago\n")
    );
}

#[test]
fn a_changed_address_updates_both_hosts_and_remembers_the_result() {
    let rig = Rig::new();
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, false).unwrap());
    let sent = net.stdin.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[0],
        format!(
            "user = \"user1:pa\\\"ss\\\\1\"\nurl = \"https://dyndns.inwx.com/nic/update?hostname=home.example.org&myip={V4}&myipv6={V6}\"\n"
        )
    );
    assert!(sent[1].contains("hostname=beta.example.org"));
    // the credentials never reach an argument list
    assert!(
        net.calls()
            .iter()
            .all(|c| !c.contains("user1") && !c.contains("secret2"))
    );
    assert_eq!(
        rig.state("dyndns-quick"),
        format!("format=1\nip4={V4}\nip6={V6}\nok=1\nfull_at={NOW}\nchecked_at={NOW}\n")
    );
    assert!(
        rig.state("dyndns-state")
            .starts_with(&format!("format=1\nlast_run={NOW}\n"))
    );
    // the next minute nothing happens
    let again = Net::new();
    assert!(rig.run(&again, NOW + 60, true, false).unwrap());
    assert_eq!(again.count("--config -"), 0);
}

#[test]
fn a_failed_run_is_retried_only_after_the_waiting_time() {
    let rig = Rig::new();
    let net = Net::new();
    net.on("icanhazip", 6, "");
    net.on("ipify", 6, "");
    net.on("amazonaws", 6, "");
    net.on("ident.me", 6, "");
    assert!(!rig.run(&net, NOW, true, false).unwrap());
    assert!(rig.state("dyndns-quick").contains("ok=0\n"));
    let soon = Net::new();
    assert!(rig.run(&soon, NOW + 100, true, false).unwrap());
    assert_eq!(soon.count("--config -"), 0);
    let later = Net::new();
    assert!(rig.run(&later, NOW + 241, true, false).unwrap());
    assert_eq!(later.count("--config -"), 2);
}

#[test]
fn a_missing_ipv6_is_no_problem_and_ipv4_is_sent_alone() {
    let rig = Rig::new();
    let net = Net::new();
    net.on("ipv6.icanhazip", 6, "");
    net.on("api6.ipify", 6, "");
    net.on("v6.ident.me", 6, "");
    net.on("ip -j -6 addr", 0, "");
    assert!(rig.run(&net, NOW, true, true).unwrap());
    let sent = net.stdin.lock().unwrap().clone();
    assert!(sent[0].contains(&format!("&myip={V4}\"")), "{}", sent[0]);
    assert!(!sent[0].contains("myipv6"));
}

#[test]
fn an_unusable_answer_falls_through_to_the_next_service() {
    let rig = Rig::new();
    let net = Net::new();
    net.on("ipv4.icanhazip", 0, "<html>error</html>");
    net.on("api4.ipify", 0, "10.0.0.1");
    net.on("checkip.amazonaws", 0, "  93.184.216.34 \n");
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert!(net.stdin.lock().unwrap()[0].contains(&format!("myip={V4}")));
}

#[test]
fn an_alert_nobody_received_is_said_again_at_the_next_run() {
    let mut rig = Rig::new();
    rig.bench.notify = crate::notify::RecordingNotify::new(crate::notify::Channel::None);
    let broken = Net::new();
    for part in ["icanhazip", "ipify", "amazonaws", "ident.me"] {
        broken.on(part, 6, "");
    }
    for round in 0..5 {
        assert!(!rig.run(&broken, NOW + round * 300, true, true).unwrap());
    }
    let alerts = rig
        .bench
        .notify
        .sent()
        .into_iter()
        .filter(|(_, t, _)| t == "AXIOM DynDNS has a problem")
        .count();
    assert_eq!(alerts, 3, "runs 3, 4 and 5 try again");
}

#[test]
fn a_problem_is_alerted_at_the_third_run_in_a_row_and_its_end_is_reported() {
    let rig = Rig::new();
    let broken = Net::new();
    for part in ["icanhazip", "ipify", "amazonaws", "ident.me"] {
        broken.on(part, 6, "");
    }
    for round in 0..4 {
        assert!(!rig.run(&broken, NOW + round * 300, true, true).unwrap());
    }
    let alerts: Vec<_> = rig
        .bench
        .notify
        .sent()
        .into_iter()
        .filter(|(_, t, _)| t == "AXIOM DynDNS has a problem")
        .collect();
    assert_eq!(alerts.len(), 1);
    assert_eq!(
        crate::testing::headline(&alerts[0].2),
        "the public IPv4 address could not be determined (failed in 3 runs in a row)\n"
    );
    // Evidence and incident are named in the message and exist (V-116).
    assert!(alerts[0].2.contains("\nEvidence: ") && alerts[0].2.contains("\nIncident: "));
    let incident = rig.bench.read(&format!(
        "var/lib/axiom/{}",
        std::fs::read_dir(rig.bench.dir.path().join("var/lib/axiom"))
            .unwrap()
            .filter_map(std::result::Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .find(|n| n.starts_with("incident-") && n.ends_with("-dyndns.txt"))
            .expect("an incident file")
    ));
    assert!(
        incident.contains("evidence: ") && incident.contains("machine: "),
        "{incident}"
    );
    assert!(rig.state("dyndns-state").contains("fail.ip4=4\n"));
    let good = Net::new();
    assert!(rig.run(&good, NOW + 2000, true, true).unwrap());
    let sent = rig.bench.notify.sent();
    let last = sent.last().unwrap();
    assert_eq!(
        (last.1.as_str(), last.2.as_str()),
        ("AXIOM DynDNS recovered", "ip4 is working again\n")
    );
    assert!(!rig.state("dyndns-state").contains("fail."));
}

#[test]
fn provider_errors_are_named() {
    let rig = Rig::new();
    let net = Net::new();
    net.on("--config -", 0, "badauth\n");
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(rig.state("dyndns-state").matches("fail.inwx-").count(), 2);
    let net = Net::new();
    net.on("--config -", 28, "");
    assert!(!rig.run(&net, NOW + 1, true, true).unwrap());
    let net = Net::new();
    net.on("--config -", 0, "");
    assert!(!rig.run(&net, NOW + 2, true, true).unwrap());
    // the third failure alerts with the exact reasons
    let sent = rig.bench.notify.sent();
    let alert = &sent.last().unwrap().2;
    assert!(
        alert.contains(
            "the DynDNS provider rejected the update for home: empty answer (failed in 3 runs in a row)\n"
        ),
        "{alert}"
    );
}

#[test]
fn a_nochg_answer_is_no_change_and_an_unconfigured_host_is_skipped() {
    let mut rig = Rig::new();
    rig.settings.hosts[1] = host("beta", "", "", "");
    let net = Net::new();
    net.on("--config -", 0, "nochg 93.184.216.34\n");
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(net.count("--config -"), 1);
    assert!(
        rig.bench
            .history
            .events(&crate::history::Query::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_good_answer_is_written_to_the_history() {
    let rig = Rig::new();
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, true).unwrap());
    let events = rig
        .bench
        .history
        .events(&crate::history::Query::default())
        .unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "ip").count(), 2);
}

#[test]
fn bad_configuration_is_reported() {
    let mut rig = Rig::new();
    rig.settings.hosts[0] = host("home", "u", "", "h.example.org");
    let net = Net::new();
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert!(rig.state("dyndns-state").contains("fail.inwx-home=1"));
    rig.settings.hosts[0] = host("home", "u\nx", "p", "h.example.org");
    assert!(!rig.run(&net, NOW + 1, true, true).unwrap());
    rig.settings.hosts = vec![host("home", "", "", ""), host("beta", "", "", "")];
    let error = rig.run(&net, NOW + 2, true, true).unwrap_err();
    assert_eq!(error.exit_code(), 3);
    assert_eq!(
        error.message(),
        "No DynDNS host is configured ([[dyndns]] in config.toml, [dyndns] in secrets.toml)."
    );
}

#[test]
fn a_second_run_does_not_start_while_the_first_one_is_active() {
    let rig = Rig::new();
    let other = Locks::open(rig.bench.paths.lock_dir()).unwrap();
    let _held = other
        .acquire("dyndns", Mode::Exclusive, Duration::ZERO)
        .unwrap()
        .unwrap();
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(net.count("--config -"), 0);
    assert!(rig.state("dyndns-quick").is_empty());
}

#[test]
fn a_reading_that_disagrees_with_the_answer_keeps_the_next_try_open() {
    let rig = Rig::new();
    let net = Net::new();
    // the router already reports the new prefix, the service still the old
    net.on("ip -j -6 addr", 0, &ip_json(&[("2001:db8:1::5", "")]));
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert!(rig.state("dyndns-quick").contains("ok=0\n"));
}

/// `ip -j -6 addr` for one interface; the second field names a flag.
fn ip_json(addresses: &[(&str, &str)]) -> String {
    let mut infos: Vec<serde_json::Value> = addresses
        .iter()
        .map(|(local, flag)| {
            let mut info =
                serde_json::json!({"family": "inet6", "local": local, "scope": "global"});
            if !flag.is_empty() {
                info[*flag] = serde_json::json!(true);
            }
            info
        })
        .collect();
    infos.push(serde_json::json!({}));
    serde_json::json!([{"ifname": "eth0", "addr_info": infos}]).to_string()
}

#[test]
fn the_real_ip_output_gives_the_global_addresses() {
    let real = crate::testing::json_fixture("srv", "ip-j-6-addr-show-scope-global.txt");
    let found = parse_global_ipv6(&real).unwrap();
    assert!(
        found.contains(&"2001:db8:0:2:0200:00ff:fe00:0001".to_owned()),
        "{found:?}"
    );
    assert!(parse_global_ipv6("").unwrap().is_empty());
    assert!(
        parse_global_ipv6("2: eth0 inet6 ::1/64\n")
            .unwrap_err()
            .starts_with("not JSON")
    );
    assert_eq!(parse_global_ipv6("{}"), Err("not a list".to_owned()));
    assert!(parse_global_ipv6(r#"[{"ifname":"x"}]"#).is_err());
}

fn caddy_rig(content: Option<&str>) -> (Rig, std::path::PathBuf) {
    let mut rig = Rig::new();
    let file = rig.bench.paths.state_dir().join("extra.conf");
    if let Some(text) = content {
        std::fs::write(&file, text).unwrap();
    }
    rig.settings.caddy_file = file.display().to_string();
    (rig, file)
}

#[test]
fn the_caddy_file_is_rewritten_validated_and_reloaded() {
    let (rig, file) = caddy_rig(Some("remote_ip 1.2.3.4\n"));
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("remote_ip {V4}\nremote_ip {V6}\n")
    );
    let calls = net.calls();
    let validate = calls
        .iter()
        .position(|c| {
            c.contains("caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile")
        })
        .unwrap();
    let reload = calls
        .iter()
        .position(|c| c.ends_with("caddy reload"))
        .unwrap();
    assert!(validate < reload);
    // the same content again: nothing to do
    let again = Net::new();
    assert!(rig.run(&again, NOW + 1, true, true).unwrap());
    assert_eq!(again.count("caddy"), 0);
}

#[test]
fn a_rejected_caddy_file_is_restored() {
    let (rig, file) = caddy_rig(Some("remote_ip 1.2.3.4\n"));
    let net = Net::new();
    net.base.route(
        "docker exec -w /etc/caddy caddy caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile",
        Output::exited(1, "", "bad"),
    );
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "remote_ip 1.2.3.4\n"
    );
    assert!(rig.state("dyndns-state").contains("fail.caddy=1"));
}

#[test]
fn a_failed_caddy_reload_restores_and_reloads_again() {
    let (rig, file) = caddy_rig(None);
    let net = Net::new();
    net.base.route(
        "docker exec -w /etc/caddy caddy caddy reload",
        Output::exited(1, "", "no"),
    );
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    assert_eq!(net.count("caddy reload"), 2);
}

#[test]
fn a_family_unknown_in_this_run_keeps_its_address_in_the_caddy_file() {
    let (rig, file) = caddy_rig(Some("remote_ip 1.2.3.4\nremote_ip 2001:db8::77\n"));
    let net = Net::new();
    net.on("ipv6.icanhazip", 6, "");
    net.on("api6.ipify", 6, "");
    net.on("v6.ident.me", 6, "");
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("remote_ip {V4}\nremote_ip 2001:db8::77\n")
    );
}

#[test]
fn without_docker_the_dependent_actions_fail() {
    let (rig, _) = caddy_rig(None);
    let net = Net::new();
    assert!(!rig.run(&net, NOW, false, true).unwrap());
    assert!(rig.state("dyndns-state").contains("fail.caddy=1"));
}

#[test]
fn a_link_is_not_a_usable_caddy_file() {
    let (rig, file) = caddy_rig(None);
    std::os::unix::fs::symlink("/etc/passwd", &file).unwrap();
    let net = Net::new();
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(net.count("caddy"), 0);
}

#[test]
fn the_dependent_actions_wait_while_maintenance_is_running() {
    let (rig, file) = caddy_rig(None);
    let proof = rig.locks.maintenance().unwrap().unwrap();
    let state = crate::state::RunState::new(rig.bench.paths.run_marker());
    state.begin(&proof, "r1", "unknown", 4242, NOW).unwrap();
    rig.bench.write("proc/4242/stat", "x");
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert!(!file.exists());
    assert!(rig.state("dyndns-quick").contains("ok=0\n"));
    assert_eq!(net.count("caddy"), 0);
}

fn recreate(net: &Net, compose: &str) {
    net.base.route(
        &format!("docker compose -f {compose} up -d --force-recreate --no-deps livekit"),
        Output::exited(0, "", ""),
    );
}

fn livekit_rig(existing: &str) -> (Rig, std::path::PathBuf) {
    let mut rig = Rig::new();
    let file = rig.bench.paths.state_dir().join("livekit.env");
    std::fs::write(&file, existing).unwrap();
    let compose = rig.bench.paths.state_dir().join("compose.yml");
    std::fs::write(&compose, "").unwrap();
    rig.settings.livekit_env = file.display().to_string();
    rig.settings.livekit_compose = compose.display().to_string();
    (rig, file)
}

#[test]
fn livekit_gets_the_node_addresses_and_is_recreated() {
    let (rig, file) = livekit_rig(
        "A=1\nLIVEKIT_RTC_NODE_IP=1.2.3.4\nLIVEKIT_RTC_USE_EXTERNAL_IP=true\nLIVEKIT_RTC_USE_EXTERNAL_IP=true\nB=2\n",
    );
    let net = Net::new();
    let compose = rig.settings.livekit_compose.clone();
    recreate(&net, &compose);
    net.base.route(
        &format!("docker compose -f {compose} ps --status running -q livekit"),
        Output::exited(0, "abc123\n", ""),
    );
    assert!(rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!(
            "A=1\nLIVEKIT_RTC_NODE_IP={V4}\nLIVEKIT_RTC_USE_EXTERNAL_IP=false\nB=2\nLIVEKIT_RTC_NODE_IP_V6={V6}\n"
        )
    );
    assert_eq!(net.count("up -d --force-recreate --no-deps livekit"), 1);
    // unchanged: nothing is recreated
    let again = Net::new();
    again.base.route(
        &format!("docker compose -f {compose} ps --status running -q livekit"),
        Output::exited(0, "abc123\n", ""),
    );
    assert!(rig.run(&again, NOW + 1, true, true).unwrap());
    assert_eq!(again.count("--force-recreate"), 0);
}

#[test]
fn a_livekit_that_does_not_start_gets_its_old_file_back() {
    let (rig, file) = livekit_rig("LIVEKIT_RTC_NODE_IP=1.2.3.4\n");
    let net = Net::new();
    // ps answers nothing: the service never runs
    let compose = rig.settings.livekit_compose.clone();
    recreate(&net, &compose);
    net.base.route(
        &format!("docker compose -f {compose} ps --status running -q livekit"),
        Output::exited(0, "", ""),
    );
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "LIVEKIT_RTC_NODE_IP=1.2.3.4\n"
    );
    assert_eq!(net.count("ps --status running"), 6);
    assert!(rig.state("dyndns-state").contains("fail.livekit=1"));
}

#[test]
fn livekit_needs_both_files() {
    let (mut rig, _) = livekit_rig("");
    rig.settings.livekit_compose.clear();
    let net = Net::new();
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert!(rig.state("dyndns-state").contains("fail.livekit=1"));
}

#[test]
fn the_status_shows_the_last_run_and_the_open_problems() {
    let rig = Rig::new();
    let show = |settings: Option<&Settings>| {
        let mut out = Vec::new();
        status(&rig.bench.paths, NOW, settings, &mut out);
        String::from_utf8(out).unwrap()
    };
    assert_eq!(show(None), "dyndns: no run recorded\n");
    rig.bench.write(
        "var/lib/axiom/dyndns-state",
        &format!("format=1\nlast_run={}\nfail.caddy=2\n", NOW - 600),
    );
    assert_eq!(
        show(None),
        "dyndns: last run 10 min ago\ndyndns problem: caddy (2 runs in a row)\n"
    );
    rig.bench.write(
        "var/lib/axiom/dyndns-state",
        &format!("format=1\nlast_run={NOW}\n"),
    );
    let text = show(Some(&rig.settings));
    assert_eq!(
        text,
        "dyndns: last run 0 min ago\ndyndns: no open problems\ndyndns: LiveKit node IP not managed (LIVEKIT_ENV_FILE and LIVEKIT_COMPOSE_FILE are empty)\n"
    );
}

#[test]
fn a_host_name_with_odd_characters_never_reaches_the_request() {
    let mut rig = Rig::new();
    rig.settings.hosts[0].hostname = "home.example.org\"\nurl = \"x".to_owned();
    let net = Net::new();
    assert!(!rig.run(&net, NOW, true, true).unwrap());
    assert!(
        net.stdin
            .lock()
            .unwrap()
            .iter()
            .all(|s| !s.contains("url = \"x")),
        "the odd host name must not be sent"
    );
    assert!(rig.state("dyndns-state").contains("fail.inwx-"));
}

#[test]
fn without_aio_its_state_blocks_no_action() {
    // V-298: the same machine reports a restore, nobody asks.
    let rig = Rig::new();
    let net = Net::new();
    let facts = Facts::none();
    let sleep = |_: Duration| {};
    let blocked = || {
        let env = Env {
            paths: &rig.bench.paths,
            runner: &net,
            logger: &rig.bench.logger,
            notify: &rig.bench.notify,
            history: None,
            facts: &facts,
            now: NOW,
            zone: TimeZone::UTC,
            nightly_run_id: None,
            aio: rig.bench.aio(),
        };
        Dyndns::new(&env, &rig.settings, &rig.locks, &sleep, true).actions_blocked()
    };
    crate::aio::tests::answer(
        &net.base,
        "docker ps --filter health=starting --format {{.Names}}",
        0,
        "nextcloud-aio-nextcloud\n",
    );
    assert_eq!(blocked().as_deref(), Some("Nextcloud AIO reports busy"));
    rig.bench.without_aio();
    assert_eq!(blocked(), None);
}

#[test]
fn another_provider_and_no_router() {
    let mut rig = Rig::new();
    rig.settings.update_url = "https://dyn.example.org/nic/update".to_owned();
    rig.settings.router = "off".to_owned();
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, false).unwrap());
    assert_eq!(net.count(FRITZ), 0, "no router is asked");
    let sent = net.stdin.lock().unwrap().join("");
    assert!(sent.contains("url = \"https://dyn.example.org/nic/update?hostname=home.example.org"));
    assert!(!sent.contains("inwx"));
}

#[test]
fn without_a_router_an_unchanged_address_needs_no_full_run() {
    let mut rig = Rig::new();
    rig.settings.router = "off".to_owned();
    let net = Net::new();
    assert!(rig.run(&net, NOW, true, false).unwrap());
    let sent = net.count("--config -");
    assert!(rig.run(&net, NOW + 60, true, false).unwrap());
    assert_eq!(net.count("--config -"), sent, "nothing changed");
    net.on("ipv4.icanhazip.com", 0, "93.184.216.35\n");
    let _ = rig.run(&net, NOW + 120, true, false);
    assert!(net.count("--config -") > sent, "a new address is sent");
}

#[test]
fn another_router_is_asked_under_its_name() {
    let mut rig = Rig::new();
    rig.settings.router = "192.0.2.1".to_owned();
    let net = Net::new();
    let _ = rig.run(&net, NOW, false, false);
    assert_eq!(net.count("http://192.0.2.1:49000/igdupnp"), 1);
}
