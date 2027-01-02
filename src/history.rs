//! Long-term archive of events in `SQLite` (see `docs/proposals.md`, V-001).
//!
//! The history is a by-product: a failed write must never change the outcome
//! of a run, so [`History::record`] reports a problem once as a warning and
//! otherwise stays silent. Reading returns errors normally.

mod analysis;
mod forecast;
pub(crate) use forecast::{USUAL as USUAL_HALF_LIFE, per_day as growth_per_day};
mod migrate;
mod monthly;
pub(crate) mod show;
mod status;

pub use analysis::{
    Outlook, Step, forecast_reset, forecast_since, forecast_skip, forecast_skips, forecast_steps,
    runtime_limit, storage_course, storage_forecast, storage_measured, storage_outlook,
    storage_outlook_live,
};
pub use monthly::monthly;

/// The phase a run enters (V-550): the cockpit shows from them what the steps
/// of a night consist of.
pub fn phase(env: &crate::job::Env<'_>, now: i64, name: &str) {
    // The live view has no archive: it reads the moment from the output.
    crate::output::phase(now, name);
    if let Some(history) = env.history {
        history.record(env.logger, now, "phase", None, &[("p", name.into())]);
    }
}
pub use show::{ShowOptions, show};
pub use status::{Stats, status};

use crate::error::{Error, Result};
use crate::fsutil;
use crate::log::Logger;
use rusqlite::{Connection, params};
use serde_json::{Map, Value};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Schema version stored in `PRAGMA user_version`.
const SCHEMA_VERSION: i32 = 1;

/// How long a writer waits for another writer.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// One stored event.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Seconds since the Unix epoch.
    pub time: i64,
    pub kind: String,
    pub run: Option<String>,
    /// The event's values (integers and strings).
    pub data: Map<String, Value>,
}

/// Filter for [`History::events`].
#[derive(Clone, Debug, Default)]
pub struct Query {
    pub kind: Option<String>,
    /// Inclusive lower bound (epoch seconds).
    pub since: Option<i64>,
    /// Exclusive upper bound (epoch seconds).
    pub until: Option<i64>,
}

/// Event count and time span of the archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub events: u64,
    /// Epoch seconds; `None` while the archive is empty.
    pub oldest: Option<i64>,
    pub newest: Option<i64>,
}

/// The archive.
pub struct History {
    connection: Mutex<Connection>,
    warned: AtomicBool,
}

/// How often the opening is tried while the database is locked, and the pause
/// between two tries.
const OPEN_TRIES: u32 = 5;
const OPEN_PAUSE: std::time::Duration = std::time::Duration::from_millis(500);

fn retry_locked<T>(
    tries: u32,
    pause: std::time::Duration,
    mut open: impl FnMut() -> Result<T>,
) -> Result<T> {
    for _ in 1..tries {
        match open() {
            Err(error) if error.message().contains("database is locked") => {
                std::thread::sleep(pause);
            }
            other => return other,
        }
    }
    open()
}

fn at_step(step: &'static str) -> impl Fn(rusqlite::Error) -> Error {
    move |error| Error::failure(format!("history database: {error} (at: {step})"))
}

/// Whether the tables are there.
fn up_to_date(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT COUNT(*) = 2 FROM sqlite_master
         WHERE name IN ('events_kind_time', 'events_time')",
        [],
        |row| row.get::<_, bool>(0),
    )
}

impl History {
    /// Opens (and if needed creates) the database at `path`; the directory
    /// is created with mode 0700 and the file gets mode 0600.
    ///
    /// # Errors
    /// Fails if the directory or database cannot be created or the schema
    /// is newer than this program understands.
    pub fn open(path: &Path) -> Result<Self> {
        // V-787: not every step of the opening waits for the busy timeout
        // (the journal mode does not when another run holds the file).
        retry_locked(OPEN_TRIES, OPEN_PAUSE, || Self::open_once(path))
    }

