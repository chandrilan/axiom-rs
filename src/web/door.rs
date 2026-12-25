//! Which services the login stands before (V-353): read from the loaded
//! configuration of Caddy, not guessed from requests. Only names are kept;
//! the configuration itself may hold secrets and is dropped at once.

use super::stacks::Found;
use super::store::Store;
use super::{Env, stacks::Container};
use crate::error::Result;
use crate::exec::Command;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// How often Caddy is asked.
const EVERY: i64 = 600;
/// Where the image of Caddy looks for its configuration.
const FILE: &str = "/etc/caddy/Caddyfile";

/// Container behind the proxy → the login before it, and without one.
#[derive(Debug, Default, PartialEq, Eq)]
struct Doors {
    login: BTreeMap<String, String>,
    open: BTreeSet<String>,
    /// Container → the names under which the proxy leads to it.
    names: BTreeMap<String, BTreeSet<String>>,
}

/// `authelia:9091` → `authelia`; sockets have no container.
fn host(dial: &str) -> Option<&str> {
    dial.rsplit_once(':')
        .map(|(host, _)| host)
        .filter(|h| !h.contains('/'))
}

fn walk(routes: &Value, before: Option<&str>, hosts: &[String], doors: &mut Doors) {
    // What asks for permission guards everything after it in the same list.
    let mut before = before.map(str::to_owned);
    for route in routes.as_array().into_iter().flatten() {
        let own: Vec<String> = route["match"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["host"].as_array())
            .flatten()
            .filter_map(|h| h.as_str().map(str::to_owned))
            .collect();
        let hosts = if own.is_empty() {
            hosts
        } else {
            own.as_slice()
        };
        for handler in route["handle"].as_array().into_iter().flatten() {
            let dials = || {
                handler["upstreams"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|u| host(u["dial"].as_str()?))
            };
            match handler["handler"].as_str() {
                // `forward_auth`: asks another address and goes on if it agrees.
                Some("reverse_proxy")
                    if handler["handle_response"].is_array()
                        && handler["rewrite"]["uri"].is_string() =>
                {
                    if let Some(login) = dials().next() {
                        before = Some(login.to_owned());
                    }
                }
                Some("reverse_proxy") => {
                    for name in dials() {
                        doors
                            .names
                            .entry(name.to_owned())
                            .or_default()
                            .extend(hosts.iter().cloned());
                        match &before {
                            Some(login) => {
                                doors.login.insert(name.to_owned(), login.clone());
                            }
                            None => {
                                doors.open.insert(name.to_owned());
                            }
                        }
                    }
                }
                Some("subroute") => walk(&handler["routes"], before.as_deref(), hosts, doors),
                _ => {}
            }
        }
    }
}

fn parse(text: &str) -> Option<Doors> {
    let config: Value = serde_json::from_str(text).ok()?;
    let servers = config["apps"]["http"]["servers"].as_object()?;
    let mut doors = Doors::default();
    for server in servers.values() {
        walk(&server["routes"], None, &[], &mut doors);
    }
    Some(doors)
}

/// Per project: the login, the containers behind it, and whether there is
/// also a way without it.
fn projects(doors: &Doors, found: &Found) -> Value {
    let mut list: BTreeMap<&str, (&str, Vec<&str>, bool)> = BTreeMap::new();
    for (name, login) in &doors.login {
        if let (Some(id), Some(login)) = (found.stack_of(name), found.stack_of(login))
            && id != login
        {
            let entry = list.entry(id).or_insert((login, Vec::new(), false));
            entry.1.push(name);
        }
    }
    for name in &doors.open {
        if let Some(entry) = found.stack_of(name).and_then(|id| list.get_mut(id)) {
            entry.2 = true;
        }
    }
    list.into_iter()
        .map(|(id, (login, behind, open))| {
            (
                id.to_owned(),
                json!({"login": login, "behind": behind, "open": open}),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Per project the names under which the proxy leads to it.
fn domains(doors: &Doors, found: &Found) -> Value {
    let mut list: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (name, hosts) in &doors.names {
        if let Some(id) = found.stack_of(name) {
            list.entry(id)
                .or_default()
                .extend(hosts.iter().map(String::as_str));
        }
    }
    json!(list)
}

/// What stands behind a login and under which names. If Caddy cannot be asked, the last answer
/// counts, and `null` if there is none.
///
/// # Errors
/// The database cannot be written.
pub fn read(env: &Env<'_>, store: &Store, found: &Found) -> Result<(Value, Value)> {
    let kept = store
        .get("doors")
        .and_then(|t| serde_json::from_str::<(i64, Value, Value)>(&t).ok());
    if let Some((at, value, names)) = &kept
        && (0..EVERY).contains(&(env.now - at))
    {
        return Ok((value.clone(), names.clone()));
    }
    let old = kept.map_or((Value::Null, Value::Null), |(_, value, names)| {
        (value, names)
    });
    let caddy = |c: &&Container| c.state != "down" && c.image.contains("caddy");
    let Some(container) = found
        .stacks
        .get(&env.settings.proxy)
        .and_then(|s| s.containers.iter().find(caddy))
    else {
        return Ok(old);
    };
    let command = Command::new(
        "docker",
        &["exec", &container.name, "caddy", "adapt", "--config", FILE],
        Duration::from_secs(20),
    );
    let doors = env
        .runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)
        .and_then(|out| parse(&out.stdout));
    let (value, names) = doors.map_or(old, |doors| {
        (projects(&doors, found), domains(&doors, found))
    });
    store.put("doors", &json!([env.now, value, names]).to_string())?;
    Ok((value, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape `caddy adapt` 2.11 prints for `forward_auth` in a `handle`.
    #[test]
    fn the_login_guards_what_follows_it_and_nothing_else() {
        let auth = json!({"handler": "reverse_proxy", "handle_response": [{}],
            "rewrite": {"method": "GET", "uri": "/api/authz/forward-auth"},
            "upstreams": [{"dial": "authelia:9091"}]});
        let to = |dial: &str| json!({"handler": "reverse_proxy", "upstreams": [{"dial": dial}]});
        let sub = |routes: Value| json!({"handle": [{"handler": "subroute", "routes": routes}]});
        let config = json!({"apps": {"http": {"servers": {"srv0": {"routes": [
            sub(json!([
                // At home without the login, from outside with it.
                sub(json!([{"handle": [to("beszel:8090")]}])),
                sub(json!([{"handle": [auth]}, {"handle": [to("beszel:8090")]}])),
            ])),
            sub(json!([{"handle": [auth, to("matrix-admin:8080")]}])),
            sub(json!([{"handle": [to("matrix-synapse:8008")]}])),
            sub(json!([{"handle": [to("unix//run/x.sock")]}, {"handle": [to("authelia:9091")]}])),
        ]}}}}});
        let doors = parse(&config.to_string()).unwrap();
        assert_eq!(
            doors.login.keys().collect::<Vec<_>>(),
            ["beszel", "matrix-admin"]
        );
        assert_eq!(
            doors.open.iter().collect::<Vec<_>>(),
            ["authelia", "beszel", "matrix-synapse"]
        );
        assert_eq!(parse("{}"), None);
        let named = json!({"apps": {"http": {"servers": {"srv0": {"routes": [
            {"match": [{"host": ["cloud.example.org"]}], "handle": [{"handler": "subroute",
                "routes": [{"handle": [to("app:80")]}]}]},
        ]}}}}});
        let doors = parse(&named.to_string()).unwrap();
        assert!(doors.names["app"].contains("cloud.example.org"));
    }
}
