//! The maintenance page (V-415): while AXIOM holds services down, the proxy
//! (Caddy) answers their sites with 503 and says when they are expected back.
//! Every other site, the cockpit and its login stay as they are. The normal
//! configuration comes back before the services start, after an abort too; a
//! restart of the proxy loads it anyway. It needs the cockpit, which names
//! the proxy and the own host (`[web]`).

use crate::exec::{Command, Output};
use crate::history::Query;
use crate::job::Env;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

const FILE: &str = "/etc/caddy/Caddyfile";
/// Runs that tell how long the services are usually away.
const LAST: usize = 5;

fn marker(env: &Env<'_>) -> PathBuf {
    env.paths.state_dir().join("maintenance-page")
}

fn docker(env: &Env<'_>, args: &[&str], stdin: Option<Vec<u8>>) -> Option<Output> {
    let mut command = Command::new("docker", args, Duration::from_secs(30));
    command.stdin = stdin;
    env.runner.run(&command).ok().filter(Output::success)
}

/// The Compose project of the proxy, the own host and the running container
/// of Caddy; `None` where no page can be served.
fn proxy(env: &Env<'_>) -> Option<(String, String, String)> {
    let web = crate::web::settings_of(env.paths).ok()?;
    let host = web.host.filter(|_| web.enabled)?;
    let filter = format!("label=com.docker.compose.project={}", web.proxy);
    let found = docker(
        env,
        &[
            "ps",
            "--filter",
            &filter,
            "--format",
            "{{.Names}}\t{{.Image}}",
        ],
        None,
    )?;
    let name = found.stdout.lines().find_map(|line| {
        let (name, image) = line.split_once('\t')?;
        image.contains("caddy").then(|| name.to_owned())
    })?;
    Some((web.proxy, host, name))
}

/// The Compose project that has to keep running for a page to be served.
#[must_use]
pub fn proxy_project(env: &Env<'_>) -> Option<String> {
    proxy(env).map(|(project, _, _)| project)
}

/// How long the services were away the last times: the median of the last
/// spans in the history between the first that went and the last that came.
fn usual(env: &Env<'_>, now: i64) -> Option<i64> {
    let events = env
        .history?
        .events(&Query {
            kind: Some("svc".to_owned()),
            since: Some(now - 14 * 86_400),
            until: None,
        })
        .ok()?;
    let mut away = BTreeSet::new();
    let (mut began, mut spans) = (0, Vec::new());
    for event in events {
        let text = |key: &str| event.data.get(key).and_then(Value::as_str);
        let (Some(name), Some(what)) = (text("n"), text("st")) else {
            continue;
        };
        if what == "stop" {
            if away.is_empty() {
                began = event.time;
            }
            away.insert(name.to_owned());
        } else if away.remove(name) && away.is_empty() {
            let span = event.time - began;
            if (1..6 * 3600).contains(&span) {
                spans.push(span);
            }
        }
    }
    let mut last: Vec<i64> = spans.into_iter().rev().take(LAST).collect();
    last.sort_unstable();
    last.get(last.len() / 2).copied()
}

/// The upstreams below `value`: with `guard` those that are asked whether
/// someone may pass (`forward_auth`), else those that serve the site.
fn upstreams(value: &Value, guard: bool, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            let asks = map.contains_key("handle_response") && map.contains_key("rewrite");
            if guard == asks {
                for up in map
                    .get("upstreams")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(dial) = up.get("dial").and_then(Value::as_str) {
                        found.insert(dial.to_owned());
                    }
                }
            }
            map.values().for_each(|v| upstreams(v, guard, found));
        }
        Value::Array(list) => list.iter().for_each(|v| upstreams(v, guard, found)),
        _ => {}
    }
}

