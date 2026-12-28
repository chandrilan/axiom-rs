//! The maintenance page (V-415). While AXIOM holds a service down, Caddy
//! answers for its site with a page that says so **only when it cannot reach
//! the service** (an error route for 502, 503 and 504): a service that runs
//! and answers is never behind it, whatever a run does, also after an abort.
//! It comes per service, as each one goes, and goes again as it is back.
//! Only what the operator sets by hand (`axiom maintenance on`) stands in
//! front of a site whether it answers or not. It needs the cockpit, which
//! names the proxy and the own host (`[web]`); the cockpit and its login
//! never get it.

use crate::aio::control::{MASTER, PROJECT};
use crate::error::{Error, Result};
use crate::exec::{Command, Output};
use crate::history::Query;
use crate::job::Env;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

const FILE: &str = "/etc/caddy/Caddyfile";
/// Runs that tell how long the services are usually away.
const LAST: usize = 5;
/// The target of the page by hand that means every site.
const ALL: &str = "all";
const PS: &str = "{{.Names}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Label \"com.docker.compose.project\"}}\t{{.Ports}}";

/// Who took a service away.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    /// A run; the entry ends with the run.
    Run,
    /// The operator (`axiom stop`); it ends with the start.
    Hand,
}

/// What the proxy was told, kept so that it can be told again.
#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    /// The container of the proxy.
    proxy: String,
    #[serde(default)]
    run: BTreeMap<String, Gone>,
    #[serde(default)]
    held: BTreeMap<String, Gone>,
    #[serde(default)]
    manual: BTreeMap<String, Gone>,
    /// When the services are expected back and after how many seconds.
    #[serde(default)]
    back: Option<(String, i64)>,
}

impl State {
    fn empty(&self) -> bool {
        self.run.is_empty() && self.held.is_empty() && self.manual.is_empty()
    }

    /// Everything a stop took, without the page by hand.
    fn gone(&self) -> Gone {
        let mut all = Gone::default();
        for gone in self.run.values().chain(self.held.values()) {
            all.names.extend(gone.names.iter().cloned());
            all.ports.extend(gone.ports.iter().cloned());
        }
        all
    }
}

fn marker(env: &Env<'_>) -> PathBuf {
    env.paths.state_dir().join("maintenance-page")
}

fn read(env: &Env<'_>) -> Option<State> {
    let text = std::fs::read_to_string(marker(env)).ok()?;
    // An older version noted the container in the first line, as plain text:
    // nothing of it is kept, the normal configuration is loaded again.
    Some(serde_json::from_str(&text).unwrap_or_else(|_| State {
        proxy: text.lines().next().unwrap_or_default().trim().to_owned(),
        ..State::default()
    }))
}

fn write(env: &Env<'_>, state: &State) -> bool {
    serde_json::to_vec(state)
        .is_ok_and(|text| crate::fsutil::write_atomic(&marker(env), &text, 0o600).is_ok())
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Gone {
    #[serde(default)]
    names: BTreeSet<String>,
    #[serde(default)]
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
        // AIO's containers carry no project; its master container stays.
        let of_aio = projects.iter().any(|p| p == PROJECT)
            && name != MASTER
            && name.starts_with("nextcloud-aio-");
        if name == MASTER || !of_aio && !projects.iter().any(|p| p == project) {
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
    gone.names
        .retain(|n| !n.is_empty() && !others.contains(n.as_str()));
    gone
}

impl Gone {
    fn empty(&self) -> bool {
        self.names.is_empty() && self.ports.is_empty()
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

/// The sites among `routes` that lead to one of the stopped services, as the
/// `match` entries of an error route; `None` for a site without host names
/// that is alone on its server.
fn sites(
    routes: &[Value],
    hit: &dyn Fn(&Value) -> bool,
    alone: bool,
    found: &mut BTreeSet<String>,
    nameless: &mut bool,
) {
    for route in routes {
        if has_sites(route) {
            each_routes(route, &mut |inner| {
                sites(inner, hit, false, found, nameless);
            });
        } else if hit(route) {
            let mut named = false;
            for host in hosts(route) {
                found.insert(host.to_owned());
                named = true;
            }
            *nameless |= !named && alone;
        }
    }
}

fn each_routes(value: &Value, run: &mut dyn FnMut(&[Value])) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                match inner.as_array() {
                    Some(routes) if key == "routes" => run(routes),
                    _ => each_routes(inner, run),
                }
            }
        }
        Value::Array(list) => list.iter().for_each(|v| each_routes(v, run)),
        _ => {}
    }
}

