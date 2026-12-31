//! Who came in, who was locked out, what is open and who changed something
//! (V-346): the decisions of `CrowdSec`, logins over SSH and the changes in
//! the second lock from the journal, the open ports from the Pi, commands
//! from the history. Reads only; names a stranger tried are never kept,
//! because people type passwords there.

use super::Env;
use super::pack::{PRIVATE, network_of};
use super::place::{Place, Places};
use super::store::{Store, failed};
use super::view::rows;
use crate::error::Result;
use crate::exec::Command;
use crate::history::Query;
use rusqlite::params;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

const DAY: i64 = 86_400;
/// How often the programs are asked, in seconds.
const EVERY: i64 = 300;
/// So far back the first look at the journal goes, in days.
const FIRST: i64 = 7;
/// What the lines of the second lock about a change begin with.
pub const CHANGE: &str = "axiom web gate: change ";

/// Logins and tries of one day: user (empty for a stranger), address, how.
type Logins = BTreeMap<(i64, String, String, String), (i64, i64, i64)>;

/// What a line of the SSH service says.
#[derive(Debug, PartialEq, Eq)]
enum Said<'a> {
    In {
        user: &'a str,
        how: &'a str,
        ip: &'a str,
        port: &'a str,
    },
    Refused {
        ip: &'a str,
        port: &'a str,
    },
}

fn ssh(line: &str) -> Option<Said<'_>> {
    const REFUSED: [&str; 6] = [
        "Failed ",
        "Invalid user ",
        "Connection closed by ",
        "Connection reset by ",
        "Disconnected from ",
        "Disconnecting ",
    ];
    // From the end: a stranger chooses the name in the middle.
    let (before, after) = line.rsplit_once(" port ")?;
    let ip = before.rsplit(' ').next()?;
    ip.parse::<std::net::IpAddr>().ok()?;
    let port = after.split([' ', ':']).next()?;
    if let Some(rest) = line.strip_prefix("Accepted ") {
        let (how, rest) = rest.split_once(" for ")?;
        let (user, _) = rest.split_once(" from ")?;
        return Some(Said::In {
            user,
            how,
            ip,
            port,
        });
    }
    let stranger = REFUSED.iter().any(|p| line.starts_with(p))
        && ["Failed ", "nvalid user ", " authenticating user "]
            .iter()
            .any(|p| line.contains(p));
    stranger.then_some(Said::Refused { ip, port })
}

/// What the journal had since the last look.
#[derive(Default)]
struct Journal {
    logins: Logins,
    /// Time and the words of the second lock.
    changes: Vec<(i64, Value)>,
    cursor: Option<String>,
}

fn journal(text: &str) -> Journal {
    let mut found = Journal::default();
    // One connection says several lines; it counts once.
    let mut refused: BTreeMap<(String, String), i64> = BTreeMap::new();
    let add = |logins: &mut Logins, t: i64, user: &str, ip: &str, how: &str| {
        let key = (
            t - t.rem_euclid(DAY),
            user.to_owned(),
            ip.to_owned(),
            how.to_owned(),
        );
        let sum = logins.entry(key).or_insert((0, t, t));
        *sum = (sum.0 + 1, sum.1.min(t), sum.2.max(t));
    };
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let field = |key: &str| entry.get(key).and_then(Value::as_str);
        if let Some(cursor) = field("__CURSOR") {
            found.cursor = Some(cursor.to_owned());
        }
        let (Some(message), Some(time)) = (
            field("MESSAGE"),
            field("__REALTIME_TIMESTAMP").and_then(|t| t.parse::<i64>().ok()),
        ) else {
            continue;
        };
        let time = time / 1_000_000;
        if field("_SYSTEMD_UNIT") == Some("axiom-gate.service") {
            let change = message
                .strip_prefix(CHANGE)
                .and_then(|t| serde_json::from_str(t).ok());
            found.changes.extend(change.map(|c| (time, c)));
            continue;
        }
        match ssh(message) {
            Some(Said::In {
                user,
                how,
                ip,
                port,
            }) => {
                refused.remove(&(ip.to_owned(), port.to_owned()));
                add(&mut found.logins, time, user, ip, how);
            }
            Some(Said::Refused { ip, port }) => {
                refused
                    .entry((ip.to_owned(), port.to_owned()))
                    .or_insert(time);
            }
            None => {}
        }
    }
    for ((ip, _), time) in refused {
        add(&mut found.logins, time, "", &ip, "refused");
    }
    found
}

