//! `web.db`: what the cockpit measures and reads from the access logs. Only
//! the cockpit uses it. Nothing in it is ever lost (operator 2026-12-23): old
//! days move into a packed form (`pack`).

use crate::error::{Error, Result};
use crate::log::Logger;
use crate::paths::Paths;
use jiff::tz::TimeZone;
use rusqlite::{Connection, OpenFlags, params};
use std::collections::BTreeMap;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

/// The form of the kept requests (2: where a request comes from, and the
/// program). It stays: a new form would throw the old data away, also when
/// 0.11.1 comes back by a rollback. New things get new tables or columns.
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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub time: i64,
    pub stack: String,
    pub source: String,
    /// The name of a known device.
    pub who: String,
    pub ip: String,
    /// The program, from its own words.
    pub program: String,
    pub verdict: String,
    /// Method and shortened path.
    pub line: String,
    pub status: u16,
    /// `None` if the time says nothing (long polls, web sockets).
    pub ms: Option<u32>,
    pub bytes: u64,
    /// What came in with the request; only summed up (V-672), 0 when read back.
    pub up: u64,
}

pub struct Store {
    pub db: Connection,
}

#[allow(clippy::needless_pass_by_value)] // for map_err
#[must_use]
pub fn failed(error: rusqlite::Error) -> Error {
    Error::failure(format!("web database: {error}"))
}

/// Whether a request came from the internet or from home; the server asking
/// itself moves nothing (V-672).
fn side(source: &str) -> Option<&'static str> {
    match source {
        "server" => None,
        "home" | "device" => Some("home"),
        _ => Some("internet"),
    }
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

/// V-631: the tables of the sums per hour, filled once from the requests that
/// are there; from then on every new request adds to them.
fn hourly(db: &Connection) -> Result<()> {
    let there: bool = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'tries'",
            [],
            |row| row.get(0),
        )
        .map_err(failed)?;
    if there {
        return Ok(());
    }
    db.execute_batch(
        "BEGIN IMMEDIATE;
         CREATE TABLE IF NOT EXISTS hits (
             t INTEGER NOT NULL, ip TEXT NOT NULL, stack TEXT NOT NULL,
             n INTEGER NOT NULL, failed INTEGER NOT NULL, scanner INTEGER NOT NULL,
             PRIMARY KEY (t, ip, stack)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS tries (
             t INTEGER NOT NULL, ip TEXT NOT NULL, line TEXT NOT NULL, n INTEGER NOT NULL,
             PRIMARY KEY (t, ip, line)) WITHOUT ROWID;
         INSERT OR IGNORE INTO hits
             SELECT t - t % 3600, ip, stack, COUNT(*), SUM(verdict = 'failed'), SUM(src = 'scanner')
             FROM req WHERE src != 'server' GROUP BY 1, 2, 3;
         INSERT OR IGNORE INTO tries
             SELECT t - t % 3600, ip, line, COUNT(*) FROM req WHERE src = 'scanner' GROUP BY 1, 2, 3;
         COMMIT;",
    )
    .map_err(failed)
}

