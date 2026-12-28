//! What lies in the databases (V-342): the size of each one with its ten
//! largest tables once a day, connections and their limit every 15 minutes.
//! The question is asked inside the container with the name and password it
//! has there; neither leaves it, and nothing is written.

use super::Env;
use super::stacks::{Container, Found};
use super::store::{Store, failed};
use super::view::rows;
use crate::error::Result;
use crate::exec::Command;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// How often the connections are counted, in seconds.
const EVERY: i64 = 900;
/// The sizes of a day are taken from this hour on, after the backup.
const HOUR: i8 = 5;
const DAY: i64 = 86_400;
/// The state between two runs, in the key-value table.
const KEPT: &str = "databases";
/// The counters of the last minute, in the key-value table.
const COUNTED: &str = "dbcount";
/// Beginning of the names of the measurements.
pub const CONNECTIONS: &str = "conn:";
/// The same for the work per second (V-366).
pub const WORK: &str = "ops:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Postgres,
    Maria,
    Redis,
}

impl Kind {
    /// By the image; other stores (Mongo, Memcached) are not asked.
    fn of(container: &Container) -> Option<Self> {
        let image = container.image.rsplit('/').next()?.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| image.contains(w));
        if !container.is_store() {
            None
        } else if has(&["postgres"]) {
            Some(Self::Postgres)
        } else if has(&["mariadb", "mysql"]) {
            Some(Self::Maria)
        } else if has(&["redis", "valkey"]) {
            Some(Self::Redis)
        } else {
            None
        }
    }

    fn name(self, image: &str) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::Maria if image.contains("mysql") => "MySQL",
            Self::Maria => "MariaDB",
            Self::Redis if image.contains("valkey") => "Valkey",
            Self::Redis => "Redis",
        }
    }

    /// The question for the shell of the container. Every line of the answer
    /// begins with a word that says what it is, fields are parted by tabs.
    fn script(self, sizes: bool) -> String {
        match self {
            Self::Postgres => {
                let more = if sizes { POSTGRES_SIZES } else { "" };
                format!("{POSTGRES_CALL}{POSTGRES}{more}")
            }
            Self::Maria => {
                let more = if sizes { MARIA_SIZES } else { "" };
                format!("{MARIA}{MARIA_CONNECTIONS}{more}\"")
            }
            Self::Redis => REDIS.to_owned(),
        }
    }
}

const POSTGRES_CALL: &str = r#"export PGOPTIONS='-c default_transaction_read_only=on -c statement_timeout=20000' PGCONNECT_TIMEOUT=5
q() { PGDATABASE="$1" psql -X -A -t -F "$(printf '\t')" -v ON_ERROR_STOP=1 -U "${POSTGRES_USER:-postgres}" -c "$2" </dev/null; }
"#;
const POSTGRES: &str = r#"q postgres "SELECT 'version', current_setting('server_version')" || exit 1
q postgres "SELECT 'conn', count(*), current_setting('max_connections') FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()"
"#;
const POSTGRES_SIZES: &str = r#"q postgres "SELECT 'db', datname, pg_database_size(oid) FROM pg_database WHERE datallowconn AND NOT datistemplate"
q postgres "SELECT datname FROM pg_database WHERE datallowconn AND NOT datistemplate" | while IFS= read -r d; do
q "$d" "SELECT 'table', current_database(), CASE n.nspname WHEN 'public' THEN '' ELSE n.nspname || '.' END || c.relname, pg_total_relation_size(c.oid) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'm') AND n.nspname NOT IN ('pg_catalog', 'information_schema') ORDER BY 4 DESC LIMIT 10"
done
"#;
/// The password goes through the environment: a command line is visible to
/// every process.
const MARIA: &str = r#"p="${MARIADB_ROOT_PASSWORD:-$MYSQL_ROOT_PASSWORD}"
f="${MARIADB_ROOT_PASSWORD_FILE:-$MYSQL_ROOT_PASSWORD_FILE}"
[ -n "$p" ] || [ -z "$f" ] || p="$(cat "$f")"
c="$(command -v mariadb || command -v mysql)" || exit 127
MYSQL_PWD="$p" exec "$c" --no-defaults -u root -N -B --connect-timeout=5 -e ""#;
const MARIA_CONNECTIONS: &str = "SELECT 'version', VERSION(); SELECT 'conn', COUNT(*), @@max_connections FROM information_schema.processlist WHERE id <> CONNECTION_ID() AND command <> 'Daemon';";
const MARIA_SIZES: &str = " SELECT 'db', table_schema, SUM(data_length + index_length) FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('mysql', 'sys', 'performance_schema', 'information_schema') GROUP BY table_schema; SELECT 'table', s, t, b FROM (SELECT table_schema s, table_name t, data_length + index_length b, ROW_NUMBER() OVER (PARTITION BY table_schema ORDER BY data_length + index_length DESC) n FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('mysql', 'sys', 'performance_schema', 'information_schema')) x WHERE n <= 10;";
const REDIS: &str = r#"p="${REDIS_PASSWORD:-${VALKEY_PASSWORD:-$REDIS_HOST_PASSWORD}}"
[ -z "$p" ] || export REDISCLI_AUTH="$p"
c="$(command -v valkey-cli || command -v redis-cli)" || exit 127
exec "$c" --no-auth-warning INFO"#;