fn keep(store: &Store, logins: &Logins) -> Result<()> {
    for ((day, user, ip, how), (n, first, last)) in logins {
        store
            .db
            .execute(
                "INSERT INTO ssh VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT DO UPDATE SET
                 n = n + excluded.n, first = MIN(first, excluded.first), last = MAX(last, excluded.last)",
                params![day, user, ip, how, n, first, last],
            )
            .map_err(failed)?;
    }
    Ok(())
}

/// Where the news of the cockpit wait for the message.
const NEWS: &str = "gate-news";

/// The news of the cockpit since the last call, one per line.
///
/// # Errors
/// The database cannot be written.
pub fn news(store: &Store) -> Result<String> {
    let news = store.get(NEWS).unwrap_or_default();
    if !news.is_empty() {
        store.put(NEWS, "")?;
    }
    Ok(news)
}

fn read_journal(env: &Env<'_>, store: &Store) -> Result<()> {
    let from = store.get("journal").map_or_else(
        || format!("--since=@{}", env.now - FIRST * DAY),
        |cursor| format!("--after-cursor={cursor}"),
    );
    let command = Command::new(
        "journalctl",
        &[
            "--quiet",
            "--no-pager",
            "--output=json",
            "--output-fields=MESSAGE,_SYSTEMD_UNIT",
            &from,
            "_COMM=sshd",
            "_UID=0",
            "+",
            "_COMM=sshd-session",
            "_UID=0",
            "+",
            "_SYSTEMD_UNIT=axiom-gate.service",
        ],
        Duration::from_secs(40),
    );
    let Some(out) = env
        .runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)
    else {
        return Ok(());
    };
    let found = journal(&out.stdout);
    let Some(cursor) = &found.cursor else {
        return Ok(());
    };
    // Together with the place in the journal: nothing counts twice.
    let step = store.db.unchecked_transaction().map_err(failed)?;
    keep(store, &found.logins)?;
    // A new passkey or unlocked browser is also told by message; the first
    // reading covers weeks, that is old news.
    if store.get("journal").is_some() {
        let mut news = store.get(NEWS).unwrap_or_default();
        for (_, change) in &found.changes {
            let word = |key: &str| change.get(key).and_then(Value::as_str).unwrap_or("");
            let what = match word("a") {
                "passkey-added" => "a new passkey",
                "code" | "passkey" => "a browser was unlocked",
                _ => continue,
            };
            let _ = writeln!(
                news,
                "{what}: user {}, {}",
                word("u").chars().take(60).collect::<String>(),
                word("b").chars().take(60).collect::<String>()
            );
        }
        store.put(NEWS, &news)?;
    }
    store.put("journal", cursor)?;
    step.commit().map_err(failed)?;
    for (time, change) in &found.changes {
        let word = |key: &str| {
            let text = change.get(key).and_then(Value::as_str).unwrap_or("");
            json!(text.chars().take(60).collect::<String>())
        };
        if let Some(history) = env.history {
            history.record(
                env.logger,
                *time,
                "web",
                None,
                &[("a", word("a")), ("u", word("u")), ("b", word("b"))],
            );
        }
    }
    Ok(())
}