fn hosts(route: &Value) -> impl Iterator<Item = &str> {
    route["match"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["host"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
}

/// The addresses that are asked before someone may see the cockpit, and
/// whether there is a cockpit at all.
fn logins(config: &Value, own: &str) -> Option<BTreeSet<String>> {
    let servers = config.pointer("/apps/http/servers")?.as_object()?;
    let host = own.split(':').next().unwrap_or(own);
    let mut login = BTreeSet::new();
    let mut cockpit = false;
    for route in servers
        .values()
        .filter_map(|s| s["routes"].as_array())
        .flatten()
    {
        if hosts(route).any(|h| h == host) {
            cockpit = true;
            upstreams(route, true, &mut login);
        }
    }
    login.retain(|dial| !dial.starts_with("unix/"));
    cockpit.then_some(login)
}

/// The projects among `running` (lines of container, service and project)
/// that serve one of these addresses.
fn serving(running: &str, login: &BTreeSet<String>) -> Vec<String> {
    let names: BTreeSet<&str> = login
        .iter()
        .filter_map(|dial| dial.rsplit_once(':'))
        .map(|(name, _)| name)
        .collect();
    let mut projects: Vec<String> = running
        .lines()
        .filter_map(|line| {
            let mut words = line.split('\t');
            let (name, service, project) = (words.next()?, words.next()?, words.next()?);
            (!project.is_empty() && (names.contains(name) || names.contains(service)))
                .then(|| project.to_owned())
        })
        .collect();
    projects.sort();
    projects.dedup();
    projects
}

/// The Compose projects of the login in front of the cockpit (V-428).
#[must_use]
pub fn login_projects(env: &Env<'_>) -> Vec<String> {
    let Some((_, host, name)) = proxy(env) else {
        return Vec::new();
    };
    let login = docker(
        env,
        &["exec", &name, "caddy", "adapt", "--config", FILE],
        None,
    )
    .and_then(|out| serde_json::from_str(&out.stdout).ok())
    .and_then(|config| logins(&config, &host));
    let Some(login) = login.filter(|l| !l.is_empty()) else {
        return Vec::new();
    };
    let format = "{{.Names}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Label \"com.docker.compose.project\"}}";
    docker(env, &["ps", "--format", format], None)
        .map_or_else(Vec::new, |out| serving(&out.stdout, &login))
}

/// What the stop of some projects takes away: the names of their containers
/// and services, and the ports they publish on the host.
#[derive(Debug, Default, PartialEq, Eq)]
struct Gone {
    names: BTreeSet<String>,
    ports: BTreeSet<String>,
}

/// Reads lines of container, service, project and published ports.
fn gone(running: &str, projects: &[String]) -> Gone {
    let mut gone = Gone::default();
    // A name a running project has too says nothing.
    let mut others = BTreeSet::new();
    for line in running.lines() {
        let mut words = line.split('\t');
        let (Some(name), Some(service), Some(project)) = (words.next(), words.next(), words.next())
        else {
            continue;
        };
        if !projects.iter().any(|p| p == project) {
            others.extend([name, service]);
            continue;
        }
        gone.names.insert(name.to_owned());
        gone.names.insert(service.to_owned());
        // "0.0.0.0:8096->8096/tcp, [::]:8096->8096/tcp"
        for port in words.next().unwrap_or_default().split(", ") {
            if let Some((host, _)) = port.split_once("->")
                && let Some((_, port)) = host.rsplit_once(':')
            {
                gone.ports.insert(port.to_owned());
            }
        }
    }
    gone.names.retain(|n| !others.contains(n.as_str()));
    gone
}

impl Gone {
    /// The marker of the page: the proxy, then what is covered so far.
    fn written(&self, proxy: &str) -> String {
        let names = self.names.iter().map(|n| format!("\nname {n}"));
        let ports = self.ports.iter().map(|p| format!("\nport {p}"));
        std::iter::once(proxy.to_owned())
            .chain(names)
            .chain(ports)
            .collect()
    }

    /// Adds what earlier stops of this run took away: their containers are no
    /// longer listed.
    fn and_noted(mut self, marker: &str) -> Self {
        for line in marker.lines() {
            match line.split_once(' ') {
                Some(("name", n)) => self.names.insert(n.to_owned()),
                Some(("port", p)) => self.ports.insert(p.to_owned()),
                _ => false,
            };
        }
        self
    }

    /// Whether the address `dial` of an upstream leads to one of them. An
    /// address by name counts only by its name, one of the host by its port.
    fn takes(&self, dial: &str) -> bool {
        let Some((host, port)) = dial.rsplit_once(':') else {
            return false;
        };
        if self.names.contains(host) {
            return true;
        }
        let of_the_host = host == "localhost"
            || host.starts_with("host.")
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok();
        of_the_host && self.ports.contains(port)
    }
}

/// The routes inside this one that name hosts of their own (a wildcard site).
fn has_sites(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, inner)| {
            (key == "routes"
                && inner
                    .as_array()
                    .is_some_and(|r| r.iter().any(|route| hosts(route).next().is_some())))
                || has_sites(inner)
        }),
        Value::Array(list) => list.iter().any(has_sites),
        _ => false,
    }
}