/// The configuration with the page: for the sites of what is stopped as their
/// answer when the service cannot be reached, for those set by hand in place
/// of the site. The cockpit and its login always stay. `None` if it is no
/// configuration of Caddy or no site is the cockpit; else the configuration
/// and whether any site got the page.
fn with_page(
    adapted: &str,
    own: &str,
    state: &State,
    answer: &dyn Fn(bool) -> Value,
) -> Option<(String, bool)> {
    let mut config: Value = serde_json::from_str(adapted).ok()?;
    let login = logins(&config, own)?;
    let host = own.split(':').next().unwrap_or(own);
    let kept = |route: &Value| {
        let mut to = BTreeSet::new();
        upstreams(route, false, &mut to);
        hosts(route).any(|h| h == host) || !to.is_disjoint(&login)
    };
    let dials = |route: &Value| {
        let mut to = BTreeSet::new();
        upstreams(route, false, &mut to);
        to
    };
    let by_hand = |route: &Value| {
        !kept(route)
            && state.manual.iter().any(|(target, gone)| {
                target == ALL
                    || hosts(route).any(|h| h == target)
                    || dials(route).iter().any(|dial| gone.takes(dial))
            })
    };
    let away = state.gone();
    let stopped = |route: &Value| !kept(route) && dials(route).iter().any(|d| away.takes(d));
    let before = config.clone();
    let mut errors = false;
    let servers = config.pointer_mut("/apps/http/servers")?.as_object_mut()?;
    let (manual_page, down_page) = (answer(true), answer(false));
    for server in servers.values_mut() {
        let Some(routes) = server["routes"].as_array_mut() else {
            continue;
        };
        let (mut found, mut nameless) = (BTreeSet::new(), false);
        if !away.empty() {
            sites(
                routes,
                &stopped,
                routes.len() == 1,
                &mut found,
                &mut nameless,
            );
        }
        if !state.manual.is_empty() {
            cover(routes, &by_hand, &manual_page);
        }
        if found.is_empty() && !nameless {
            continue;
        }
        errors = true;
        let mut when = json!({"expression": "{http.error.status_code} in [502, 503, 504]"});
        if !found.is_empty() {
            when["host"] = found.into_iter().collect();
        }
        let page = json!({"match": [when], "handle": [down_page], "terminal": true});
        // Before the site's own error pages.
        let error_routes = server
            .as_object_mut()?
            .entry("errors")
            .or_insert_with(|| json!({}))
            .as_object_mut()?
            .entry("routes")
            .or_insert_with(|| json!([]))
            .as_array_mut()?;
        error_routes.insert(0, page);
    }
    let changed = errors || config != before;
    Some((config.to_string(), changed))
}

/// What a visitor gets. No braces: Caddy would take them for placeholders.
fn answer(back: Option<&(String, i64)>) -> Value {
    let (english, german) = back.map_or_else(
        || (String::new(), String::new()),
        |(at, _)| {
            (
                format!(" Expected back around {at}."),
                format!(" Voraussichtlich gegen {at} Uhr wieder da."),
            )
        },
    );
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Maintenance</title><body style=\"font:18px/1.6 system-ui,sans-serif;max-width:32em;margin:18vh auto;padding:0 20px\"><h1>Maintenance</h1><p>The server is being looked after.{english}</p><p lang=\"de\">Der Server wird gerade gewartet.{german}</p>"
    );
    let retry = back.map_or(600, |(_, span)| (*span).max(60));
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

