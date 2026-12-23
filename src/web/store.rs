//! `web.db`: what the cockpit measures and reads from the access logs. Only
//! the cockpit uses it; it may be deleted at any time.

use crate::error::{Error, Result};
use rusqlite::{Connection, params};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

/// Single requests with their address are kept this long.
const REQUESTS: i64 = 2 * 86_400;
/// Sums without addresses.
const SUMS: i64 = 35 * 86_400;
/// Measurements.
const SAMPLES: i64 = 8 * 86_400;
/// Raised when the meaning of the kept requests changes (2: where a request
/// comes from, and the program).
const FORM: i64 = 2;
/// The length of one sum in seconds.
pub const BIN: i64 = 300;

/// Upper limits of the classes of answer times in ms; the last one is open.
pub const CLASSES: [u32; 12] = [
    5,
    10,
    20,
    50,
    100,
    200,
    500,
    1_000,
    2_000,
    5_000,
    10_000,
    u32::MAX,
];

/// One request of an access log, already classified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub time: i64,
    pub stack: String,
    pub source: &'static str,
    /// The name of a known device.
    pub who: String,
    pub ip: String,
    /// The program, from its own words.
    pub program: String,
    pub verdict: &'static str,
    /// Method and shortened path.
    pub line: String,
    pub status: u16,
    /// `None` if the time says nothing (long polls, web sockets).
    pub ms: Option<u32>,
    pub bytes: u64,
}

pub struct Store {
    pub db: Connection,
}

#[allow(clippy::needless_pass_by_value)] // for map_err
#[must_use]
pub fn failed(error: rusqlite::Error) -> Error {
    Error::failure(format!("web database: {error}"))
}

fn class(ms: u32) -> usize {
    CLASSES
        .iter()
        .position(|limit| ms < *limit)
        .unwrap_or(CLASSES.len() - 1)
}

/// The value below which `share` percent of the answers lie, from the counts
/// per class; inside a class it is interpolated.
#[must_use]
pub fn quantile(counts: &[u64], share: u64) -> Option<u64> {
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return None;
    }
    let wanted = (total * share).div_ceil(100).max(1);
    let mut below = 0;
    for (index, count) in counts.iter().enumerate() {
        if below + count >= wanted {
            let low = if index == 0 {
                0
            } else {
                u64::from(CLASSES[index - 1])
            };
            let high = if index + 1 >= CLASSES.len() {
                return Some(low);
            } else {
                u64::from(CLASSES[index])
            };
            return Some(low + (high - low) * (wanted - below) / count);
        }
        below += count;
    }
    None
}