/// Puts `answer` in place of the sites among `routes` that `hit` names.
fn cover(routes: &mut [Value], hit: &dyn Fn(&Value) -> bool, answer: &Value) {
    for route in routes {
        if has_sites(route) {
            inside(route, hit, answer);
        } else if hit(route) {
            let mut page = json!({"handle": [answer], "terminal": true});
            // The names stay, so that their certificates do.
            if let Some(names) = route.get("match") {
                page["match"] = names.clone();
            }
            *route = page;
        }
    }
}

fn inside(value: &mut Value, hit: &dyn Fn(&Value) -> bool, answer: &Value) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                match inner.as_array_mut() {
                    Some(routes) if key == "routes" => cover(routes, hit, answer),
                    _ => inside(inner, hit, answer),
                }
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|v| inside(v, hit, answer)),
        _ => {}
    }
}

/// The configuration with the page in place of the sites whose services are
/// away: with `stopped` those that lead to one of them, without it (all are
/// stopped) every one. The cockpit and its login always stay. `None` if it is
/// no configuration of Caddy, no site is the cockpit, or nothing changes.
fn with_page(adapted: &str, own: &str, answer: &Value, stopped: Option<&Gone>) -> Option<String> {
    let mut config: Value = serde_json::from_str(adapted).ok()?;
    let login = logins(&config, own)?;
    let host = own.split(':').next().unwrap_or(own);
    let hit = |route: &Value| {
        let (mut to, mut asked) = (BTreeSet::new(), BTreeSet::new());
        upstreams(route, false, &mut to);
        upstreams(route, true, &mut asked);
        if hosts(route).any(|h| h == host) || !to.is_disjoint(&login) {
            return false;
        }
        stopped.is_none_or(|gone| to.iter().chain(&asked).any(|dial| gone.takes(dial)))
    };
    let before = config.clone();
    let servers = config.pointer_mut("/apps/http/servers")?.as_object_mut()?;
    for server in servers.values_mut() {
        if let Some(routes) = server["routes"].as_array_mut() {
            cover(routes, &hit, answer);
        }
    }
    (config != before).then(|| config.to_string())
}

/// What a visitor gets. No braces: Caddy would take them for placeholders.
fn answer(env: &Env<'_>, now: i64, estimate: bool) -> Value {
    let span = if estimate { usual(env, now) } else { None };
    let back = span.and_then(|span| {
        jiff::Timestamp::from_second(now + span).ok().map(|t| {
            (
                span,
                t.to_zoned_datetime(env.zone.clone())
                    .strftime("%H:%M")
                    .to_string(),
            )
        })
    });
    let (english, german) = back.as_ref().map_or_else(
        || (String::new(), String::new()),
        |(_, at)| {
            (
                format!(" Expected back around {at}."),
                format!(" Voraussichtlich gegen {at} Uhr wieder da."),
            )
        },
    );
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Maintenance</title><body style=\"font:18px/1.6 system-ui,sans-serif;max-width:32em;margin:18vh auto;padding:0 20px\"><h1>Maintenance</h1><p>The server is being looked after.{english}</p><p lang=\"de\">Der Server wird gerade gewartet.{german}</p>"
    );
    let retry = back.map_or(600, |(span, _)| span.max(60));
    json!({
        "handler": "static_response",
        "status_code": 503,
        "headers": {
            "Content-Type": ["text/html; charset=utf-8"],
            "Retry-After": [retry.to_string()],
            "Cache-Control": ["no-store"],
        },
        "body": body,
    })
}