/// `3h59m12.5s`, as Go writes a time span.
fn span(text: &str) -> Option<i64> {
    let mut sum = 0;
    let mut number = String::new();
    for c in text.chars() {
        let unit = match c {
            '0'..='9' | '.' => {
                number.push(c);
                continue;
            }
            '-' => return Some(0),
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        let whole = number.split('.').next()?.parse::<i64>().ok();
        sum += whole?.checked_mul(unit)?;
        number.clear();
        // `120ms` would be read as minutes; so short does not matter.
        if text.ends_with("ms") && unit == 60 && !text.contains('h') {
            return Some(0);
        }
    }
    number.is_empty().then_some(sum)
}

/// One decision: address, reason, when, until, what is done, tries before.
#[derive(Debug, PartialEq, Eq)]
struct Ban {
    ip: String,
    why: String,
    since: i64,
    until: i64,
    kind: String,
    events: i64,
}

/// Reads `cscli decisions list -o json`; without any it prints `null`.
fn bans(text: &str, now: i64) -> Option<Vec<Ban>> {
    let alerts: Option<Vec<Value>> = serde_json::from_str(text.trim()).ok()?;
    let mut list = Vec::new();
    for alert in alerts.unwrap_or_default() {
        let since = alert["created_at"]
            .as_str()
            .and_then(|t| t.parse::<jiff::Timestamp>().ok())
            .map_or(now, jiff::Timestamp::as_second);
        for one in alert["decisions"].as_array().into_iter().flatten() {
            let word = |key: &str| one[key].as_str().unwrap_or("").to_owned();
            if one["simulated"] == true || word("value").is_empty() {
                continue;
            }
            list.push(Ban {
                ip: word("value"),
                why: word("scenario"),
                since,
                until: now + span(&word("duration")).unwrap_or(0),
                kind: word("type"),
                events: alert["events_count"].as_i64().unwrap_or(0),
            });
        }
    }
    Some(list)
}

/// Everything `CrowdSec` noticed about one address (V-681).
#[derive(Default)]
struct Seen {
    country: String,
    network: String,
    alerts: i64,
    events: i64,
    first: i64,
    last: i64,
    until: i64,
    reasons: BTreeMap<String, i64>,
    /// Paths, programs and names asked for; the first few of each.
    paths: Vec<String>,
    programs: Vec<String>,
    hosts: Vec<String>,
}

const PATHS: usize = 15;
const FEW: usize = 3;

fn note(list: &mut Vec<String>, value: &str, most: usize) {
    let value: String = value.chars().take(160).collect();
    if !value.is_empty() && list.len() < most && !list.contains(&value) {
        list.push(value);
    }
}

/// Reads `cscli alerts list -o json` into one row per address, the latest
/// first: `[ip, country, network, alerts, events, first, last, blocked until,
/// [[reason, count]], paths, programs, hosts]`.
fn noticed(text: &str, now: i64) -> Option<Vec<Value>> {
    let alerts: Option<Vec<Value>> = serde_json::from_str(text.trim()).ok()?;
    let mut all: BTreeMap<String, Seen> = BTreeMap::new();
    for alert in alerts.unwrap_or_default() {
        let source = &alert["source"];
        let Some(ip) = source["ip"].as_str().filter(|ip| !ip.is_empty()) else {
            continue;
        };
        if alert["simulated"] == true {
            continue;
        }
        let at = |key: &str| {
            alert[key]
                .as_str()
                .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                .map(jiff::Timestamp::as_second)
        };
        let time = at("stop_at").or_else(|| at("created_at")).unwrap_or(now);
        let seen = all.entry(ip.to_owned()).or_default();
        let word = |key: &str| source[key].as_str().unwrap_or("").to_owned();
        seen.country = word("cn");
        seen.network = word("as_name");
        seen.alerts += 1;
        seen.events += alert["events_count"].as_i64().unwrap_or(0);
        let began = at("start_at").unwrap_or(time);
        seen.first = if seen.first == 0 {
            began
        } else {
            seen.first.min(began)
        };
        seen.last = seen.last.max(time);
        let reason = alert["scenario"].as_str().unwrap_or("");
        *seen.reasons.entry(reason.to_owned()).or_default() += 1;
        for one in alert["decisions"].as_array().into_iter().flatten() {
            let left = one["duration"].as_str().and_then(span).unwrap_or(0);
            if left > 0 && one["simulated"] != true {
                seen.until = seen.until.max(now + left);
            }
        }
        // A list of values as a string of JSON.
        for meta in alert["meta"].as_array().into_iter().flatten() {
            if meta["key"] != "target_uri" {
                continue;
            }
            let paths: Vec<String> = meta["value"]
                .as_str()
                .and_then(|v| serde_json::from_str(v).ok())
                .unwrap_or_default();
            for path in paths {
                note(&mut seen.paths, &path, PATHS);
            }
        }
        for event in alert["events"].as_array().into_iter().flatten() {
            for meta in event["meta"].as_array().into_iter().flatten() {
                let value = meta["value"].as_str().unwrap_or("");
                match meta["key"].as_str() {
                    Some("http_path") => note(&mut seen.paths, value, PATHS),
                    Some("http_user_agent") => note(&mut seen.programs, value, FEW),
                    Some("target_fqdn") => note(&mut seen.hosts, value, FEW),
                    _ => {}
                }
            }
        }
    }
    let mut list: Vec<(String, Seen)> = all.into_iter().collect();
    list.sort_by_key(|(_, s)| std::cmp::Reverse(s.last));
    Some(
        list.into_iter()
            .map(|(ip, s)| {
                let reasons: Vec<(String, i64)> = s.reasons.into_iter().collect();
                json!([
                    ip, s.country, s.network, s.alerts, s.events, s.first, s.last, s.until,
                    reasons, s.paths, s.programs, s.hosts
                ])
            })
            .collect(),
    )
}

fn read_alerts(env: &Env<'_>, store: &Store) -> Result<()> {
    let command = Command::new(
        "cscli",
        &[
            "alerts", "list", "--since", "720h", "--limit", "1000", "-o", "json",
        ],
        Duration::from_mins(1),
    );
    let list = env
        .runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)
        .and_then(|out| noticed(&out.stdout, env.now));
    store.put("alerts", &json!(list).to_string())
}