/// When the services are expected back, from the last runs.
fn expected(env: &Env<'_>, now: i64) -> Option<(String, i64)> {
    let span = usual(env, now)?;
    let at = jiff::Timestamp::from_second(now + span).ok()?;
    let at = at.to_zoned_datetime(env.zone.clone()).strftime("%H:%M");
    Some((at.to_string(), span))
}

/// Loads the normal configuration again; a restart of the proxy does too.
fn normal(env: &Env<'_>, name: &str) -> bool {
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
    docker(env, &reload, None).is_some() || docker(env, &["restart", name], None).is_some()
}

/// Tells the proxy what `state` says; `false` if it could not.
fn apply(env: &Env<'_>, state: &State) -> bool {
    if state.empty() {
        let done = normal(env, &state.proxy);
        if done {
            let _ = std::fs::remove_file(marker(env));
            env.logger.info("The proxy serves the sites again.");
        } else {
            env.logger.error(&format!(
                "The maintenance page could not be taken down; restart the container {}.",
                state.proxy
            ));
        }
        return done;
    }
    let loaded = load(env, state);
    if loaded.is_none() {
        env.logger
            .warn("The maintenance page could not be put up; it goes on without it.");
        // Nothing of what was told before may stay in front of a site.
        let _ = normal(env, &state.proxy);
    }
    loaded.is_some()
}

/// Whether any site got the page.
fn load(env: &Env<'_>, state: &State) -> Option<bool> {
    let (_, host, name) = proxy(env)?;
    let adapted = docker(
        env,
        &["exec", &name, "caddy", "adapt", "--config", FILE],
        None,
    )?;
    let back = state.back.clone();
    let page = |by_hand: bool| answer(back.as_ref().filter(|_| !by_hand));
    let (config, changed) = with_page(&adapted.stdout, &host, state, &page)?;
    docker(
        env,
        &["exec", "-i", &name, "caddy", "reload", "--config", "-"],
        Some(config.into_bytes()),
    )?;
    Some(changed)
}

fn containers(env: &Env<'_>) -> Option<String> {
    docker(env, &["ps", "--format", PS], None).map(|out| out.stdout)
}

/// Says that these projects are about to stop: their sites get the page as
/// soon as they cannot be reached. A failure is only a warning.
pub fn cover_stopping(env: &Env<'_>, now: i64, by: By, projects: &[String]) {
    let Some((_, _, name)) = proxy(env) else {
        return;
    };
    let Some(running) = containers(env) else {
        env.logger
            .warn("The containers could not be listed; no maintenance page.");
        return;
    };
    let mut state = read(env).unwrap_or_default();
    state.proxy = name;
    let mut added = Vec::new();
    for project in projects {
        let mut taken = gone(&running, std::slice::from_ref(project));
        if let Some(before) = state.run.get(project).or_else(|| state.held.get(project)) {
            taken.names.extend(before.names.iter().cloned());
            taken.ports.extend(before.ports.iter().cloned());
        }
        if taken.empty() {
            continue;
        }
        match by {
            By::Run => state.run.insert(project.clone(), taken),
            By::Hand => state.held.insert(project.clone(), taken),
        };
        added.push(project.clone());
    }
    if added.is_empty() {
        return;
    }
    if by == By::Run && state.back.is_none() {
        state.back = expected(env, now);
    }
    // Noted first: whatever happens now, it is taken back from the note.
    let loaded = write(env, &state).then(|| load(env, &state)).flatten();
    match loaded {
        Some(true) => env.logger.info(&format!(
            "The proxy shows the maintenance page for {} while it cannot be reached.",
            added.join(", ")
        )),
        Some(false) => {}
        None => env
            .logger
            .warn("The maintenance page could not be put up; it goes on without it."),
    }
}

