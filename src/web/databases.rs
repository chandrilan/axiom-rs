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
/// Beginning of the names of the measurements.
pub const CONNECTIONS: &str = "conn:";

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
                format!("{POSTGRES}{more}")
            }
            Self::Maria => {
                let more = if sizes { MARIA_SIZES } else { "" };
                format!("{MARIA}{MARIA_CONNECTIONS}{more}\"")
            }
            Self::Redis => REDIS.to_owned(),
        }
    }
}

const POSTGRES: &str = r#"export PGOPTIONS='-c default_transaction_read_only=on -c statement_timeout=20000' PGCONNECT_TIMEOUT=5
q() { PGDATABASE="$1" psql -X -A -t -F "$(printf '\t')" -v ON_ERROR_STOP=1 -U "${POSTGRES_USER:-postgres}" -c "$2" </dev/null; }
q postgres "SELECT 'version', current_setting('server_version')" || exit 1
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
        let day = env.now - DAY;
        let series = rows(
            store,
            "SELECT t, v FROM sample WHERE k = ?1 AND t >= ?2 ORDER BY t",
            &[&key, &day],
            2,
        )?;
        let peak = rows(
            store,
            "SELECT MAX(high) FROM dayline WHERE k = ?1 AND t >= ?2",
            &[&key, &(env.now - 30 * DAY)],
            1,
        )?;
        list.push(json!({
            "container": name, "stack": stack, "kind": kind.name(&container.image), "version": state.version,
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
            for sizes in [true, false] {
                let script = kind.script(sizes);
                assert!(
                    !script.contains(" -p") && !script.contains("--pass"),
                    "{script}"
                );
                assert!(script.matches('"').count().is_multiple_of(2), "{script}");
            }
        }
    }
}