/// Puts the page up for the sites of the projects about to stop (`None`: all
/// services stop, every site gets it). `true` if the proxy is fine to stay:
/// it serves the page, or no site needs one. `estimate`: the page says when
/// they are expected back. A failure is only a warning: the night goes on
/// without a page.
#[allow(clippy::must_use_candidate)] // the page goes up either way
pub fn on(env: &Env<'_>, now: i64, estimate: bool, stopping: Option<&[String]>) -> bool {
    let Some((_, host, name)) = proxy(env) else {
        return false;
    };
    let stopped = match stopping {
        None => None,
        Some(projects) => {
            let format = "{{.Names}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Label \"com.docker.compose.project\"}}\t{{.Ports}}";
            let Some(out) = docker(env, &["ps", "--format", format], None) else {
                env.logger
                    .warn("The containers could not be listed; no maintenance page.");
                return false;
            };
            let noted = std::fs::read_to_string(marker(env)).unwrap_or_default();
            Some(gone(&out.stdout, projects).and_noted(&noted))
        }
    };
    let adapted = docker(
        env,
        &["exec", &name, "caddy", "adapt", "--config", FILE],
        None,
    );
    let answer = answer(env, now, estimate);
    let config = adapted
        .as_ref()
        .and_then(|out| with_page(&out.stdout, &host, &answer, stopped.as_ref()));
    let Some(config) = config else {
        // Nothing to cover is no failure.
        let fine = adapted.is_some_and(|out| {
            serde_json::from_str(&out.stdout)
                .ok()
                .and_then(|c| logins(&c, &host))
                .is_some()
        });
        if !fine {
            env.logger
                .warn("The maintenance page could not be put up; the run goes on without it.");
        }
        return fine;
    };
    // Noted first: whatever happens now, `off` takes it back.
    let noted = stopped
        .as_ref()
        .map_or_else(|| name.clone(), |gone| gone.written(&name));
    let loaded = crate::fsutil::write_atomic(&marker(env), noted.as_bytes(), 0o600).is_ok()
        && docker(
            env,
            &["exec", "-i", &name, "caddy", "reload", "--config", "-"],
            Some(config.into_bytes()),
        )
        .is_some();
    if loaded {
        env.logger.info(if stopping.is_some() {
            "The proxy serves the maintenance page for the stopped services."
        } else {
            "The proxy serves the maintenance page."
        });
    } else {
        env.logger
            .warn("The maintenance page could not be put up; the run goes on without it.");
        off(env);
    }
    loaded
}