impl Kind {
    /// The question of every minute (V-366): the counter the database keeps
    /// anyway. No single query, no text of one.
    fn counter(self) -> String {
        match self {
            Self::Postgres => format!(
                "{POSTGRES_CALL}q postgres \"SELECT 'ops', sum(xact_commit + xact_rollback) FROM pg_stat_database\"\n"
            ),
            Self::Maria => format!("{MARIA}SHOW GLOBAL STATUS LIKE 'Questions'\""),
            Self::Redis => format!("{REDIS} stats"),
        }
    }

    fn count(self, text: &str) -> Option<i64> {
        let (word, by) = match self {
            Self::Postgres => ("ops", '\t'),
            Self::Maria => ("Questions", '\t'),
            Self::Redis => ("total_commands_processed", ':'),
        };
        text.lines()
            .find_map(|l| l.strip_prefix(word)?.strip_prefix(by))?
            .trim()
            .parse()
            .ok()
    }
}

/// The day the maker stops fixing each series, from endoflife.date on
/// 2026-12-26 (V-388). A series that is not listed makes no claim.
const SUPPORT: &[(&str, &str, &str)] = &[
    ("PostgreSQL", "10", "2022-11-10"),
    ("PostgreSQL", "11", "2023-11-09"),
    ("PostgreSQL", "12", "2024-11-21"),
    ("PostgreSQL", "13", "2025-11-13"),
    ("PostgreSQL", "14", "2026-11-12"),
    ("PostgreSQL", "15", "2027-11-11"),
    ("PostgreSQL", "16", "2028-11-09"),
    ("PostgreSQL", "17", "2029-11-08"),
    ("PostgreSQL", "18", "2030-11-14"),
    ("PostgreSQL", "19", "2031-11-19"),
    ("MariaDB", "10.4", "2024-06-18"),
    ("MariaDB", "10.5", "2025-06-24"),
    ("MariaDB", "10.6", "2026-07-06"),
    ("MariaDB", "10.7", "2023-02-09"),
    ("MariaDB", "10.8", "2023-05-20"),
    ("MariaDB", "10.9", "2023-08-22"),
    ("MariaDB", "10.10", "2023-11-17"),
    ("MariaDB", "10.11", "2028-02-16"),
    ("MariaDB", "11.0", "2024-06-06"),
    ("MariaDB", "11.1", "2024-08-21"),
    ("MariaDB", "11.2", "2024-11-21"),
    ("MariaDB", "11.3", "2024-05-29"),
    ("MariaDB", "11.4", "2029-05-29"),
    ("MariaDB", "11.5", "2024-11-21"),
    ("MariaDB", "11.6", "2025-02-13"),
    ("MariaDB", "11.7", "2025-05-12"),
    ("MariaDB", "11.8", "2028-06-04"),
    ("MariaDB", "12.0", "2025-11-18"),
    ("MariaDB", "12.1", "2026-02-13"),
    ("MariaDB", "12.2", "2026-05-28"),
    ("MariaDB", "12.3", "2029-06-12"),
    ("MariaDB", "13.0", "2026-12-31"),
    ("MariaDB", "13.1", "2027-03-31"),
    ("MySQL", "8.0", "2026-04-30"),
    ("MySQL", "8.1", "2023-10-25"),
    ("MySQL", "8.2", "2024-01-16"),
    ("MySQL", "8.3", "2024-04-30"),
    ("MySQL", "8.4", "2032-04-30"),
    ("MySQL", "9.0", "2024-10-15"),
    ("MySQL", "9.1", "2025-01-21"),
    ("MySQL", "9.2", "2025-04-15"),
    ("MySQL", "9.3", "2025-07-22"),
    ("MySQL", "9.4", "2025-10-21"),
    ("MySQL", "9.5", "2026-01-20"),
    ("MySQL", "9.6", "2026-04-21"),
    ("MySQL", "9.7", "2034-04-30"),
    ("Redis", "6.0", "2022-05-31"),
    ("Redis", "6.2", "2027-04-01"),
    ("Redis", "7.0", "2024-07-29"),
    ("Redis", "7.2", "2029-12-01"),
    ("Redis", "7.4", "2029-12-01"),
    ("Redis", "8.0", "2026-12-01"),
    ("Redis", "8.2", "2030-09-01"),
    ("Redis", "8.4", "2026-08-10"),
    ("Redis", "8.6", "2026-11-25"),
    ("Redis", "8.8", "2027-01-29"),
    ("Valkey", "7.2", "2029-04-16"),
    ("Valkey", "8.0", "2027-09-15"),
    ("Valkey", "8.1", "2030-03-31"),
    ("Valkey", "9.0", "2028-10-21"),
    ("Valkey", "9.1", "2031-05-19"),
    ("Valkey", "9.2", "2031-11-19"),
];