fn change(env: &Env<'_>, edit: impl FnOnce(&mut State)) {
    let Some(mut state) = read(env) else {
        return;
    };
    let before = (state.run.len(), state.held.len(), state.manual.len());
    edit(&mut state);
    if state.run.is_empty() && state.held.is_empty() {
        state.back = None;
    }
    let after = (state.run.len(), state.held.len(), state.manual.len());
    if before != after || state.empty() {
        let _ = write(env, &state);
        apply(env, &state);
    }
}

/// These projects are back.
pub fn uncover(env: &Env<'_>, projects: &[String]) {
    change(env, |state| {
        for project in projects {
            state.run.remove(project);
            state.held.remove(project);
        }
    });
}

/// What a run took down stays stopped on purpose (`axiom stop`).
pub fn keep(env: &Env<'_>, projects: &[String]) {
    change(env, |state| {
        for project in projects {
            if let Some(gone) = state.run.remove(project) {
                state.held.insert(project.clone(), gone);
            }
        }
    });
}

/// A run is over: what it took down is no longer being looked after.
pub fn end_run(env: &Env<'_>) {
    change(env, |state| state.run.clear());
}

/// From the tick: tells a restarted proxy again and forgets what is over.
/// `busy`: a run holds the maintenance, its entries stay.
pub fn sync(env: &Env<'_>, busy: bool) {
    let Some(mut state) = read(env) else {
        return;
    };
    if busy {
        return;
    }
    let before = (state.run.len(), state.held.len());
    state.run.clear();
    // What runs again is not stopped any more.
    if !state.held.is_empty()
        && let Some(running) = containers(env)
    {
        state
            .held
            .retain(|project, _| gone(&running, std::slice::from_ref(project)).empty());
    }
    if state.held.is_empty() {
        state.back = None;
    }
    if before != (state.run.len(), state.held.len()) {
        let _ = write(env, &state);
    }
    apply(env, &state);
}

/// Whether the proxy can serve a page at all.
#[must_use]
pub fn possible(env: &Env<'_>) -> bool {
    let Some((_, host, name)) = proxy(env) else {
        return false;
    };
    docker(
        env,
        &["exec", &name, "caddy", "adapt", "--config", FILE],
        None,
    )
    .and_then(|out| serde_json::from_str(&out.stdout).ok())
    .and_then(|config| logins(&config, &host))
    .is_some()
}

/// The targets of the page set by hand (`axiom maintenance`).
#[must_use]
pub fn by_hand(paths: &crate::paths::Paths) -> Vec<String> {
    std::fs::read_to_string(paths.state_dir().join("maintenance-page"))
        .ok()
        .and_then(|text| serde_json::from_str::<State>(&text).ok())
        .map(|state| state.manual.into_keys().collect())
        .unwrap_or_default()
}

/// Puts the page by hand in front of `targets` (`all`, a Compose project,
/// `nextcloud-aio` or the host name of a site), whether they answer or not.
///
/// # Errors
/// No page can be served here, or a target names no site.
pub fn set_by_hand(env: &Env<'_>, targets: &[String]) -> Result<()> {
    let Some((_, host, name)) = proxy(env) else {
        return Err(Error::failure(
            "No maintenance page: it needs the cockpit ([web] host) and Caddy as its proxy, running.",
        ));
    };
    let running =
        containers(env).ok_or_else(|| Error::failure("The containers cannot be listed."))?;
    let adapted = docker(
        env,
        &["exec", &name, "caddy", "adapt", "--config", FILE],
        None,
    )
    .ok_or_else(|| Error::failure("Caddy does not accept its configuration."))?;
    let mut state = read(env).unwrap_or_default();
    state.proxy = name;
    for target in targets {
        let known = state
            .held
            .get(target)
            .or_else(|| state.manual.get(target))
            .cloned();
        let taken = if target == ALL {
            Gone::default()
        } else {
            let mut taken = gone(&running, std::slice::from_ref(target));
            if taken.empty() {
                taken = known.unwrap_or_default();
            }
            taken
        };
        let alone = State {
            proxy: String::new(),
            manual: BTreeMap::from([(target.clone(), taken.clone())]),
            ..State::default()
        };
        let page = answer(None);
        if !with_page(&adapted.stdout, &host, &alone, &|_| page.clone()).is_some_and(|(_, hit)| hit)
        {
            return Err(Error::usage(format!(
                "'{target}' leads to no site of Caddy (the cockpit and its login never get the page). Use 'all', the name of a running Compose project or the host name of a site."
            )));
        }
        state.manual.insert(target.clone(), taken);
    }
    if !write(env, &state) || !apply(env, &state) {
        return Err(Error::failure(
            "The maintenance page could not be put up; see the log.",
        ));
    }
    Ok(())
}

