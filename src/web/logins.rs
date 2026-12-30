//! Who logged in at the login service (V-388): Authelia keeps every try in
//! its `SQLite` database. Only read, only the newest rows, nothing is copied.
//! Found through the mount of the running container; another database
//! (Postgres, `MySQL`) shows nothing.

use super::Env;
use crate::exec::{Command, Output};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const DAY: i64 = 86_400;
/// So many rows are shown.
const ROWS: i64 = 30;

pub(super) fn docker(env: &Env<'_>, args: &[&str]) -> Option<String> {
    env.runner
        .run(&Command::new("docker", args, Duration::from_secs(20)))
        .ok()
        .filter(Output::success)
        .map(|out| out.stdout)
}

/// The name of the running Authelia in the list of `docker ps` with
/// [`PS`].
pub(super) fn container(list: &str) -> Option<&str> {
    list.lines().find_map(|line| {
        let (name, image) = line.split_once('\t')?;
        let program = image.split(['@', ':']).next()?.rsplit('/').next()?;
        (program == "authelia").then_some(name)
    })
}

/// What [`container`] reads.
pub(super) const PS: [&str; 3] = ["ps", "--format", "{{.Names}}\t{{.Image}}"];

/// The database of the running Authelia, if it is a file on this machine.
fn database(env: &Env<'_>) -> Option<PathBuf> {
    let list = docker(env, &PS)?;
    let name = container(&list)?.to_owned();
    let mounts = docker(
        env,
        &["inspect", "--format", "{{json .Mounts}}", "--", &name],
    )?;
    let source = serde_json::from_str::<Vec<Value>>(&mounts)
        .ok()?
        .iter()
        .find(|m| m["Destination"] == "/config")
        .and_then(|m| m["Source"].as_str())
        .map(PathBuf::from)?;
    let file = source.join("db.sqlite3");
    file.is_file().then_some(file)
}

/// The newest tries as `[time, right, user, how, address]` and, per day of
/// the last 30, `[day, right, wrong]`.
fn rows(file: &Path, now: i64) -> rusqlite::Result<(Vec<Value>, Vec<Value>)> {
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let month = now - now.rem_euclid(DAY) - 30 * DAY;
    let at = "CAST(strftime('%s', time) AS INTEGER)";
    let newest = db
        .prepare(&format!(
            "SELECT {at}, successful, username, auth_type, remote_ip FROM authentication_logs
             ORDER BY id DESC LIMIT {ROWS}"
        ))?
        .query_map([], |r| {
            Ok(json!([
                r.get::<_, Option<i64>>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            ]))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let days = db
        .prepare(&format!(
            "SELECT {at} / {DAY} * {DAY} AS day, SUM(successful != 0), SUM(successful = 0)
             FROM authentication_logs WHERE {at} >= ?1 GROUP BY day ORDER BY day"
        ))?
        .query_map([month], |r| {
            Ok(json!([
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ]))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((newest, days))
}

/// What the page shows; `null` without a login service that can be read.
/// Every row ends with the country of its address.
#[must_use]
pub fn read(env: &Env<'_>, country: &dyn Fn(&str) -> String) -> Value {
    let Some(file) = database(env) else {
        return Value::Null;
    };
    match rows(&file, env.now) {
        Ok((mut newest, days)) => {
            for row in &mut newest {
                let found = country(row[4].as_str().unwrap_or(""));
                if let Some(row) = row.as_array_mut() {
                    row.push(json!(found));
                }
            }
            json!({"rows": newest, "days": days})
        }
        Err(error) => {
            env.logger.warn(&format!(
                "The logins of the login service cannot be read: {error}"
            ));
            Value::Null
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_tries_and_the_days_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("db.sqlite3");
        let db = Connection::open(&file).unwrap();
        // The table of Authelia, as its first migration makes it.
        db.execute_batch(
            "CREATE TABLE authentication_logs (id INTEGER PRIMARY KEY AUTOINCREMENT,
                time TIMESTAMP NOT NULL, successful BOOLEAN NOT NULL, banned BOOLEAN NOT NULL DEFAULT FALSE,
                username VARCHAR(100) NOT NULL, auth_type VARCHAR(8) NOT NULL DEFAULT '1FA',
                remote_ip VARCHAR(39), request_uri TEXT, request_method VARCHAR(8) NOT NULL DEFAULT '');
             INSERT INTO authentication_logs (time, successful, username, auth_type, remote_ip) VALUES
                ('2026-12-22 08:00:00.123456789+00:00', 0, 'anna', '1FA', '203.0.113.9'),
                ('2026-12-23 09:30:00+01:00', 1, 'anna', 'TOTP', NULL);",
        )
        .unwrap();
        drop(db);
        // 2026-12-23 11:00 UTC.
        let (newest, days) = rows(&file, 1_798_023_600).unwrap();
        assert_eq!(newest[0], json!([1_798_014_600, true, "anna", "TOTP", ""]));
        assert_eq!(newest[1][1], false);
        assert_eq!(
            days,
            [json!([1_797_897_600, 0, 1]), json!([1_797_984_000, 1, 0])]
        );
        assert!(rows(&dir.path().join("none"), 0).is_err());
    }
}