/// The end of support of this version, as `YYYY-MM-DD`.
fn support_end(kind: &str, version: &str) -> Option<&'static str> {
    let number = version
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?;
    let mut parts = number.split('.');
    let major = parts.next()?;
    // PostgreSQL has one number for a series, the others two.
    let series = if kind == "PostgreSQL" {
        major.to_owned()
    } else {
        format!("{major}.{}", parts.next()?)
    };
    SUPPORT
        .iter()
        .find(|(k, s, _)| *k == kind && *s == series)
        .map(|(_, _, day)| *day)
}

/// What one container answered.
#[derive(Debug, Default, PartialEq, Eq)]
struct Answer {
    version: Option<String>,
    /// Open ones and the limit.
    connections: Option<(i64, Option<i64>)>,
    /// Database, table (empty: the whole database), bytes.
    sizes: Vec<(String, String, i64)>,
}

fn parse(kind: Kind, text: &str) -> Answer {
    let mut answer = Answer::default();
    if kind == Kind::Redis {
        let field = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
                .map(str::trim)
        };
        let number = |key: &str| field(key)?.parse::<i64>().ok();
        answer.version = field("valkey_version")
            .or_else(|| field("redis_version"))
            .map(str::to_owned);
        answer.connections =
            number("connected_clients").map(|n| ((n - 1).max(0), number("maxclients")));
        // In the memory, not on a disk; the page says so.
        answer.sizes = number("used_memory")
            .map(|b| (String::new(), String::new(), b))
            .into_iter()
            .collect();
        return answer;
    }
    for line in text.lines() {
        let fields: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        match fields.as_slice() {
            // `11.4.2-MariaDB-ubu2404`, `16.4 (Debian 16.4-1)`: the number.
            ["version", v] => {
                answer.version = v.split([' ', '-']).next().map(str::to_owned);
            }
            ["conn", n, most] => {
                answer.connections = n.parse().ok().map(|n| (n, most.parse().ok()));
            }
            ["db", name, bytes] => {
                if let Ok(bytes) = bytes.parse() {
                    answer
                        .sizes
                        .push(((*name).to_owned(), String::new(), bytes));
                }
            }
            ["table", name, table, bytes] => {
                if let Ok(bytes) = bytes.parse() {
                    answer
                        .sizes
                        .push(((*name).to_owned(), (*table).to_owned(), bytes));
                }
            }
            _ => {}
        }
    }
    answer
}

/// Why there is no answer, as one of three words: what a program writes may
/// hold anything.
fn reason(text: &str) -> &'static str {
    let text = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&["denied", "noauth", "wrongpass", "authentication"]) {
        "password"
    } else if has(&["not found", "no such file"]) {
        "tool"
    } else {
        "silent"
    }
}