/// Takes the page by hand away from `targets`; without any from all.
///
/// # Errors
/// A target has none, or the proxy could not be told.
pub fn lift_by_hand(env: &Env<'_>, targets: &[String]) -> Result<()> {
    let Some(mut state) = read(env) else {
        return Err(Error::failure("No maintenance page is set by hand."));
    };
    if state.manual.is_empty() {
        return Err(Error::failure("No maintenance page is set by hand."));
    }
    if let Some(unknown) = targets
        .iter()
        .find(|t| t.as_str() != ALL && !state.manual.contains_key(*t))
    {
        return Err(Error::usage(format!(
            "No maintenance page is set by hand for '{unknown}'; set are: {}.",
            state.manual.keys().cloned().collect::<Vec<_>>().join(", ")
        )));
    }
    if targets.is_empty() || targets.iter().any(|t| t == ALL) {
        state.manual.clear();
    } else {
        state.manual.retain(|key, _| !targets.contains(key));
    }
    if !write(env, &state) || !apply(env, &state) {
        return Err(Error::failure(
            "The maintenance page could not be taken down; see the log.",
        ));
    }
    Ok(())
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

    fn state(held: &[(&str, Gone)], manual: &[(&str, Gone)]) -> State {
        let map = |list: &[(&str, Gone)]| {
            list.iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect()
        };
        State {
            held: map(held),
            manual: map(manual),
            ..State::default()
        }
    }

    fn made(config: &str, state: &State) -> Option<(Value, bool)> {
        with_page(
            config,
            "cockpit.example.org",
            state,
            &|by_hand| json!({"handler": "static_response", "by_hand": by_hand}),
        )
        .map(|(made, hit)| (serde_json::from_str(&made).unwrap(), hit))
    }

    /// The sites replaced by the page, and the hosts of the error routes.
    fn shown(made: &Value) -> (Vec<usize>, Vec<String>) {
        let server = &made["apps"]["http"]["servers"]["srv0"];
        let replaced = (0..4)
            .filter(|i| server["routes"][*i]["handle"][0]["handler"] == "static_response")
            .collect();
        let hosts = server["errors"]["routes"][0]["match"][0]["host"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| h.as_str().map(str::to_owned))
            .collect();
        (replaced, hosts)
    }

    const RUNNING: &str = "photos\tweb\tphotos\t\ncloud-1\tcloud\tcloud\t0.0.0.0:8080->80/tcp, [::]:8080->80/tcp\nlogin\tlogin\tauth\t\nnextcloud-aio-apache\t\t\t0.0.0.0:11000->11000/tcp\nnextcloud-aio-mastercontainer\t\tnextcloud-aio\t0.0.0.0:8443->8080/tcp\n";

    #[test]
    fn a_stopped_service_only_gets_the_page_when_it_cannot_be_reached() {
        // Incident 2026-12-27: while one service stood, every site was away.
        let photos = gone(RUNNING, &["photos".to_owned()]);
        let (config, hit) = made(&adapted(), &state(&[("photos", photos)], &[])).unwrap();
        assert!(hit);
        // No site is replaced: the page is only the answer to a failure.
        assert_eq!(
            shown(&config),
            (vec![], vec!["photos.example.org".to_owned()])
        );
        let route = &config["apps"]["http"]["servers"]["srv0"]["errors"]["routes"][0];
        assert_eq!(
            route["match"][0]["expression"],
            "{http.error.status_code} in [502, 503, 504]"
        );
        assert_eq!(route["handle"][0]["by_hand"], false);
    }

    #[test]
    fn names_and_published_ports_lead_to_their_project() {
        let cloud = gone(RUNNING, &["cloud".to_owned()]);
        assert!(cloud.takes("172.17.0.1:8080") && cloud.takes("host.docker.internal:8080"));
        // A published port counts for an address of the host only.
        assert!(!cloud.takes("elsewhere:8080"));
        // AIO's containers carry no project; its master container stays.
        let aio = gone(RUNNING, &[PROJECT.to_owned()]);
        assert!(aio.takes("nextcloud-aio-apache:11000") && aio.takes("localhost:11000"));
        assert!(!aio.takes("localhost:8443"));
        // Nothing of the proxy leads to it: no site is touched.
        let other = gone(RUNNING, &["other".to_owned()]);
        assert!(other.empty());
        let (config, hit) = made(&adapted(), &state(&[("other", other)], &[])).unwrap();
        assert!(!hit);
        assert_eq!(config, serde_json::from_str::<Value>(&adapted()).unwrap());
    }

    #[test]
    fn by_hand_it_replaces_the_sites_but_never_the_cockpit_and_its_login() {
        let (config, _) = made(&adapted(), &state(&[], &[(ALL, Gone::default())])).unwrap();
        assert_eq!(shown(&config), (vec![2, 3], vec![]));
        let routes = &config["apps"]["http"]["servers"]["srv0"]["routes"];
        // The names stay, so that their certificates do.
        assert_eq!(routes[3]["match"][0]["host"][0], "cloud.example.org");
        assert_eq!(routes[3]["handle"][0]["by_hand"], true);
        let one = state(&[], &[("cloud.example.org", Gone::default())]);
        assert_eq!(shown(&made(&adapted(), &one).unwrap().0).0, vec![3]);
        let photos = state(&[], &[("photos", gone(RUNNING, &["photos".to_owned()]))]);
        assert_eq!(shown(&made(&adapted(), &photos).unwrap().0).0, vec![2]);
        assert!(with_page("{}", "cockpit.example.org", &one, &|_| json!({})).is_none());
    }

    #[test]
    fn a_wildcard_site_gets_the_page_by_its_hosts() {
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
        let a = gone("a\ta\ta\t\n", &["a".to_owned()]);
        let (made_config, _) = made(&config, &state(&[("a", a.clone())], &[])).unwrap();
        assert_eq!(shown(&made_config).1, ["a.example.net"]);
        let (by_hand, _) = made(&config, &state(&[], &[("a", a)])).unwrap();
        let inner = &by_hand["apps"]["http"]["servers"]["srv0"]["routes"][1]["handle"][0]["routes"];
        assert_eq!(inner[0]["handle"][0]["handler"], "static_response");
        assert_eq!(inner[1]["handle"][0]["handler"], "reverse_proxy");
    }

    const COMPOSE_PS: &str = "docker ps --format {{.Names}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Label \"com.docker.compose.project\"}}\t{{.Ports}}";
    const LOAD: &str = "reload --config -";
    const NORMAL: &str = "--adapter caddyfile";

    fn web(b: &Bench) {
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
        b.route(COMPOSE_PS, "photos\tweb\tphotos\t\n");
    }

    macro_rules! env {
        ($b:ident, $env:ident) => {
            let facts = crate::record::Facts::from_env(&$b.paths);
            let $env = Env {
                paths: &$b.paths,
                runner: &$b.runner,
                logger: &$b.logger,
                notify: &$b.notify,
                history: Some(&$b.history),
                facts: &facts,
                now: 1_800_000_000,
                zone: jiff::tz::TimeZone::UTC,
                nightly_run_id: None,
                aio: false,
            };
        };
    }

    fn count(b: &Bench, part: &str) -> usize {
        b.runner
            .calls()
            .iter()
            .filter(|c| c.display().contains(part))
            .count()
    }

    #[test]
    fn a_run_covers_each_service_and_the_entry_ends_with_it() {
        let b = Bench::new();
        web(&b);
        // Two nights: the services were away for 10 and for 30 minutes.
        for (at, what) in [
            (0, "stop"),
            (600, "start"),
            (86_400, "stop"),
            (88_200, "start"),
        ] {
            b.history
                .try_record(
                    1_800_000_000 - 200_000 + at,
                    "svc",
                    None,
                    &[("n", "app".into()), ("st", what.into())],
                )
                .unwrap();
        }
        env!(b, env);
        assert_eq!(usual(&env, env.now), Some(1800));
        cover_stopping(&env, env.now, By::Run, &["photos".to_owned()]);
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
        // A busy run keeps its entry, the tick leaves it alone.
        sync(&env, true);
        assert_eq!(count(&b, NORMAL), 0);
        // After a run that died the tick takes it away.
        sync(&env, false);
        assert!(!marker(&env).exists());
        assert_eq!(count(&b, NORMAL), 1);
    }

    #[test]
    fn a_stop_by_hand_lasts_until_it_runs_again() {
        let b = Bench::new();
        web(&b);
        env!(b, env);
        cover_stopping(&env, env.now, By::Hand, &["photos".to_owned()]);
        end_run(&env);
        assert!(marker(&env).exists());
        // Still running (a stop that did nothing): forgotten by the tick.
        sync(&env, false);
        assert!(!marker(&env).exists());
    }

    #[test]
    fn by_hand_it_stays_until_it_is_lifted() {
        let b = Bench::new();
        web(&b);
        env!(b, env);
        assert!(set_by_hand(&env, &["nothing".to_owned()]).is_err());
        set_by_hand(&env, &["photos".to_owned()]).unwrap();
        assert_eq!(by_hand(&b.paths), ["photos"]);
        // Neither a run nor the tick takes it down, the tick tells it again.
        end_run(&env);
        uncover(&env, &["photos".to_owned()]);
        let before = count(&b, LOAD);
        sync(&env, false);
        assert_eq!(count(&b, LOAD), before + 1);
        assert_eq!(by_hand(&b.paths), ["photos"]);
        assert!(lift_by_hand(&env, &["cloud".to_owned()]).is_err());
        lift_by_hand(&env, &[]).unwrap();
        assert!(by_hand(&b.paths).is_empty() && !marker(&env).exists());
    }

    #[test]
    fn the_backup_stops_the_services_but_not_the_proxy() {
        let b = Bench::new();
        web(&b);
        b.route(COMPOSE_PS, "cloud\tweb\tapp\t\n");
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
        env!(b, env);
        let state = crate::state::RunState::new(b.paths.run_marker());
        let clock = || 1_800_000_000;
        let sleep = |_: Duration| {};
        let mut managed = crate::services::Managed::new(&env, &state, &files, &clock, &sleep);
        managed.keep_proxy();
        managed.begin().unwrap();
        assert!(managed.stop_files(&files), "{}", b.log.text());
        assert!(marker(&env).exists());
        assert!(managed.restore(false));
        assert!(!marker(&env).exists());
        let ran: Vec<String> = b.runner.calls().iter().map(Command::display).collect();
        let at = |part: &str| ran.iter().position(|c| c.contains(part));
        assert!(at("caddy/compose.yml down").is_none(), "{ran:#?}");
        // Told before the service goes, taken back after it runs again.
        assert!(at(LOAD) < at("app/compose.yml down"));
        assert!(at(NORMAL) > at("app/compose.yml up"));
    }
}