    fn open_once(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            fsutil::create_private_dir(dir)?;
        }
        let connection = Connection::open(path).map_err(db_error)?;
        restrict_mode(path)?;
        connection.busy_timeout(BUSY_TIMEOUT).map_err(db_error)?;
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .map_err(at_step("set the journal mode"))?;
        let version: i32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(at_step("read the schema version"))?;
        if version > SCHEMA_VERSION {
            return Err(Error::failure(format!(
                "history database has schema version {version}; this program knows {SCHEMA_VERSION}"
            )));
        }
        // Opening writes only where something is to do: every write here has
        // to wait for the other runs, and on a busy disk that lost their
        // events (V-479).
        if version < SCHEMA_VERSION || !up_to_date(&connection).map_err(db_error)? {
            connection
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS events (
                         id   INTEGER PRIMARY KEY,
                         time INTEGER NOT NULL,
                         kind TEXT    NOT NULL,
                         run  TEXT,
                         data TEXT    NOT NULL
                     );
                     CREATE INDEX IF NOT EXISTS events_kind_time ON events (kind, time);
                     CREATE INDEX IF NOT EXISTS events_time ON events (time);",
                )
                .map_err(db_error)?;
            connection
                .pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(db_error)?;
        }
        migrate::run(&connection).map_err(at_step("migrate"))?;
        Ok(Self {
            connection: Mutex::new(connection),
            warned: AtomicBool::new(false),
        })
    }

    /// Stores an event. Best effort: on failure the first problem of this
    /// process is logged as a warning and the event is dropped.
    pub fn record(
        &self,
        logger: &Logger,
        time: i64,
        kind: &str,
        run: Option<&str>,
        fields: &[(&str, Value)],
    ) {
        if let Err(err) = self.try_record(time, kind, run, fields)
            && !self.warned.swap(true, Ordering::Relaxed)
        {
            logger.warn(&format!(
                "History archive: {err} (the event is dropped; the run is not affected)"
            ));
        }
    }

    /// Stores an event and reports errors to the caller.
    ///
    /// # Errors
    /// Fails on an invalid kind or key, a non-scalar value, or a database
    /// error.
    pub fn try_record(
        &self,
        time: i64,
        kind: &str,
        run: Option<&str>,
        fields: &[(&str, Value)],
    ) -> Result<()> {
        check_ident(kind, "event kind")?;
        let mut data = Map::new();
        for (key, value) in fields {
            check_ident(key, "event key")?;
            if !(value.is_i64() || value.is_u64() || value.is_string()) {
                return Err(Error::failure(format!(
                    "event value of '{key}' must be an integer or a string"
                )));
            }
            data.insert((*key).to_owned(), value.clone());
        }
        let connection = self
            .connection
            .lock()
            .map_err(|_| Error::failure("history connection is poisoned"))?;
        connection
            .execute(
                "INSERT INTO events (time, kind, run, data) VALUES (?1, ?2, ?3, ?4)",
                params![time, kind, run, Value::Object(data).to_string()],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// Returns the events matching `query`, oldest first.
    ///
    /// # Errors
    /// Fails on a database error; a corrupt row is skipped.
    pub fn events(&self, query: &Query) -> Result<Vec<Event>> {
        self.events_counted(query).map(|(events, _)| events)
    }

    /// Like [`History::events`], and the number of rows that were skipped
    /// because their data is not a JSON object (V-050).
    ///
    /// # Errors
    /// Fails on a database error.
    pub fn events_counted(&self, query: &Query) -> Result<(Vec<Event>, usize)> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| Error::failure("history connection is poisoned"))?;
        let mut statement = connection
            .prepare(
                "SELECT time, kind, run, data FROM events
                 WHERE (?1 IS NULL OR kind = ?1)
                   AND (?2 IS NULL OR time >= ?2)
                   AND (?3 IS NULL OR time <  ?3)
                 ORDER BY time, id",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map(params![query.kind, query.since, query.until], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(db_error)?;
        let mut events = Vec::new();
        let mut skipped = 0;
        for row in rows {
            let (time, kind, run, data) = row.map_err(db_error)?;
            let Ok(Value::Object(data)) = serde_json::from_str(&data) else {
                skipped += 1;
                continue;
            };
            events.push(Event {
                time,
                kind,
                run,
                data,
            });
        }
        Ok((events, skipped))
    }

    /// Number of events and the times of the oldest and newest one.
    ///
    /// # Errors
    /// Fails on a database error.
    pub fn summary(&self) -> Result<Summary> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| Error::failure("history connection is poisoned"))?;
        connection
            .query_row(
                "SELECT COUNT(*), MIN(time), MAX(time) FROM events",
                [],
                |row| {
                    Ok(Summary {
                        events: u64::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                        oldest: row.get(1)?,
                        newest: row.get(2)?,
                    })
                },
            )
            .map_err(db_error)
    }

    /// Writes a consistent copy of the database to `target` (for the Borg
    /// backup, instead of copying the live file). `target` must not exist.
    ///
    /// # Errors
    /// Fails if the target exists or the copy fails.
    pub fn snapshot_to(&self, target: &Path) -> Result<()> {
        if target.exists() {
            return Err(Error::failure(format!(
                "{} already exists",
                target.display()
            )));
        }
        // An empty file with mode 0600 first: VACUUM INTO accepts an empty
        // target and keeps its mode, so the copy is never readable by others.
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(target)
                .map_err(|err| {
                    Error::failure(format!("cannot create {}: {err}", target.display()))
                })?;
        }
        let connection = self
            .connection
            .lock()
            .map_err(|_| Error::failure("history connection is poisoned"))?;
        connection
            .execute("VACUUM INTO ?1", params![target.to_string_lossy()])
            .map_err(db_error)?;
        restrict_mode(target)
    }
}