impl Store {
    /// Opens or creates the database.
    ///
    /// # Errors
    /// It cannot be opened.
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path).map_err(failed)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| Error::failure(format!("cannot protect {}: {e}", path.display())))?;
        db.busy_timeout(Duration::from_secs(10)).map_err(failed)?;
        db.pragma_update(None, "journal_mode", "WAL")
            .map_err(failed)?;
        // Kept data of another form is thrown away and read anew.
        let form: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(failed)?;
        if form != FORM {
            db.execute_batch(
                "DROP TABLE IF EXISTS req; DROP TABLE IF EXISTS agg;
                 DROP TABLE IF EXISTS lat; DROP TABLE IF EXISTS pos;",
            )
            .map_err(failed)?;
            db.pragma_update(None, "user_version", FORM)
                .map_err(failed)?;
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS req (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, src TEXT NOT NULL, who TEXT NOT NULL,
                 ip TEXT NOT NULL, program TEXT NOT NULL, verdict TEXT NOT NULL, line TEXT NOT NULL,
                 status INTEGER NOT NULL, ms INTEGER, bytes INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS req_t ON req (t);
             CREATE TABLE IF NOT EXISTS agg (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, src TEXT NOT NULL, verdict TEXT NOT NULL,
                 n INTEGER NOT NULL, bytes INTEGER NOT NULL,
                 PRIMARY KEY (t, stack, src, verdict)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS lat (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, class INTEGER NOT NULL, n INTEGER NOT NULL,
                 PRIMARY KEY (t, stack, class)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS sample (
                 t INTEGER NOT NULL, k TEXT NOT NULL, v REAL NOT NULL,
                 PRIMARY KEY (t, k)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS pos (
                 file TEXT PRIMARY KEY, inode INTEGER NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL) WITHOUT ROWID;",
        )
        .map_err(failed)?;
        Ok(Self { db })
    }

    /// Stores requests and where the log was read up to, in one step: an
    /// abort neither loses nor doubles any.
    ///
    /// # Errors
    /// The database cannot be written.
    pub fn add(&self, requests: &[Request], file: &str, inode: u64, at: u64) -> Result<()> {
        let step = self.db.unchecked_transaction().map_err(failed)?;
        {
            let mut one = step
                .prepare_cached("INSERT INTO req VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)")
                .map_err(failed)?;
            let mut sum = step
                .prepare_cached(
                    "INSERT INTO agg VALUES (?1,?2,?3,?4,1,?5)
                     ON CONFLICT DO UPDATE SET n = n + 1, bytes = bytes + excluded.bytes",
                )
                .map_err(failed)?;
            let mut lat = step
                .prepare_cached(
                    "INSERT INTO lat VALUES (?1,?2,?3,1) ON CONFLICT DO UPDATE SET n = n + 1",
                )
                .map_err(failed)?;
            for r in requests {
                let bytes = i64::try_from(r.bytes).unwrap_or(i64::MAX);
                let bin = r.time - r.time.rem_euclid(BIN);
                one.execute(params![
                    r.time, r.stack, r.source, r.who, r.ip, r.program, r.verdict, r.line, r.status,
                    r.ms, bytes
                ])
                .map_err(failed)?;
                sum.execute(params![bin, r.stack, r.source, r.verdict, bytes])
                    .map_err(failed)?;
                if let Some(ms) = r.ms {
                    let class = i64::try_from(class(ms)).unwrap_or(0);
                    lat.execute(params![bin, r.stack, class]).map_err(failed)?;
                }
            }
            step.execute(
                "INSERT INTO pos VALUES (?1,?2,?3)
                 ON CONFLICT DO UPDATE SET inode = excluded.inode, at = excluded.at",
                params![
                    file,
                    i64::try_from(inode).unwrap_or(0),
                    i64::try_from(at).unwrap_or(0)
                ],
            )
            .map_err(failed)?;
        }
        step.commit().map_err(failed)
    }

    /// Up to where a log was read: inode and byte.
    #[must_use]
    pub fn position(&self, file: &str) -> Option<(u64, u64)> {
        self.db
            .query_row("SELECT inode, at FROM pos WHERE file = ?1", [file], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .ok()
            .map(|(inode, at)| {
                (
                    u64::try_from(inode).unwrap_or(0),
                    u64::try_from(at).unwrap_or(0),
                )
            })
    }

    /// Stores one round of measurements.
    ///
    /// # Errors
    /// The database cannot be written.
    pub fn measure(&self, time: i64, values: &[(String, f64)]) -> Result<()> {
        let step = self.db.unchecked_transaction().map_err(failed)?;
        for (key, value) in values.iter().filter(|(_, v)| v.is_finite()) {
            step.execute(
                "INSERT OR REPLACE INTO sample VALUES (?1,?2,?3)",
                params![time, key, value],
            )
            .map_err(failed)?;
        }
        step.commit().map_err(failed)
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<String> {
        self.db
            .query_row("SELECT v FROM kv WHERE k = ?1", [key], |row| row.get(0))
            .ok()
    }

    /// Keeps one text for the next run.
    ///
    /// # Errors
    /// The database cannot be written.
    pub fn put(&self, key: &str, value: &str) -> Result<()> {
        self.db
            .execute(
                "INSERT OR REPLACE INTO kv VALUES (?1,?2)",
                params![key, value],
            )
            .map(|_| ())
            .map_err(failed)
    }

    /// Deletes what is older than its time.
    ///
    /// # Errors
    /// The database cannot be written.
    pub fn forget(&self, now: i64) -> Result<()> {
        for (table, keep) in [
            ("req", REQUESTS),
            ("agg", SUMS),
            ("lat", SUMS),
            ("sample", SAMPLES),
        ] {
            self.db
                .execute(&format!("DELETE FROM {table} WHERE t < ?1"), [now - keep])
                .map_err(failed)?;
        }
        Ok(())
    }
}