/// Nextcloud of the All-in-One, the only other service with lasting blocks.
pub const NEXTCLOUD: &str = "nextcloud-aio-nextcloud";
/// So many addresses are asked about, each costs a second or so.
const ASKED: usize = 10;

/// `occ` of Nextcloud on one address.
#[must_use]
pub fn occ<'a>(what: &'a str, ip: &'a str) -> [&'a str; 9] {
    [
        "exec",
        "--user",
        "www-data",
        NEXTCLOUD,
        "php",
        "occ",
        what,
        ip,
        "--output=json",
    ]
}

/// Which addresses Nextcloud slows down (V-681), as `[ip, attempts]`. It has
/// no list, so it is asked about those that are blocked now or were refused
/// by it in the last day.
fn read_nextcloud(env: &Env<'_>, store: &Store) -> Result<()> {
    let mut addresses: Vec<String> = store
        .get("bans")
        .and_then(|t| serde_json::from_str::<Option<Vec<Vec<Value>>>>(&t).ok())
        .flatten()
        .into_iter()
        .flatten()
        .filter_map(|row| row.first()?.as_str().map(str::to_owned))
        .collect();
    let refused = rows(
        store,
        "SELECT ip FROM req WHERE t >= ?1 AND stack LIKE '%nextcloud%' AND status IN (401, 429)
         AND src != 'server' GROUP BY ip ORDER BY COUNT(*) DESC LIMIT 10",
        &[&(env.now - DAY)],
        1,
    )?;
    addresses.extend(
        refused
            .iter()
            .filter_map(|row| row[0].as_str().map(str::to_owned)),
    );
    let mut asked = std::collections::BTreeSet::new();
    addresses.retain(|ip| ip.parse::<std::net::IpAddr>().is_ok() && asked.insert(ip.clone()));
    let mut found = Vec::new();
    for ip in addresses.iter().take(ASKED) {
        let command = Command::new(
            "docker",
            &occ("security:bruteforce:attempts", ip),
            Duration::from_secs(30),
        );
        let Some(attempts) = env
            .runner
            .run(&command)
            .ok()
            .filter(crate::exec::Output::success)
            .and_then(|out| attempts(&out.stdout))
        else {
            // No Nextcloud, or it does not answer.
            break;
        };
        if attempts > 0 {
            found.push(json!([ip, attempts]));
        }
    }
    store.put("nextcloud", &json!(found).to_string())
}

/// The count in `{"bypass-listed":false,"attempts":0,"delay":0}`.
fn attempts(text: &str) -> Option<i64> {
    serde_json::from_str::<Value>(text.trim()).ok()?["attempts"].as_i64()
}

fn read_bans(env: &Env<'_>, store: &Store) -> Result<()> {
    let command = Command::new(
        "cscli",
        &["decisions", "list", "-o", "json"],
        Duration::from_secs(30),
    );
    let list = env
        .runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)
        .and_then(|out| bans(&out.stdout, env.now));
    let step = store.db.unchecked_transaction().map_err(failed)?;
    for ban in list.iter().flatten() {
        step.execute(
            "INSERT INTO ban VALUES (?1,?2,?3,?4) ON CONFLICT DO UPDATE SET until = excluded.until",
            params![ban.since, ban.ip, ban.why, ban.until],
        )
        .map_err(failed)?;
    }
    let shown = list.map(|l| {
        l.iter()
            .map(|b| json!([b.ip, b.why, b.since, b.until, b.kind, b.events]))
            .collect::<Vec<_>>()
    });
    store.put("bans", &json!(shown).to_string())?;
    step.commit().map_err(failed)
}