fn restrict_mode(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|err| Error::failure(format!("cannot restrict {}: {err}", path.display())))
}

/// Event kinds and keys: `^[a-z0-9_]+$`; keys may not be `t` or `k`.
fn check_ident(text: &str, what: &str) -> Result<()> {
    let valid = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if valid {
        Ok(())
    } else {
        Err(Error::failure(format!("invalid {what} '{text}'")))
    }
}

#[allow(clippy::needless_pass_by_value)] // used as a `map_err` function
fn db_error(err: rusqlite::Error) -> Error {
    Error::failure(format!("history database: {err}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_locked_database_is_tried_again() {
        // I-9: "history database: database is locked" at the opening.
        let mut calls = 0;
        let seen = super::retry_locked(5, std::time::Duration::ZERO, || {
            calls += 1;
            if calls < 3 {
                return Err(crate::error::Error::failure(
                    "history database: database is locked",
                ));
            }
            Ok(calls)
        });
        assert_eq!(seen.unwrap(), 3);
        calls = 0;
        let other = super::retry_locked(
            5,
            std::time::Duration::ZERO,
            || -> crate::error::Result<()> {
                calls += 1;
                Err(crate::error::Error::failure("disk full"))
            },
        );
        assert!(other.is_err());
        assert_eq!(calls, 1);
    }

    use super::*;
    use crate::log::memory::Buffer;
    use crate::log::{RunId, Verbosity};
    use crate::redact::Redactor;
    use serde_json::json;
    use std::os::unix::fs::MetadataExt;

    fn logger() -> (Logger, Buffer) {
        let err = Buffer::default();
        let logger = Logger::new(
            RunId::from_string("r1".to_owned()),
            Redactor::new(),
            Verbosity::default(),
            None,
            Box::new(err.clone()),
            Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
        );
        (logger, err)
    }

    fn open() -> (tempfile::TempDir, History) {
        let dir = tempfile::tempdir().unwrap();
        let history = History::open(&dir.path().join("history/history.db")).unwrap();
        (dir, history)
    }

    #[test]
    fn events_round_trip_with_integers_and_strings() {
        let (_dir, history) = open();
        history
            .try_record(
                100,
                "step",
                Some("run-1"),
                &[("s", json!("backup")), ("st", json!(0)), ("d", json!(312))],
            )
            .unwrap();
        let events = history.events(&Query::default()).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "step");
        assert_eq!(events[0].run.as_deref(), Some("run-1"));
        assert_eq!(events[0].data["s"], json!("backup"));
        assert_eq!(events[0].data["d"], json!(312));
    }

    #[test]
    fn a_corrupt_row_is_skipped_and_counted() {
        let (_dir, history) = open();
        history.try_record(10, "step", None, &[]).unwrap();
        for bad in ["not json", "[1,2]"] {
            history
                .connection
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO events (time, kind, run, data) VALUES (20, 'step', NULL, ?1)",
                    params![bad],
                )
                .unwrap();
        }
        let (events, skipped) = history.events_counted(&Query::default()).unwrap();
        assert_eq!((events.len(), skipped), (1, 2));
        assert_eq!(history.events(&Query::default()).unwrap().len(), 1);
    }

    #[test]
    fn queries_filter_by_kind_and_time_range() {
        let (_dir, history) = open();
        for (t, kind) in [(10, "bkp"), (20, "run"), (30, "bkp"), (40, "bkp")] {
            history.try_record(t, kind, None, &[]).unwrap();
        }
        let query = Query {
            kind: Some("bkp".to_owned()),
            since: Some(20),
            until: Some(40),
        };
        let times: Vec<i64> = history
            .events(&query)
            .unwrap()
            .iter()
            .map(|e| e.time)
            .collect();
        assert_eq!(times, [30]);
        assert_eq!(history.events(&Query::default()).unwrap().len(), 4);
    }

    #[test]
    fn events_come_back_oldest_first() {
        let (_dir, history) = open();
        history.try_record(30, "a", None, &[]).unwrap();
        history.try_record(10, "b", None, &[]).unwrap();
        let times: Vec<i64> = history
            .events(&Query::default())
            .unwrap()
            .iter()
            .map(|e| e.time)
            .collect();
        assert_eq!(times, [10, 30]);
    }

    #[test]
    fn invalid_kinds_keys_and_values_are_rejected() {
        let (_dir, history) = open();
        assert!(history.try_record(1, "Bad Kind", None, &[]).is_err());
        assert!(
            history
                .try_record(1, "ok", None, &[("Bad", json!(1))])
                .is_err()
        );
        assert!(
            history
                .try_record(1, "ok", None, &[("k", json!([1]))])
                .is_err()
        );
        assert!(
            history
                .try_record(1, "ok", None, &[("k", json!(1.5))])
                .is_err()
        );
        assert!(history.events(&Query::default()).unwrap().is_empty());
    }

    #[test]
    fn the_database_is_private_and_reopens_with_its_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h/history.db");
        {
            let history = History::open(&path).unwrap();
            history.try_record(1, "bkp", None, &[]).unwrap();
        }
        assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            std::fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
        let history = History::open(&path).unwrap();
        assert_eq!(history.events(&Query::default()).unwrap().len(), 1);
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        drop(History::open(&path).unwrap());
        let connection = Connection::open(&path).unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        drop(connection);
        assert!(History::open(&path).is_err());
    }

    #[test]
    fn record_swallows_errors_and_warns_only_once() {
        let (_dir, history) = open();
        let (logger, err) = logger();
        history.record(&logger, 1, "Bad Kind", None, &[]);
        history.record(&logger, 2, "Bad Kind", None, &[]);
        let text = err.text();
        assert_eq!(text.matches("History archive").count(), 1, "{text}");
        assert!(text.contains("the run is not affected"));
        history.record(&logger, 3, "good", None, &[]);
        assert_eq!(history.events(&Query::default()).unwrap().len(), 1);
    }

    #[test]
    fn a_snapshot_is_a_consistent_private_copy() {
        let (dir, history) = open();
        history
            .try_record(1, "bkp", None, &[("st", json!(0))])
            .unwrap();
        let copy = dir.path().join("snapshot.db");
        history.snapshot_to(&copy).unwrap();
        assert_eq!(std::fs::metadata(&copy).unwrap().mode() & 0o777, 0o600);
        let restored = History::open(&copy).unwrap();
        assert_eq!(restored.events(&Query::default()).unwrap().len(), 1);
        assert!(history.snapshot_to(&copy).is_err(), "never overwrite");
    }

    #[test]
    fn opening_does_not_wait_for_another_writer() {
        // Incident 2026-12-27: during a defrag and a scrub many runs said
        // "history database: database is locked" and lost their events.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        drop(History::open(&path).unwrap());
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let before = std::time::Instant::now();
        let history = History::open(&path).unwrap();
        assert!(history.events(&Query::default()).unwrap().is_empty());
        assert!(before.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn two_connections_can_write_the_same_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let a = History::open(&path).unwrap();
        let b = History::open(&path).unwrap();
        a.try_record(1, "x", None, &[]).unwrap();
        b.try_record(2, "y", None, &[]).unwrap();
        assert_eq!(a.events(&Query::default()).unwrap().len(), 2);
    }
}