/// Writes requests, their sums, and up to where the log was read.
fn fill(step: &Connection, requests: &[Request], file: &str, inode: u64, at: u64) -> Result<()> {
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
        .prepare_cached("INSERT INTO lat VALUES (?1,?2,?3,1) ON CONFLICT DO UPDATE SET n = n + 1")
        .map_err(failed)?;
    // V-631: per hour and address, what the countries are counted from.
    let mut hit = step
        .prepare_cached(
            "INSERT INTO hits VALUES (?1,?2,?3,1,?4,?5) ON CONFLICT DO UPDATE SET
                 n = n + 1, failed = failed + excluded.failed, scanner = scanner + excluded.scanner",
        )
        .map_err(failed)?;
    let mut tried = step
        .prepare_cached("INSERT INTO tries VALUES (?1,?2,?3,1) ON CONFLICT DO UPDATE SET n = n + 1")
        .map_err(failed)?;
    // V-672: per hour, service and side what came in and went out.
    let mut volume = step
        .prepare_cached(
            "INSERT INTO volume VALUES (?1,?2,?3,?4,?5) ON CONFLICT DO UPDATE SET
                 received = received + excluded.received, sent = sent + excluded.sent",
        )
        .map_err(failed)?;
    for r in requests {
        let hour = r.time - r.time.rem_euclid(3600);
        if let Some(side) = side(&r.source) {
            let (up, down) = (
                i64::try_from(r.up).unwrap_or(i64::MAX),
                i64::try_from(r.bytes).unwrap_or(i64::MAX),
            );
            volume
                .execute(params![hour, r.stack, side, up, down])
                .map_err(failed)?;
        }
        if r.source != "server" {
            let scanner = r.source == "scanner";
            hit.execute(params![hour, r.ip, r.stack, r.verdict == "failed", scanner])
                .map_err(failed)?;
            if scanner {
                tried.execute(params![hour, r.ip, r.line]).map_err(failed)?;
            }
        }
        let bytes = i64::try_from(r.bytes).unwrap_or(i64::MAX);
        let bin = r.time - r.time.rem_euclid(BIN);
        one.execute(params![
            r.time, r.stack, r.source, r.who, r.ip, r.program, r.verdict, r.line, r.status, r.ms,
            bytes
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
    Ok(())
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
        let form: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(failed)?;
        if form > FORM {
            return Err(Error::failure(
                "web.db was written by a newer version of AXIOM",
            ));
        }
        if form < FORM {
            db.pragma_update(None, "user_version", FORM)
                .map_err(failed)?;
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS req (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, src TEXT NOT NULL, who TEXT NOT NULL,
                 ip TEXT NOT NULL, program TEXT NOT NULL, verdict TEXT NOT NULL, line TEXT NOT NULL,
                 status INTEGER NOT NULL, ms INTEGER, bytes INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS req_t ON req (t);
             -- V-536: what the page asks every minute, without the long lines.
             CREATE INDEX IF NOT EXISTS req_who ON req (t, src, verdict, stack, ip, ms, bytes);
             CREATE INDEX IF NOT EXISTS req_failed ON req (t) WHERE verdict = 'failed';
             CREATE INDEX IF NOT EXISTS req_scan ON req (t) WHERE src = 'scanner';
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
             CREATE TABLE IF NOT EXISTS dayline (
                 k TEXT NOT NULL, t INTEGER NOT NULL, avg REAL NOT NULL, low REAL NOT NULL, high REAL NOT NULL,
                 PRIMARY KEY (k, t)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS pack (
                 kind TEXT NOT NULL, day INTEGER NOT NULL, data BLOB NOT NULL,
                 PRIMARY KEY (kind, day));
             CREATE TABLE IF NOT EXISTS daily (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, src TEXT NOT NULL,
                 n INTEGER NOT NULL, failed INTEGER NOT NULL, bytes INTEGER NOT NULL,
                 PRIMARY KEY (t, stack, src)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS outside (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, kind TEXT NOT NULL, country TEXT NOT NULL,
                 n INTEGER NOT NULL, PRIMARY KEY (t, stack, kind, country)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS jobrun (
                 job TEXT NOT NULL, start INTEGER NOT NULL, ended INTEGER NOT NULL,
                 code INTEGER NOT NULL, PRIMARY KEY (job, start)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS dbsize (
                 t INTEGER NOT NULL, c TEXT NOT NULL, db TEXT NOT NULL, tab TEXT NOT NULL,
                 bytes INTEGER NOT NULL, PRIMARY KEY (c, t, db, tab)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS ssh (
                 day INTEGER NOT NULL, user TEXT NOT NULL, ip TEXT NOT NULL, how TEXT NOT NULL,
                 n INTEGER NOT NULL, first INTEGER NOT NULL, last INTEGER NOT NULL,
                 PRIMARY KEY (day, user, ip, how)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS ban (
                 t INTEGER NOT NULL, ip TEXT NOT NULL, why TEXT NOT NULL, until INTEGER NOT NULL,
                 PRIMARY KEY (t, ip, why)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS space (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, kind TEXT NOT NULL, bytes INTEGER NOT NULL,
                 PRIMARY KEY (t, stack, kind)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS load (
                 t INTEGER NOT NULL, disk TEXT NOT NULL, stack TEXT NOT NULL,
                 r INTEGER NOT NULL, w INTEGER NOT NULL, PRIMARY KEY (t, disk, stack)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS trouble (
                 key TEXT NOT NULL, start INTEGER NOT NULL, ended INTEGER, seen INTEGER NOT NULL,
                 text TEXT NOT NULL, PRIMARY KEY (key, start)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS mishap (
                 t INTEGER NOT NULL, c TEXT NOT NULL, kind TEXT NOT NULL, n INTEGER NOT NULL,
                 PRIMARY KEY (t, c, kind)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS bootphase (
                 boot INTEGER NOT NULL, phase TEXT NOT NULL, ms INTEGER NOT NULL,
                 PRIMARY KEY (boot, phase));
             CREATE TABLE IF NOT EXISTS bootup (
                 boot INTEGER NOT NULL, c TEXT NOT NULL, started INTEGER NOT NULL, ready INTEGER,
                 PRIMARY KEY (boot, c)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS pos (
                 file TEXT PRIMARY KEY, inode INTEGER NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS volume (
                 t INTEGER NOT NULL, stack TEXT NOT NULL, side TEXT NOT NULL,
                 received INTEGER NOT NULL, sent INTEGER NOT NULL,
                 PRIMARY KEY (t, stack, side)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v TEXT NOT NULL) WITHOUT ROWID;",
        )
        .map_err(failed)?;
        hourly(&db)?;
        Ok(Self { db })
    }

    /// Stores requests and where the log was read up to, in one step: an
    /// abort neither loses nor doubles any.
    ///
    /// # Errors
    /// The database cannot be written.
    pub fn add(&self, requests: &[Request], file: &str, inode: u64, at: u64) -> Result<()> {
        let step = self.db.unchecked_transaction().map_err(failed)?;
        fill(&step, requests, file, inode, at)?;
        step.commit().map_err(failed)
    }

    /// The same for requests of days whose sums were made already: they are
    /// added to these too.
    ///
    /// # Errors
    /// The database cannot be written.
    pub fn add_old(
        &self,
        requests: &[Request],
        file: &str,
        inode: u64,
        at: u64,
        zone: &TimeZone,
    ) -> Result<()> {
        let mut sums: BTreeMap<(i64, &str, &str), (i64, i64, i64)> = BTreeMap::new();
        for r in requests {
            let day = jiff::Timestamp::from_second(r.time)
                .ok()
                .and_then(|t| t.to_zoned_datetime(zone.clone()).start_of_day().ok())
                .map_or(r.time, |z| z.timestamp().as_second());
            let sum = sums.entry((day, &r.stack, &r.source)).or_default();
            sum.0 += 1;
            sum.1 += i64::from(r.verdict == "failed");
            sum.2 += i64::try_from(r.bytes).unwrap_or(0);
        }
        let step = self.db.unchecked_transaction().map_err(failed)?;
        fill(&step, requests, file, inode, at)?;
        for ((day, stack, source), (n, bad, bytes)) in sums {
            step.execute(
                "INSERT INTO daily VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT DO UPDATE SET n = n + excluded.n,
                     failed = failed + excluded.failed, bytes = bytes + excluded.bytes",
                params![day, stack, source, n, bad, bytes],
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

    /// Requests per local day and measurements per day, for the long view.
    /// They stay for good; only the newest ones are calculated anew.
    ///
    /// # Errors
    /// The database cannot be written.
    pub fn summarize(&self, now: i64, zone: &TimeZone, curves: bool) -> Result<()> {
        let one = |sql: &str| -> Option<i64> {
            self.db
                .query_row(sql, [], |row| row.get::<_, Option<i64>>(0))
                .ok()
                .flatten()
        };
        let step = self.db.unchecked_transaction().map_err(failed)?;
        if let Some(from) = curves
            .then(|| one("SELECT MAX(t) FROM dayline").or_else(|| one("SELECT MIN(t) FROM sample")))
            .flatten()
        {
            // Begins with a whole day: half of one would replace it.
            step.execute(
                // Containers, programs and services of the host count over
                // every minute of the day in which the server was measured.
                "INSERT OR REPLACE INTO dayline
                 WITH minutes AS (
                     SELECT t / 86400 AS day, COUNT(*) AS n FROM sample
                     WHERE t >= ?1 AND k = 'cpu' GROUP BY 1)
                 SELECT k, t / 86400 * 86400,
                     CASE WHEN substr(k, 1, 2) IN ('c.', 'p.', 'u.')
                         THEN SUM(v) / MAX(COUNT(*), IFNULL(MAX(n), 0))
                         ELSE AVG(v) END,
                     MIN(v), MAX(v)
                 FROM sample LEFT JOIN minutes ON minutes.day = t / 86400
                 WHERE t >= ?1 GROUP BY 1, 2",
                [from - from.rem_euclid(86_400)],
            )
            .map_err(failed)?;
        }
        // The day before the newest one too: its last lines came later.
        let from = one("SELECT MAX(t) FROM daily")
            .map(|t| t - 43_200)
            .or_else(|| one("SELECT MIN(t) FROM agg"));
        if let Some(from) = from {
            let date = |t: i64| {
                jiff::Timestamp::from_second(t)
                    .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
                    .to_zoned_datetime(zone.clone())
                    .date()
            };
            let (mut day, last) = (date(from), date(now));
            while day <= last {
                let Ok(next) = day.tomorrow() else { break };
                let start = |d: jiff::civil::Date| {
                    d.to_zoned_datetime(zone.clone())
                        .map_or(now, |z| z.timestamp().as_second())
                };
                step.execute(
                    "INSERT OR REPLACE INTO daily
                     SELECT ?1, stack, src, SUM(n),
                            SUM(CASE verdict WHEN 'failed' THEN n ELSE 0 END), SUM(bytes)
                     FROM agg WHERE t >= ?1 AND t < ?2 GROUP BY stack, src",
                    params![start(day), start(next)],
                )
                .map_err(failed)?;
                day = next;
            }
        }
        step.commit().map_err(failed)
    }
}

/// Copies of the databases for the backup: a file that is written to while
/// Borg reads it may be useless afterwards. A failure is a warning, the
/// backup goes on.
pub fn copies(paths: &Paths, logger: &Logger) {
    for name in ["history.db", "web.db"] {
        let source = paths.state_dir().join(name);
        if source.exists()
            && let Err(error) = copy(&source)
        {
            logger.warn(&format!(
                "No fresh copy of {name} for the backup: {}",
                error.message()
            ));
        }
    }
}

fn copy(source: &Path) -> Result<()> {
    let io = |e: std::io::Error| Error::failure(e.to_string());
    let part = source.with_extension("db.copy.part");
    let done = source.with_extension("db.copy");
    let size = std::fs::metadata(source).map_err(io)?.len();
    let disk = rustix::fs::statvfs(source).map_err(|e| Error::failure(e.to_string()))?;
    if disk.f_bavail.saturating_mul(disk.f_frsize) < size.saturating_mul(3) {
        return Err(Error::failure("too little free space"));
    }
    match std::fs::remove_file(&part) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
        _ => {}
    }
    // With mode 0600 before anything is in it; SQLite accepts an empty file.
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)
        .map_err(io)?;
    let made = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .and_then(|db| {
            db.busy_timeout(Duration::from_secs(30))?;
            db.execute("VACUUM INTO ?1", params![part.to_string_lossy()])
        })
        .map_err(failed);
    if let Err(error) = made {
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    std::fs::rename(&part, &done).map_err(io)
}