/// Shortens the addresses of strangers that are older than those of the
/// requests may be (V-350).
fn shorten(env: &Env<'_>, store: &Store, places: &Places) -> Result<()> {
    let limit = env.now - env.now.rem_euclid(DAY) - PRIVATE;
    let done = store
        .get("safety-short")
        .and_then(|t| t.parse::<i64>().ok())
        .unwrap_or(0);
    if done >= limit {
        return Ok(());
    }
    let private = |ip: &str| {
        (places.of(ip) == Place::Outside && !env.settings.devices.contains_key(ip))
            .then(|| network_of(ip))
            .filter(|short| short != ip)
    };
    let step = store.db.unchecked_transaction().map_err(failed)?;
    let old = rows(
        store,
        "SELECT day, user, ip, how, n, first, last FROM ssh WHERE day >= ?1 AND day < ?2",
        &[&done, &limit],
        7,
    )?;
    for row in &old {
        let text = |i: usize| row[i].as_str().unwrap_or("").to_owned();
        let number = |i: usize| row[i].as_i64().unwrap_or(0);
        let Some(short) = private(&text(2)) else {
            continue;
        };
        step.execute(
            "DELETE FROM ssh WHERE day = ?1 AND user = ?2 AND ip = ?3 AND how = ?4",
            params![number(0), text(1), text(2), text(3)],
        )
        .map_err(failed)?;
        let key = (number(0), text(1), short, text(3));
        keep(
            store,
            &Logins::from([(key, (number(4), number(5), number(6)))]),
        )?;
    }
    for row in rows(
        store,
        "SELECT DISTINCT ip FROM ban WHERE t >= ?1 AND t < ?2",
        &[&done, &limit],
        1,
    )? {
        let ip = row[0].as_str().unwrap_or("");
        if let Some(short) = private(ip) {
            step.execute(
                "UPDATE OR REPLACE ban SET ip = ?1 WHERE ip = ?2 AND t < ?3",
                params![short, ip, limit],
            )
            .map_err(failed)?;
        }
    }
    store.put("safety-short", &limit.to_string())?;
    step.commit().map_err(failed)
}

/// The table `authelia storage bans user|ip list` prints, as
/// `[id, who, expires, source, reason]`; the columns stand under their
/// headings. `None` if it is no such table.
fn blocked(text: &str) -> Option<Vec<[String; 5]>> {
    let mut lines = text.lines().skip_while(|l| l.trim().is_empty());
    let head = lines.next()?;
    if head.trim() == "No results." {
        return Some(Vec::new());
    }
    let starts: Vec<usize> = ["ID", "Expires", "Source", "Reason"]
        .iter()
        .map(|name| head.find(name))
        .collect::<Option<_>>()?;
    let who = head.find("Username").or_else(|| head.find("IP"))?;
    let at = [starts[0], who, starts[1], starts[2], starts[3]];
    let mut list = Vec::new();
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let signs: Vec<char> = line.chars().collect();
        let part = |n: usize| {
            let from = at[n].min(signs.len());
            let to = at.get(n + 1).map_or(signs.len(), |x| (*x).min(signs.len()));
            signs[from..to.max(from)]
                .iter()
                .collect::<String>()
                .trim()
                .to_owned()
        };
        let row = [part(0), part(1), part(2), part(3), part(4)];
        if row[0].parse::<u32>().is_err() {
            return None;
        }
        list.push(row);
    }
    Some(list)
}

/// Who the login service blocks now, as `[kind, id, who, expires, source,
/// reason]`; nothing without one that answers (V-684).
fn read_blocked(env: &Env<'_>, store: &Store) -> Result<()> {
    let found = super::logins::docker(env, &super::logins::PS).and_then(|list| {
        let name = super::logins::container(&list)?;
        let mut rows = Vec::new();
        for kind in ["user", "ip"] {
            let out = super::logins::docker(
                env,
                &["exec", name, "authelia", "storage", "bans", kind, "list"],
            )?;
            for [id, who, expires, source, reason] in blocked(&out)? {
                rows.push(json!([kind, id, who, expires, source, reason]));
            }
        }
        Some(rows)
    });
    store.put("blocked", &json!(found).to_string())
}

/// Where a lifted block leaves word, so that the lists are read at once.
#[must_use]
pub fn again(paths: &crate::paths::Paths) -> std::path::PathBuf {
    paths.state_dir().join("web-safety-again")
}