/// What is known of a container between two runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Known {
    /// When it was asked last.
    at: i64,
    /// The local day of the last sizes.
    day: String,
    version: Option<String>,
    connections: Option<(i64, Option<i64>)>,
    problem: Option<String>,
}

fn known(store: &Store) -> BTreeMap<String, Known> {
    store
        .get(KEPT)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Asks every database for its counter and keeps the work per second since
/// the minute before (V-366).
///
/// # Errors
/// The database of the cockpit cannot be written.
pub fn count(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    let known = known(store);
    let before: BTreeMap<String, (i64, i64)> = store
        .get(COUNTED)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut after = BTreeMap::new();
    let mut rates = Vec::new();
    let containers = found.stacks.values().flat_map(|s| &s.containers);
    for (container, kind) in containers.filter_map(|c| Some((c, Kind::of(c)?))) {
        // One that gives no answer is asked again with the connections.
        let silent = known
            .get(&container.name)
            .is_none_or(|k| k.problem.is_some());
        if container.state != "up" || silent {
            continue;
        }
        let script = kind.counter();
        let args = ["exec", &container.name, "sh", "-c", &script];
        let ask = Command::new("docker", &args, Duration::from_secs(5));
        let answer = env
            .runner
            .run(&ask)
            .ok()
            .filter(crate::exec::Output::success);
        let Some(n) = answer.and_then(|o| kind.count(&o.stdout)) else {
            continue;
        };
        after.insert(container.name.clone(), (env.now, n));
        // After a restart the counter begins anew; a long gap says nothing
        // about a minute.
        if let Some((at, old)) = before.get(&container.name)
            && (30..=300).contains(&(env.now - at))
            && let (Ok(more), Ok(seconds)) = (u32::try_from(n - old), u32::try_from(env.now - at))
        {
            rates.push((
                format!("{WORK}{}", container.name),
                f64::from(more) / f64::from(seconds),
            ));
        }
    }
    store.measure(env.now, &rates)?;
    if after == before {
        return Ok(());
    }
    store.put(COUNTED, &json!(after).to_string())
}

/// Asks the databases whose time has come.
///
/// # Errors
/// The database of the cockpit cannot be written.
pub fn record(env: &Env<'_>, store: &Store, found: &Found) -> Result<()> {
    if found.stacks.is_empty() {
        return Ok(());
    }
    let before = known(store);
    let mut after = BTreeMap::new();
    let local = jiff::Timestamp::from_second(env.now)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(env.zone.clone());
    let today = local.date().to_string();
    let mut counted = Vec::new();
    let mut asked = false;
    let containers = found.stacks.values().flat_map(|s| &s.containers);
    for (container, kind) in containers.filter_map(|c| Some((c, Kind::of(c)?))) {
        let mut state = before.get(&container.name).cloned().unwrap_or_default();
        if container.state == "up" && !(0..EVERY).contains(&(env.now - state.at)) {
            asked = true;
            state.at = env.now;
            let sizes = state.day.is_empty() || (state.day != today && local.hour() >= HOUR);
            let script = kind.script(sizes);
            let limit = Duration::from_secs(if sizes { 60 } else { 15 });
            let args = ["exec", &container.name, "sh", "-c", &script];
            let answer = env.runner.run(&Command::new("docker", &args, limit));
            let answer = match answer {
                Ok(out) if out.success() => match parse(kind, &out.stdout) {
                    Answer {
                        connections: None, ..
                    } => Err(reason(&out.combined())),
                    answer => Ok(answer),
                },
                Ok(out) => Err(reason(&out.combined())),
                Err(_) => Err("silent"),
            };
            match answer {
                Ok(answer) => {
                    state.problem = None;
                    state.version = answer.version;
                    state.connections = answer.connections;
                    if let Some((n, _)) = answer.connections {
                        let n = f64::from(i32::try_from(n).unwrap_or(i32::MAX));
                        counted.push((format!("{CONNECTIONS}{}", container.name), n));
                    }
                    if sizes && !answer.sizes.is_empty() {
                        keep(store, env.now, &container.name, &answer.sizes)?;
                        state.day.clone_from(&today);
                    }
                }
                Err(why) => {
                    state.problem = Some(why.to_owned());
                    state.connections = None;
                }
            }
        }
        after.insert(container.name.clone(), state);
    }
    if asked {
        store.measure(env.now, &counted)?;
        store.put(KEPT, &json!(after).to_string())?;
    }
    Ok(())
}

fn keep(store: &Store, now: i64, container: &str, sizes: &[(String, String, i64)]) -> Result<()> {
    let step = store.db.unchecked_transaction().map_err(failed)?;
    for (name, table, bytes) in sizes {
        step.execute(
            "INSERT OR REPLACE INTO dbsize VALUES (?1,?2,?3,?4,?5)",
            params![now, container, name, table, bytes],
        )
        .map_err(failed)?;
    }
    step.commit().map_err(failed)
}

/// The databases for the page: the newest sizes, the ones of about 30 days
/// ago, and the connections of the last day.
///
/// # Errors
/// The database of the cockpit cannot be read.
pub fn read(env: &Env<'_>, store: &Store, found: &Found) -> Result<Value> {
    let known = known(store);
    let mut list = Vec::new();
    let day = env.now - DAY;
    // Once for all containers: asked for each, the values of the whole day
    // would be read through again and again (V-536).
    let mut measured: BTreeMap<String, Vec<(i64, f64)>> = BTreeMap::new();
    for row in rows(
        store,
        "SELECT k, t, v FROM sample WHERE t >= ?1
         AND ((k >= 'conn:' AND k < 'conn;') OR (k >= 'ops:' AND k < 'ops;')) ORDER BY t",
        &[&day],
        3,
    )? {
        if let (Some(key), Some(t), Some(v)) = (row[0].as_str(), row[1].as_i64(), row[2].as_f64()) {
            measured.entry(key.to_owned()).or_default().push((t, v));
        }
    }
    for (stack, container) in found
        .stacks
        .iter()
        .flat_map(|(id, s)| s.containers.iter().map(move |c| (id, c)))
    {
        let (Some(kind), Some(state)) = (Kind::of(container), known.get(&container.name)) else {
            continue;
        };
        let name = &container.name;
        let sizes = rows(
            store,
            "SELECT db, tab, bytes, t FROM dbsize
             WHERE c = ?1 AND t = (SELECT MAX(t) FROM dbsize WHERE c = ?1) ORDER BY bytes DESC",
            &[name],
            4,
        )?;
        let old = rows(
            store,
            "SELECT db, tab, bytes, MIN(t) FROM dbsize WHERE c = ?1 AND t >= ?2 GROUP BY db, tab",
            &[name, &(env.now - 31 * DAY)],
            4,
        )?;
        let key = format!("{CONNECTIONS}{name}");
        let series: Vec<Value> = measured
            .get(&key)
            .into_iter()
            .flatten()
            .map(|(t, v)| json!([t, v]))
            .collect();
        let peak = rows(
            store,
            "SELECT MAX(high) FROM dayline WHERE k = ?1 AND t >= ?2",
            &[&key, &(env.now - 30 * DAY)],
            1,
        )?;
        let work = measured.get(&format!("{WORK}{name}"));
        let rate = work
            .and_then(|w| w.last())
            .filter(|(t, _)| *t >= env.now - 300)
            .map(|(_, v)| *v);
        // The mean of each quarter of an hour.
        let mut quarters: BTreeMap<i64, (f64, u32)> = BTreeMap::new();
        for (t, v) in work.into_iter().flatten() {
            let sum = quarters.entry(t / 900 * 900).or_default();
            sum.0 += v;
            sum.1 += 1;
        }
        let rates: Vec<Value> = quarters
            .into_iter()
            .map(|(t, (sum, n))| json!([t, sum / f64::from(n)]))
            .collect();
        list.push(json!({
            "rate": rate, "rates": rates,
            "container": name, "stack": stack, "kind": kind.name(&container.image), "version": state.version,
            "support": state.version.as_deref().and_then(|v| support_end(kind.name(&container.image), v)),
            "connections": state.connections, "problem": state.problem,
            "sizes": sizes, "old": old, "series": series, "peak": peak[0][0],
        }));
    }
    Ok(Value::Array(list))
}

/// Every size since the beginning: container and database → time and bytes.
///
/// # Errors
/// The database of the cockpit cannot be read.
pub fn long(store: &Store) -> Result<Value> {
    let mut lines: Map<String, Value> = Map::new();
    for row in rows(
        store,
        "SELECT c || '/' || db, t, bytes FROM dbsize WHERE tab = '' ORDER BY t",
        &[],
        3,
    )? {
        let line = lines
            .entry(row[0].as_str().unwrap_or("").to_owned())
            .or_insert_with(|| json!([]));
        if let Some(line) = line.as_array_mut() {
            line.push(json!([row[1], row[2]]));
        }
    }
    Ok(Value::Object(lines))
}

/// For the sample page: `container` answers as a `PostgreSQL` that did `n`
/// transactions.
#[cfg(test)]
pub(super) fn pretend(b: &crate::testing::Bench, container: &str, n: i64) {
    let kind = Kind::Postgres;
    let version =
        "version\t16.4\nconn\t7\t100\ndb\tshop\t500000000\ntable\tshop\torders\t400000000\n";
    for (script, answer) in [
        (kind.script(true), version.to_owned()),
        (kind.script(false), version.to_owned()),
        (kind.counter(), format!("ops\t{n}\n")),
    ] {
        let args = ["exec", container, "sh", "-c", &script];
        let ask = Command::new("docker", &args, Duration::from_secs(1));
        b.route(&ask.display(), &answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    /// 2026-12-23 11:00 UTC.
    const NOW: i64 = 1_798_023_600;

    fn ps(name: &str, image: &str) -> String {
        json!({"Names": name, "State": "running", "Status": "Up 2 hours", "Image": image,
            "Networks": "a", "Labels": "com.docker.compose.project=shop,com.docker.compose.service=s"})
        .to_string()
            + "\n"
    }

    fn ask(b: &Bench, store: &Store, found: &Found, now: i64) -> Value {
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let env = Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings: &settings,
            hostname: "",
            now,
            zone: &zone,
            fetch: &|_, _| Ok(()),
        };
        record(&env, store, found).unwrap();
        read(&env, store, found).unwrap()
    }

    fn line(name: &str, kind: Kind, sizes: bool) -> String {
        let script = kind.script(sizes);
        Command::new(
            "docker",
            &["exec", name, "sh", "-c", &script],
            Duration::from_secs(1),
        )
        .display()
    }

    #[test]
    fn sizes_come_once_a_day_and_connections_every_quarter_of_an_hour() {
        let b = Bench::new();
        let found = Found {
            stacks: super::super::stacks::parse(
                &(ps("pg", "ghcr.io/x/postgres:16")
                    + &ps("app", "x/app")
                    + &ps("my", "mariadb:11")),
            )
            .unwrap(),
            ..Found::default()
        };
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        let full = "version\t16.4 (Debian 16.4-1.pgdg120+1)\nconn\t7\t100\ndb\tshop\t5000\ndb\tpostgres\t10\ntable\tshop\torders\t4000\n";
        b.route(&line("pg", Kind::Postgres, true), full);
        b.route(&line("pg", Kind::Postgres, false), "conn\t9\t100\n");
        b.runner.route(
            &line("my", Kind::Maria, true),
            crate::exec::Output::exited(1, "", "ERROR 1045 (28000): Access denied for user 'root'"),
        );
        let seen = ask(&b, &store, &found, NOW);
        assert_eq!(seen.as_array().unwrap().len(), 2);
        assert_eq!(seen[0]["problem"], "password");
        assert_eq!(seen[1]["version"], "16.4");
        assert_eq!(seen[1]["connections"], json!([7, 100]));
        assert_eq!(seen[1]["sizes"][0], json!(["shop", "", 5000, NOW]));
        assert_eq!(seen[1]["sizes"][1], json!(["shop", "orders", 4000, NOW]));
        // A minute later nobody is asked, a quarter of an hour later only
        // for the connections, on the next day again for the sizes.
        ask(&b, &store, &found, NOW + 60);
        let seen = ask(&b, &store, &found, NOW + 900);
        assert_eq!(seen[1]["series"], json!([[NOW, 7.0], [NOW + 900, 9.0]]));
        // At 03:00 the night still runs.
        ask(&b, &store, &found, NOW + 16 * 3600);
        assert_eq!(
            long(&store).unwrap()["pg/shop"].as_array().unwrap().len(),
            1
        );
        b.route(
            &line("pg", Kind::Postgres, true),
            &full.replace("5000", "6000"),
        );
        let seen = ask(&b, &store, &found, NOW + DAY);
        assert_eq!(seen[1]["sizes"][0][2], 6000);
        assert_eq!(
            long(&store).unwrap()["pg/shop"],
            json!([[NOW, 5000], [NOW + DAY, 6000]])
        );
        let first = seen[1]["old"].as_array().unwrap();
        assert!(first.contains(&json!(["shop", "", 5000, NOW])), "{first:?}");
    }

    #[test]
    fn the_work_per_second_comes_from_the_counters() {
        let b = Bench::new();
        let found = Found {
            stacks: super::super::stacks::parse(&(ps("pg", "postgres:16") + &ps("kv", "redis:7")))
                .unwrap(),
            ..Found::default()
        };
        let store = Store::open(&b.dir.path().join("web.db")).unwrap();
        b.route(&line("pg", Kind::Postgres, true), "conn\t7\t100\n");
        let zone = jiff::tz::TimeZone::UTC;
        let settings = super::super::Settings::default();
        let look = |now: i64, n: i64| {
            let ask = Command::new(
                "docker",
                &["exec", "pg", "sh", "-c", &Kind::Postgres.counter()],
                Duration::from_secs(1),
            );
            b.route(&ask.display(), &format!("ops\t{n}\n"));
            let env = Env {
                paths: &b.paths,
                runner: b.runner.as_ref(),
                logger: &b.logger,
                history: None,
                settings: &settings,
                hostname: "",
                now,
                zone: &zone,
                fetch: &|_, _| Ok(()),
            };
            record(&env, &store, &found).unwrap();
            count(&env, &store, &found).unwrap();
            let all = read(&env, &store, &found).unwrap();
            let pg = all
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["container"] == "pg");
            pg.unwrap()["rate"].clone()
        };
        assert_eq!(look(NOW, 1000), Value::Null);
        assert_eq!(look(NOW + 60, 1600), 10.0);
        // It was started again; then it goes on from there.
        assert_eq!(look(NOW + 120, 60), 10.0);
        assert_eq!(look(NOW + 180, 120), 1.0);
        // The cockpit stood still for an hour.
        assert_eq!(look(NOW + 3780, 9000), Value::Null);
        let asked = b.runner.calls();
        let kv = asked
            .iter()
            .filter(|c| c.display().contains(" exec kv "))
            .count();
        assert_eq!(kv, 2, "a silent one is asked every quarter of an hour only");
        let info = "# Stats\r\ntotal_commands_processed:42\r\n";
        assert_eq!(Kind::Redis.count(info), Some(42));
        assert_eq!(Kind::Maria.count("Questions\t77\n"), Some(77));
    }

    #[test]
    fn the_answer_of_redis_is_read() {
        let answer = parse(
            Kind::Redis,
            "# Server\r\nredis_version:7.2.4\r\nvalkey_version:8.0.1\r\n# Clients\r\nconnected_clients:12\r\nmaxclients:10000\r\nused_memory:1048576\r\nused_memory_human:1.00M\r\n",
        );
        assert_eq!(answer.version.as_deref(), Some("8.0.1"));
        // One of them is the question itself.
        assert_eq!(answer.connections, Some((11, Some(10_000))));
        assert_eq!(answer.sizes[0].2, 1_048_576);
        assert_eq!(
            parse(Kind::Redis, "NOAUTH Authentication required.\n"),
            Answer::default()
        );
        assert_eq!(reason("NOAUTH Authentication required."), "password");
        assert_eq!(reason("sh: psql: not found"), "tool");
    }

    #[test]
    fn no_password_stands_on_a_command_line() {
        for kind in [Kind::Postgres, Kind::Maria, Kind::Redis] {
            for script in [kind.script(true), kind.script(false), kind.counter()] {
                assert!(
                    !script.contains(" -p") && !script.contains("--pass"),
                    "{script}"
                );
                assert!(script.matches('"').count().is_multiple_of(2), "{script}");
            }
        }
    }

    #[test]
    fn the_end_of_support_goes_by_the_series() {
        assert_eq!(
            support_end("PostgreSQL", "14.13 (Debian)"),
            Some("2026-11-12")
        );
        assert_eq!(
            support_end("MariaDB", "10.11.6-MariaDB"),
            Some("2028-02-16")
        );
        assert_eq!(support_end("Redis", "7.4.1"), Some("2029-12-01"));
        assert_eq!(support_end("MariaDB", "99.1.0"), None);
        assert_eq!(support_end("Valkey", ""), None);
    }
}