/// Takes the page down. Without one nothing happens.
pub fn off(env: &Env<'_>) {
    let file = marker(env);
    let Ok(name) = std::fs::read_to_string(&file) else {
        return;
    };
    let name = name.lines().next().unwrap_or_default().trim();
    let reload = [
        "exec",
        name,
        "caddy",
        "reload",
        "--config",
        FILE,
        "--adapter",
        "caddyfile",
    ];
    // A restart loads the normal configuration too.
    if docker(env, &reload, None).is_some() || docker(env, &["restart", name], None).is_some() {
        let _ = std::fs::remove_file(file);
        env.logger.info("The proxy serves the sites again.");
    } else {
        env.logger.error(&format!(
            "The maintenance page could not be taken down; restart the container {name}."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    fn adapted() -> String {
        let auth = |dial: &str| {
            json!({"handler": "reverse_proxy", "handle_response": [{}],
                "rewrite": {"uri": "/check"}, "upstreams": [{"dial": dial}]})
        };
        let to = |dial: &str| json!({"handler": "reverse_proxy", "upstreams": [{"dial": dial}]});
        let site = |host: &str, handle: Value| {
            json!({"match": [{"host": [host]}], "handle": [{"handler": "subroute",
                "routes": [{"handle": handle}]}], "terminal": true})
        };
        json!({"apps": {"http": {"servers": {"srv0": {"routes": [
            site("cockpit.example.org", json!([auth("login:9091"), auth("unix//run/gate.sock"), to("unix//run/gate.sock")])),
            site("login.example.org", json!([to("login:9091")])),
            site("photos.example.org", json!([auth("login:9091"), to("photos:80")])),
            site("cloud.example.org", json!([to("cloud:80")])),
        ]}}}}})
        .to_string()
    }

    #[test]
    fn the_project_of_the_login_is_found() {
        // V-428
        let config: Value = serde_json::from_str(&adapted()).unwrap();
        let login = logins(&config, "cockpit.example.org").unwrap();
        let running = "auth-login-1\tlogin\tauth\nphotos\tweb\tphotos\nlogin-db\tdb\tauth\n";
        assert_eq!(serving(running, &login), ["auth"]);
        assert!(logins(&config, "other.example.org").is_none());
    }

    #[test]
    fn only_the_cockpit_and_its_login_stay_as_they_are() {
        let page = json!({"handler": "static_response", "status_code": 503});
        let made = with_page(&adapted(), "cockpit.example.org", &page, None).unwrap();
        let made: Value = serde_json::from_str(&made).unwrap();
        let routes = made["apps"]["http"]["servers"]["srv0"]["routes"]
            .as_array()
            .unwrap();
        let handler = |i: usize| routes[i]["handle"][0]["handler"].as_str().unwrap();
        assert_eq!(handler(0), "subroute");
        assert_eq!(handler(1), "subroute");
        // Guarded by the login, but not the login itself.
        assert_eq!(handler(2), "static_response");
        assert_eq!(handler(3), "static_response");
        assert_eq!(routes[3]["match"][0]["host"][0], "cloud.example.org");
        assert_eq!(
            with_page(&adapted(), "other.example.org", &page, None),
            None
        );
        assert_eq!(with_page("{}", "cockpit.example.org", &page, None), None);
    }

    #[test]
    fn only_the_sites_of_what_stops_get_the_page() {
        // Incident 2026-12-27: while one service stood, every site was away.
        let running = "photos\tweb\tphotos\t\ncloud-1\tcloud\tcloud\t0.0.0.0:8080->80/tcp, [::]:8080->80/tcp\nlogin\tlogin\tauth\t\n";
        let page = json!({"handler": "static_response", "status_code": 503});
        let made = |stopped: &Gone| {
            with_page(&adapted(), "cockpit.example.org", &page, Some(stopped)).map(|made| {
                let made: Value = serde_json::from_str(&made).unwrap();
                (0..4)
                    .filter(|i| {
                        made["apps"]["http"]["servers"]["srv0"]["routes"][*i]["handle"][0]
                            ["handler"]
                            == "static_response"
                    })
                    .collect::<Vec<_>>()
            })
        };
        let photos = gone(running, &["photos".to_owned()]);
        assert_eq!(made(&photos), Some(vec![2]));
        // A published port counts for an address of the host only.
        let cloud = gone(running, &["cloud".to_owned()]);
        assert!(cloud.takes("172.17.0.1:8080") && cloud.takes("host.docker.internal:8080"));
        assert!(!cloud.takes("elsewhere:8080"));
        // Nothing of the proxy leads to it: no site is touched.
        assert_eq!(made(&gone(running, &["other".to_owned()])), None);
        // A later stop of the run keeps the earlier ones covered.
        let later = gone("", &[]).and_noted(&photos.written("caddy"));
        assert_eq!(made(&later), Some(vec![2]));
    }

    #[test]
    fn a_wildcard_site_is_covered_by_its_hosts() {
        let site = |host: &str, dial: &str| {
            json!({"match": [{"host": [host]}], "handle": [{"handler": "reverse_proxy",
                "upstreams": [{"dial": dial}]}]})
        };
        let config = json!({"apps": {"http": {"servers": {"srv0": {"routes": [
            site("cockpit.example.org", "unix//run/gate.sock"),
            {"match": [{"host": ["*.example.net"]}], "handle": [{"handler": "subroute",
                "routes": [site("a.example.net", "a:80"), site("b.example.net", "b:80")]}]}
        ]}}}}})
        .to_string();
        let page = json!({"handler": "static_response"});
        let stopped = gone("a\ta\ta\t\n", &["a".to_owned()]);
        let made = with_page(&config, "cockpit.example.org", &page, Some(&stopped)).unwrap();
        let made: Value = serde_json::from_str(&made).unwrap();
        let inner = &made["apps"]["http"]["servers"]["srv0"]["routes"][1]["handle"][0]["routes"];
        assert_eq!(inner[0]["handle"][0]["handler"], "static_response");
        assert_eq!(inner[1]["handle"][0]["handler"], "reverse_proxy");
    }

    #[test]
    fn the_page_goes_up_and_comes_down_again() {
        let b = Bench::new();
        b.write(
            "etc/axiom/config.toml",
            "[web]\nenabled = true\nhost = \"cockpit.example.org\"\n",
        );
        b.route(
            "docker ps --filter label=com.docker.compose.project=caddy --format {{.Names}}\t{{.Image}}",
            "caddy\tcaddy:latest\n",
        );
        b.route(
            "docker exec caddy caddy adapt --config /etc/caddy/Caddyfile",
            &adapted(),
        );
        b.route("docker exec -i caddy caddy reload --config -", "");
        b.route(
            "docker exec caddy caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile",
            "",
        );
        // Two nights: the services were away for 10 and for 30 minutes.
        let now = 1_800_000_000;
        for (at, what) in [
            (0, "stop"),
            (600, "start"),
            (86_400, "stop"),
            (88_200, "start"),
        ] {
            b.history
                .try_record(
                    now - 200_000 + at,
                    "svc",
                    None,
                    &[("n", "app".into()), ("st", what.into())],
                )
                .unwrap();
        }
        let facts = crate::record::Facts::from_env(&b.paths);
        let env = Env {
            paths: &b.paths,
            runner: &b.runner,
            logger: &b.logger,
            notify: &b.notify,
            history: Some(&b.history),
            facts: &facts,
            now,
            zone: jiff::tz::TimeZone::UTC,
            nightly_run_id: None,
            aio: false,
        };
        assert_eq!(usual(&env, now), Some(1800));
        assert_eq!(proxy_project(&env).as_deref(), Some("caddy"));
        assert!(on(&env, now, true, None));
        assert!(marker(&env).exists());
        let sent = b
            .runner
            .calls()
            .iter()
            .find_map(|c| c.stdin.clone())
            .unwrap();
        let sent = String::from_utf8(sent).unwrap();
        assert!(
            sent.contains("Expected back around") && sent.contains("\"Retry-After\":[\"1800\"]")
        );
        off(&env);
        assert!(!marker(&env).exists());
    }

    #[test]
    fn the_backup_stops_the_services_but_not_the_proxy() {
        let b = Bench::new();
        b.write(
            "etc/axiom/config.toml",
            "[web]\nenabled = true\nhost = \"cockpit.example.org\"\n",
        );
        b.route(
            "docker ps --filter label=com.docker.compose.project=caddy --format {{.Names}}\t{{.Image}}",
            "caddy\tcaddy:latest\n",
        );
        b.route(
            "docker exec caddy caddy adapt --config /etc/caddy/Caddyfile",
            &adapted(),
        );
        b.route("docker exec -i caddy caddy reload --config -", "");
        b.route(
            "docker exec caddy caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile",
            "",
        );
        b.route(
            "docker ps --format {{.Names}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Label \"com.docker.compose.project\"}}\t{{.Ports}}",
            "cloud\tweb\tapp\t\n",
        );
        let files = [
            "/opt/caddy/compose.yml".to_owned(),
            "/opt/app/compose.yml".to_owned(),
        ];
        for file in &files {
            b.route(
                &format!("docker compose -f {file} ps --services --status running --status restarting --status paused"),
                "web\n",
            );
            b.route(
                &format!("docker compose -f {file} --profile * config --services"),
                "web\n",
            );
        }
        b.route(
            "docker compose -f /opt/app/compose.yml down --timeout 300",
            "",
        );
        b.route("docker compose -f /opt/app/compose.yml up -d web", "");
        let facts = crate::record::Facts::from_env(&b.paths);
        let env = Env {
            paths: &b.paths,
            runner: &b.runner,
            logger: &b.logger,
            notify: &b.notify,
            history: Some(&b.history),
            facts: &facts,
            now: 1_800_000_000,
            zone: jiff::tz::TimeZone::UTC,
            nightly_run_id: None,
            aio: false,
        };
        let state = crate::state::RunState::new(b.paths.run_marker());
        let clock = || 1_800_000_000;
        let sleep = |_: Duration| {};
        let mut managed = crate::services::Managed::new(&env, &state, &files, &clock, &sleep);
        managed.keep_proxy();
        managed.begin().unwrap();
        let ok = managed.stop_files(&files);
        assert!(ok, "{}", b.log.text());
        assert!(marker(&env).exists());
        assert!(managed.restore(false));
        assert!(!marker(&env).exists());
        let ran: Vec<String> = b.runner.calls().iter().map(Command::display).collect();
        let at = |part: &str| ran.iter().position(|c| c.contains(part));
        assert!(at("caddy/compose.yml down").is_none(), "{ran:#?}");
        // The page is up before the first service goes and down before it comes.
        assert!(at("reload --config -") < at("app/compose.yml down"));
        assert!(at("--adapter caddyfile") < at("app/compose.yml up"));
    }
}