/// Asks the programs, every few minutes.
///
/// # Errors
/// The database cannot be written. A program that does not answer is only
/// missing.
pub fn record(env: &Env<'_>, store: &Store, places: &Places) -> Result<()> {
    let asked = std::fs::remove_file(again(env.paths)).is_ok();
    let last = store.get("safety").and_then(|t| t.parse::<i64>().ok());
    if !asked && last.is_some_and(|t| (0..EVERY).contains(&(env.now - t))) {
        return Ok(());
    }
    store.put("safety", &env.now.to_string())?;
    read_journal(env, store)?;
    read_bans(env, store)?;
    read_alerts(env, store)?;
    read_blocked(env, store)?;
    read_nextcloud(env, store)?;
    shorten(env, store, places)
}

/// What the page shows; `country` names the one of an address.
///
/// # Errors
/// The database cannot be read.
pub fn read(env: &Env<'_>, store: &Store, country: &dyn Fn(&str) -> String) -> Result<Value> {
    let named = |mut list: Vec<Vec<Value>>, ip: usize| {
        for row in &mut list {
            let found = country(row[ip].as_str().unwrap_or(""));
            row.push(json!(found));
        }
        list
    };
    let month = env.now - env.now.rem_euclid(DAY) - 30 * DAY;
    let logins = rows(
        store,
        "SELECT user, ip, how, SUM(n), MIN(first), MAX(last) FROM ssh
         WHERE day >= ?1 AND how != 'refused' GROUP BY 1, 2, 3 ORDER BY 6 DESC LIMIT 60",
        &[&month],
        6,
    )?;
    let refused = rows(
        store,
        "SELECT ip, SUM(n), MIN(first), MAX(last) FROM ssh
         WHERE day >= ?1 AND how = 'refused' GROUP BY 1 ORDER BY 2 DESC LIMIT 12",
        &[&month],
        4,
    )?;
    let days = rows(
        store,
        "SELECT day, SUM(n), COUNT(*) FROM ssh WHERE day >= ?1 AND how = 'refused'
         GROUP BY 1 ORDER BY 1",
        &[&month],
        3,
    )?;
    let banned = rows(
        store,
        "SELECT t / 86400 * 86400, why, COUNT(*) FROM ban WHERE t >= ?1 GROUP BY 1, 2 ORDER BY 1",
        &[&month],
        3,
    )?;
    let bans = store
        .get("bans")
        .and_then(|t| serde_json::from_str::<Option<Vec<Vec<Value>>>>(&t).ok())
        .flatten()
        .map(|list| {
            let open = |row: &Vec<Value>| row.get(3).and_then(Value::as_i64) > Some(env.now);
            named(list.into_iter().filter(open).collect(), 0)
        });
    // An address ends the row with its country.
    let blocked = store
        .get("blocked")
        .and_then(|t| serde_json::from_str::<Option<Vec<Vec<Value>>>>(&t).ok())
        .flatten()
        .map(|list| named(list, 2));
    let noticed = store
        .get("alerts")
        .and_then(|t| serde_json::from_str::<Option<Vec<Value>>>(&t).ok())
        .flatten();
    let nextcloud = store
        .get("nextcloud")
        .and_then(|t| serde_json::from_str::<Vec<Vec<Value>>>(&t).ok())
        .map(|list| named(list, 0));
    let mut log: Vec<Value> = Vec::new();
    for kind in ["cmd", "web"] {
        let found = env.history.and_then(|h| {
            h.events(&Query {
                kind: Some(kind.to_owned()),
                since: Some(env.now - 90 * DAY),
                until: None,
            })
            .ok()
        });
        log.extend(found.unwrap_or_default().iter().rev().take(200).map(|e| {
            let word = |key: &str| e.data.get(key).and_then(Value::as_str).unwrap_or("");
            let what = word(if kind == "cmd" { "c" } else { "a" });
            json!([e.time, kind, what, word("u"), word("b")])
        }));
    }
    log.sort_by_key(|e| std::cmp::Reverse(e[0].as_i64()));
    log.truncate(200);
    let ports = crate::offsite::OpenPorts::read(env.paths)
        .map(|p| json!({"at": p.at, "checked": p.checked, "v4": p.v4, "v6": p.v6}));
    // Only of the addresses somebody is held for (V-707).
    let cities = super::city::Cities::open(&env.paths.root().join(super::city::FILE)).map(|c| {
        let listed = |list: &Option<Vec<Vec<Value>>>, at: usize| {
            let rows = list.iter().flatten();
            rows.filter_map(|r| r.get(at)?.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        let mut ips = listed(&bans, 0);
        ips.extend(listed(&blocked, 2));
        ips.extend(listed(&nextcloud, 0));
        let seen = noticed.iter().flatten();
        ips.extend(seen.filter_map(|r| r.get(0)?.as_str().map(str::to_owned)));
        let found = ips
            .into_iter()
            .filter_map(|ip| c.of(&ip).map(|city| (ip, city)));
        found.collect::<std::collections::BTreeMap<_, _>>()
    });
    Ok(json!({
        "cities": cities, "bans": bans, "noticed": noticed, "nextcloud": nextcloud, "blocked": blocked, "banned": banned, "logins": named(logins, 1), "refused": named(refused, 0),
        "days": days, "ports": ports, "wanted": env.settings.ports, "log": log,
        "service": super::logins::read(env, country),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    /// 2026-12-23 11:00 UTC.
    const NOW: i64 = 1_798_023_600;

    fn entry(time: i64, unit: &str, message: &str) -> String {
        json!({
            "__CURSOR": format!("s=1;t={time}"), "__REALTIME_TIMESTAMP": format!("{time}000123"),
            "_SYSTEMD_UNIT": unit, "MESSAGE": message,
        })
        .to_string()
            + "\n"
    }

    /// V-681: the alerts of one address are one row; the block that still
    /// runs shows until when.
    #[test]
    fn alerts_are_one_row_per_address() {
        let found = noticed(
            &crate::testing::json_fixture("web", "cscli-alerts.json"),
            NOW,
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        let row = &found[0];
        assert_eq!(row[0], "203.0.113.9");
        assert_eq!(row[1], "US");
        assert_eq!(row[3], 2);
        assert_eq!(row[4], 5);
        assert_eq!(row[7], NOW + 4709);
        assert_eq!(row[8].as_array().unwrap().len(), 2);
        assert_eq!(
            row[9],
            json!([
                "/administrator/.env",
                "/phpinfo.php",
                "/phpinfo",
                "/info.php"
            ])
        );
        assert_eq!(row[11], json!(["vpn.example.org"]));
        assert_eq!(noticed("null", NOW), Some(Vec::new()));
        assert_eq!(noticed("no json", NOW), None);
    }

    /// Recorded from Nextcloud 2026-12-31.
    #[test]
    fn the_attempts_of_nextcloud_are_read() {
        assert_eq!(
            attempts("{\"bypass-listed\":false,\"attempts\":0,\"delay\":0}\n"),
            Some(0)
        );
        assert_eq!(attempts("Could not open input file: occ"), None);
    }

    #[test]
    fn a_line_of_ssh_is_read_from_its_end() {
        assert_eq!(
            ssh("Accepted publickey for anna from 192.0.2.7 port 50000 ssh2: ED25519 SHA256:x"),
            Some(Said::In {
                user: "anna",
                how: "publickey",
                ip: "192.0.2.7",
                port: "50000"
            })
        );
        for line in [
            "Failed password for invalid user a from 192.0.2.1 port 1 from 203.0.113.9 port 7 ssh2",
            "Invalid user x from 203.0.113.9 port 7",
            "Connection closed by authenticating user root 203.0.113.9 port 7 [preauth]",
            "Disconnected from invalid user admin 203.0.113.9 port 7 [preauth]",
        ] {
            let (ip, port) = ("203.0.113.9", "7");
            assert_eq!(ssh(line), Some(Said::Refused { ip, port }), "{line}");
        }
        for line in [
            "Disconnected from user anna 192.0.2.7 port 50000",
            "Connection closed by 203.0.113.9 port 7",
            "Server listening on 0.0.0.0 port 22.",
        ] {
            assert_eq!(ssh(line), None, "{line}");
        }
    }

    #[test]
    fn a_connection_counts_once_and_a_name_a_stranger_typed_is_dropped() {
        let text = [
            entry(
                NOW,
                "ssh.service",
                "Invalid user hunter2 from 203.0.113.9 port 7",
            ),
            entry(
                NOW + 1,
                "ssh.service",
                "Connection closed by invalid user hunter2 203.0.113.9 port 7 [preauth]",
            ),
            // First a wrong password, then the right one.
            entry(
                NOW,
                "ssh.service",
                "Failed password for anna from 192.0.2.7 port 8 ssh2",
            ),
            entry(
                NOW,
                "ssh.service",
                "Accepted password for anna from 192.0.2.7 port 8 ssh2",
            ),
            entry(
                NOW + 2,
                "axiom-gate.service",
                "axiom web gate: change {\"a\":\"code\",\"u\":\"anna\",\"b\":\"Firefox\"}",
            ),
            // Only the service itself can report a change.
            entry(NOW, "ssh.service", "axiom web gate: change {\"a\":\"x\"}"),
        ]
        .concat();
        let found = journal(&text);
        let day = NOW - NOW.rem_euclid(DAY);
        let who =
            |user: &str, ip: &str, how: &str| (day, user.to_owned(), ip.to_owned(), how.to_owned());
        assert_eq!(
            found.logins,
            Logins::from([
                (who("", "203.0.113.9", "refused"), (1, NOW, NOW)),
                (who("anna", "192.0.2.7", "password"), (1, NOW, NOW)),
            ])
        );
        assert_eq!(found.changes.len(), 1);
    }

    #[test]
    fn the_decisions_of_crowdsec_are_read() {
        assert_eq!(bans("null\n", NOW), Some(Vec::new()));
        assert_eq!(bans("error", NOW), None);
        let text = r#"[{"created_at":"2026-12-23T10:00:00Z","events_count":6,"decisions":[
            {"duration":"3h0m30.5s","origin":"crowdsec","scenario":"crowdsecurity/ssh-bf","scope":"Ip","simulated":false,"type":"ban","value":"203.0.113.9"},
            {"duration":"1h","scenario":"x","simulated":true,"type":"ban","value":"203.0.113.10"}]}]"#;
        let list = bans(text, NOW).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].since, list[0].until, list[0].events),
            (NOW - 3600, NOW + 3 * 3600 + 30, 6)
        );
        assert_eq!(span("-1m"), Some(0));
        assert_eq!(span("59m59s"), Some(3599));
        assert_eq!(span("soon"), None);
    }

    #[test]
    fn the_blocks_of_the_login_service_are_read() {
        assert_eq!(blocked("No results.\n"), Some(Vec::new()));
        assert_eq!(blocked("Error: no such command"), None);
        assert_eq!(blocked(""), None);
        let text = "ID Username Expires             Source     Reason\n\
                    3  anna     2026-12-31 12:00:00 regulation Exceeding Maximum Retries\n\
                    12 bo b     never               cli        \n";
        let row = |x: [&str; 5]| x.map(str::to_owned);
        assert_eq!(
            blocked(text),
            Some(vec![
                row([
                    "3",
                    "anna",
                    "2026-12-31 12:00:00",
                    "regulation",
                    "Exceeding Maximum Retries"
                ]),
                row(["12", "bo b", "never", "cli", ""]),
            ])
        );
    }

    #[test]
    fn strangers_get_shorter_after_ninety_days_and_the_sums_stay() {
        let b = Bench::new();
        std::fs::create_dir_all(b.paths.state_dir()).unwrap();
        let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
        let settings = super::super::Settings::default();
        let zone = jiff::tz::TimeZone::UTC;
        let env = |now| Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: Some(&b.history),
            settings: &settings,
            hostname: "",
            now,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        let day = NOW - NOW.rem_euclid(DAY);
        let one = |ip: &str| (day, String::new(), ip.to_owned(), "refused".to_owned());
        keep(
            &store,
            &Logins::from([
                (one("203.0.113.9"), (2, NOW, NOW)),
                (one("203.0.113.10"), (3, NOW, NOW + 5)),
                (one("192.168.1.5"), (1, NOW, NOW)),
            ]),
        )
        .unwrap();
        store
            .db
            .execute("INSERT INTO ban VALUES (?1, '203.0.113.9', 'x', ?1)", [NOW])
            .unwrap();
        let places = Places::default();
        let ips = || rows(&store, "SELECT ip, n FROM ssh ORDER BY ip", &[], 2).unwrap();
        record(&env(NOW + PRIVATE), &store, &places).unwrap();
        assert_eq!(ips().len(), 3);
        record(&env(NOW + PRIVATE + DAY), &store, &places).unwrap();
        assert_eq!(
            json!(ips()),
            json!([["192.168.1.5", 1], ["203.0.113.0", 5]])
        );
        let ban = rows(&store, "SELECT ip FROM ban", &[], 1).unwrap();
        assert_eq!(json!(ban), json!([["203.0.113.0"]]));
    }
}
