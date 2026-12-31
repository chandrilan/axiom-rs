//! Old days of `web.db` in a small form (V-352). A day of minutes takes
//! 2.5 MB as rows and well under 0.1 MB here, because a value is only the
//! difference to the one before, and texts stand in a list once.
//!
//! Requests come back exactly as they were; after 90 days the addresses of
//! strangers are shortened. Measurements are rounded to
//! 0.05 percent. A day is only removed from the rows after its packed form
//! was read back and compared.

use super::store::{Request, Store, failed};
use crate::error::{Error, Result};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const DAY: i64 = 86_400;
/// So long everything also stays as rows; the page asks for these days.
const FRESH: i64 = 10 * DAY;
/// After this time the addresses of strangers are shortened (V-350).
pub(super) const PRIVATE: i64 = 90 * DAY;
/// Up to which day that was done.
const SHORT: &str = "short";
/// First byte of a packed day; another number is another form.
const FORM: u8 = 1;
/// The rounding of measurements: steps of 0.1 percent.
const STEP: f64 = 0.001;
/// No day unpacks to more than this.
const LIMIT: u64 = 1 << 30;

/// The measurements of one day: when, and per name one value or none each.
pub type Samples = (Vec<i64>, BTreeMap<String, Vec<Option<f64>>>);

fn bad() -> Error {
    Error::failure("web database: a packed day cannot be read")
}

/// Whole numbers of any size, small ones in one byte.
fn put(out: &mut Vec<u8>, number: i64) {
    let mut rest = (number.cast_unsigned() << 1) ^ (number >> 63).cast_unsigned();
    while rest > 127 {
        out.push(u8::try_from(rest & 127).unwrap_or(0) | 128);
        rest >>= 7;
    }
    out.push(u8::try_from(rest).unwrap_or(0));
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put(out, i64::try_from(text.len()).unwrap_or(0));
    out.extend_from_slice(text.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn number(&mut self) -> Result<i64> {
        let mut value = 0_u64;
        for shift in (0..64).step_by(7) {
            let (first, rest) = self.0.split_first().ok_or_else(bad)?;
            self.0 = rest;
            value |= u64::from(first & 127) << shift;
            if first & 128 == 0 {
                return Ok((value >> 1).cast_signed() ^ -(value & 1).cast_signed());
            }
        }
        Err(bad())
    }

    fn count(&mut self) -> Result<usize> {
        usize::try_from(self.number()?).map_err(|_| bad())
    }

    fn text(&mut self) -> Result<String> {
        let length = self.count()?;
        let (text, rest) = self.0.split_at_checked(length).ok_or_else(bad)?;
        self.0 = rest;
        String::from_utf8(text.to_vec()).map_err(|_| bad())
    }
}

pub(super) fn press(raw: &[u8]) -> Result<Vec<u8>> {
    let mut packer = DeflateEncoder::new(vec![FORM], Compression::best());
    packer
        .write_all(raw)
        .and_then(|()| packer.finish())
        .map_err(|e| Error::failure(format!("web database: {e}")))
}

pub(super) fn unpress(data: &[u8]) -> Result<Vec<u8>> {
    let packed = data.strip_prefix(&[FORM]).ok_or_else(bad)?;
    let mut raw = Vec::new();
    DeflateDecoder::new(packed)
        .take(LIMIT)
        .read_to_end(&mut raw)
        .map_err(|_| bad())?;
    Ok(raw)
}

/// The step a value lies on: even steps in percent, not in units.
#[allow(clippy::cast_possible_truncation)] // far below the limit
fn step(value: f64) -> i64 {
    (value.abs().ln_1p() / STEP).round().copysign(value) as i64
}

#[allow(clippy::cast_precision_loss)]
fn value(step: i64) -> f64 {
    let step = step as f64;
    (step.abs() * STEP).exp_m1().copysign(step)
}

fn pack_samples((times, lines): &Samples) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    put(&mut out, i64::try_from(times.len()).unwrap_or(0));
    let mut last = 0;
    for time in times {
        put(&mut out, time - last);
        last = *time;
    }
    put(&mut out, i64::try_from(lines.len()).unwrap_or(0));
    for (name, values) in lines {
        put_text(&mut out, name);
        // Which are missing: lengths of the runs, beginning with present ones.
        let mut runs = Vec::new();
        let (mut present, mut length) = (true, 0);
        for value in values {
            if value.is_some() == present {
                length += 1;
            } else {
                runs.push(length);
                (present, length) = (!present, 1);
            }
        }
        runs.push(length);
        put(&mut out, i64::try_from(runs.len()).unwrap_or(0));
        for run in runs {
            put(&mut out, run);
        }
        let mut last = 0;
        for now in values.iter().flatten().map(|v| step(*v)) {
            put(&mut out, now - last);
            last = now;
        }
    }
    press(&out)
}

/// The measurements of a day as [`sample_file`] wrote them.
///
/// # Errors
/// The data is not a packed day.
pub fn unpack_samples(data: &[u8]) -> Result<Samples> {
    let raw = unpress(data)?;
    let mut from = Reader(&raw);
    let (mut times, mut last) = (Vec::new(), 0_i64);
    for _ in 0..from.count()? {
        last = last.checked_add(from.number()?).ok_or_else(bad)?;
        times.push(last);
    }
    let mut lines = BTreeMap::new();
    for _ in 0..from.count()? {
        let name = from.text()?;
        let mut runs = Vec::new();
        for _ in 0..from.count()? {
            runs.push(from.count()?);
        }
        let (mut values, mut last) = (Vec::new(), 0_i64);
        for (index, run) in runs.into_iter().enumerate() {
            if run > times.len() - values.len() {
                return Err(bad());
            }
            for _ in 0..run {
                values.push(if index % 2 == 0 {
                    last = last.checked_add(from.number()?).ok_or_else(bad)?;
                    Some(value(last))
                } else {
                    None
                });
            }
        }
        lines.insert(name, values);
    }
    Ok((times, lines))
}

/// The fields of a request that are texts, in the order they are packed.
fn texts(r: &Request) -> [&str; 7] {
    [
        &r.stack, &r.source, &r.who, &r.ip, &r.program, &r.verdict, &r.line,
    ]
}

fn pack_requests(list: &[Request]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    put(&mut out, i64::try_from(list.len()).unwrap_or(0));
    let mut before = 0;
    for r in list {
        put(&mut out, r.time - before);
        before = r.time;
    }
    for field in 0..7 {
        let mut known: HashMap<&str, i64> = HashMap::new();
        let (mut order, mut places) = (Vec::new(), Vec::new());
        for r in list {
            let text = texts(r)[field];
            let next = i64::try_from(known.len()).unwrap_or(0);
            let place = *known.entry(text).or_insert_with(|| {
                order.push(text);
                next
            });
            places.push(place);
        }
        put(&mut out, i64::try_from(order.len()).unwrap_or(0));
        for text in order {
            put_text(&mut out, text);
        }
        for place in places {
            put(&mut out, place);
        }
    }
    for r in list {
        put(&mut out, i64::from(r.status));
    }
    for r in list {
        put(&mut out, r.ms.map_or(-1, i64::from));
    }
    for r in list {
        put(&mut out, i64::try_from(r.bytes).unwrap_or(i64::MAX));
    }
    press(&out)
}

/// Reads one packed day.
///
/// # Errors
/// It is damaged or in another form.
pub fn unpack_requests(data: &[u8]) -> Result<Vec<Request>> {
    let raw = unpress(data)?;
    let mut from = Reader(&raw);
    let length = from.count()?;
    let (mut list, mut before) = (Vec::new(), 0_i64);
    for _ in 0..length {
        before = before.checked_add(from.number()?).ok_or_else(bad)?;
        list.push(Request {
            time: before,
            ..Request::default()
        });
    }
    for field in 0..7 {
        let mut known = Vec::new();
        for _ in 0..from.count()? {
            known.push(from.text()?);
        }
        for r in &mut list {
            let text = known.get(from.count()?).ok_or_else(bad)?.clone();
            *match field {
                0 => &mut r.stack,
                1 => &mut r.source,
                2 => &mut r.who,
                3 => &mut r.ip,
                4 => &mut r.program,
                5 => &mut r.verdict,
                _ => &mut r.line,
            } = text;
        }
    }
    for r in &mut list {
        r.status = u16::try_from(from.number()?).map_err(|_| bad())?;
    }
    for r in &mut list {
        r.ms = u32::try_from(from.number()?).ok();
    }
    for r in &mut list {
        r.bytes = u64::try_from(from.number()?).map_err(|_| bad())?;
    }
    Ok(list)
}

fn packed(store: &Store, kind: &str, day: i64) -> Result<Option<Vec<u8>>> {
    store
        .db
        .query_row(
            "SELECT data FROM pack WHERE kind = ?1 AND day = ?2",
            params![kind, day],
            |row| row.get(0),
        )
        .optional()
        .map_err(failed)
}

/// The days whose requests are packed.
///
/// # Errors
/// The database cannot be read.
pub fn packed_days(store: &Store) -> Result<Vec<i64>> {
    days(
        store,
        "SELECT day FROM pack WHERE kind = 'req' ORDER BY day",
    )
}

/// The days that still have rows, and are not packed yet.
///
/// # Errors
/// The database cannot be read.
pub fn fresh_days(store: &Store) -> Result<Vec<i64>> {
    days(
        store,
        "WITH RECURSIVE d(day) AS (
             SELECT MIN(t) / 86400 * 86400 FROM req
             UNION ALL
             SELECT (SELECT MIN(t) FROM req WHERE t >= day + 86400) / 86400 * 86400 FROM d
             WHERE day IS NOT NULL)
         SELECT day FROM d WHERE day IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM pack WHERE kind = 'req' AND pack.day = d.day)",
    )
}

fn days(store: &Store, sql: &str) -> Result<Vec<i64>> {
    let mut statement = store.db.prepare(sql).map_err(failed)?;
    statement
        .query_map([], |row| row.get(0))
        .map_err(failed)?
        .collect::<rusqlite::Result<_>>()
        .map_err(failed)
}

/// The days with measurements, and whether rows of them are still to come.
///
/// # Errors
/// The database cannot be read.
pub fn sample_days(store: &Store) -> Result<Vec<(i64, bool)>> {
    let fresh = days(
        store,
        "WITH RECURSIVE d(day) AS (
             SELECT MIN(t) / 86400 * 86400 FROM sample
             UNION ALL
             SELECT (SELECT MIN(t) FROM sample WHERE t >= day + 86400) / 86400 * 86400 FROM d
             WHERE day IS NOT NULL)
         SELECT day FROM d WHERE day IS NOT NULL",
    )?;
    let mut found: BTreeMap<i64, bool> = days(store, "SELECT day FROM pack WHERE kind = 'sample'")?
        .into_iter()
        .map(|day| (day, false))
        .collect();
    found.extend(fresh.into_iter().map(|day| (day, true)));
    Ok(found.into_iter().collect())
}

/// The measurements of a day in the packed form, without storing it.
///
/// # Errors
/// The database cannot be read.
pub fn sample_file(store: &Store, day: i64) -> Result<Vec<u8>> {
    let rows = rows_of_samples(store, day)?;
    match packed(store, "sample", day)? {
        Some(data) if rows.0.is_empty() => Ok(data),
        Some(data) => pack_samples(&join(unpack_samples(&data)?, rows)),
        None => pack_samples(&rows),
    }
}

/// Up to this day the addresses of strangers are shortened.
#[must_use]
pub fn shortened(store: &Store) -> i64 {
    store
        .get(SHORT)
        .and_then(|t| t.parse().ok())
        .unwrap_or(i64::MIN)
}

/// The packed requests of a day as they lie in the database.
///
/// # Errors
/// The database cannot be read.
pub fn packed_requests(store: &Store, day: i64) -> Result<Option<Vec<u8>>> {
    packed(store, "req", day)
}

/// Packs the rows of a day, without storing it.
///
/// # Errors
/// The database cannot be read.
pub fn pack_fresh(store: &Store, day: i64) -> Result<Vec<u8>> {
    pack_requests(&rows_of_requests(store, day)?)
}

/// The packed requests of the UTC day that begins at `day`.
///
/// # Errors
/// The database or the packed day cannot be read.
pub fn requests(store: &Store, day: i64) -> Result<Vec<Request>> {
    packed(store, "req", day)?.map_or_else(|| Ok(Vec::new()), |data| unpack_requests(&data))
}

/// The packed measurements of the UTC day that begins at `day`.
///
/// # Errors
/// The database or the packed day cannot be read.
pub fn samples(store: &Store, day: i64) -> Result<Samples> {
    packed(store, "sample", day)?
        .map_or_else(|| Ok(Samples::default()), |data| unpack_samples(&data))
}

fn rows_of_requests(store: &Store, day: i64) -> Result<Vec<Request>> {
    let mut statement = store
        .db
        .prepare(
            "SELECT t, stack, src, who, ip, program, verdict, line, status, ms, bytes
             FROM req WHERE t >= ?1 AND t < ?2 ORDER BY t, rowid",
        )
        .map_err(failed)?;
    statement
        .query_map([day, day + DAY], |row| {
            Ok(Request {
                time: row.get(0)?,
                stack: row.get(1)?,
                source: row.get(2)?,
                who: row.get(3)?,
                ip: row.get(4)?,
                program: row.get(5)?,
                verdict: row.get(6)?,
                line: row.get(7)?,
                status: row.get(8)?,
                ms: row.get(9)?,
                bytes: u64::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
                up: 0,
            })
        })
        .map_err(failed)?
        .collect::<rusqlite::Result<_>>()
        .map_err(failed)
}

fn rows_of_samples(store: &Store, day: i64) -> Result<Samples> {
    let mut statement = store
        .db
        .prepare("SELECT t, k, v FROM sample WHERE t >= ?1 AND t < ?2 ORDER BY t")
        .map_err(failed)?;
    let rows: Vec<(i64, String, f64)> = statement
        .query_map([day, day + DAY], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(failed)?
        .collect::<rusqlite::Result<_>>()
        .map_err(failed)?;
    let mut times: Vec<i64> = rows.iter().map(|r| r.0).collect();
    times.dedup();
    let mut lines: BTreeMap<String, Vec<Option<f64>>> = BTreeMap::new();
    for (time, name, value) in rows {
        let place = times.binary_search(&time).unwrap_or(0);
        lines.entry(name).or_insert_with(|| vec![None; times.len()])[place] = Some(value);
    }
    Ok((times, lines))
}

/// Joins what was packed with rows that came later (a log read late).
fn join(old: Samples, new: Samples) -> Samples {
    if old.0.is_empty() {
        return new;
    }
    let mut times: Vec<i64> = old.0.iter().chain(&new.0).copied().collect();
    times.sort_unstable();
    times.dedup();
    let mut lines: BTreeMap<String, Vec<Option<f64>>> = BTreeMap::new();
    for (when, part) in [old, new] {
        for (name, values) in part {
            let line = lines.entry(name).or_insert_with(|| vec![None; times.len()]);
            for (time, value) in when.iter().zip(values) {
                if let (Ok(place), Some(value)) = (times.binary_search(time), value) {
                    line[place] = Some(value);
                }
            }
        }
    }
    (times, lines)
}

/// Whether the unpacked day says the same as before.
fn same(a: &Samples, b: &Samples) -> bool {
    a.0 == b.0
        && a.1.len() == b.1.len()
        && a.1.iter().zip(&b.1).all(|((n, v), (m, w))| {
            n == m
                && v.len() == w.len()
                && v.iter().zip(w).all(|pair| match pair {
                    (None, None) => true,
                    (Some(x), Some(y)) => (x - y).abs() <= (x.abs() + 1.0) * STEP,
                    _ => false,
                })
        })
}

/// The network of an address: enough for the country and the provider, not
/// for a household. With IPv6 a household has a /48 to /64 of its own, so
/// only the part of the provider stays (/32).
pub(super) fn network_of(ip: &str) -> String {
    match ip.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, c, _] = ip.octets();
            Ipv4Addr::new(a, b, c, 0).to_string()
        }
        Ok(IpAddr::V6(ip)) => {
            let [a, b, ..] = ip.segments();
            Ipv6Addr::new(a, b, 0, 0, 0, 0, 0, 0).to_string()
        }
        Err(_) => String::new(),
    }
}

/// Shortens the addresses of everybody but the own devices.
fn shorten(list: &mut [Request]) {
    for r in list {
        if !matches!(&*r.source, "server" | "home" | "device") {
            r.ip = network_of(&r.ip);
        }
    }
}

/// Shortens the next packed day that is old enough; one per run.
///
/// # Errors
/// The database cannot be read or written.
pub fn anonymize(store: &Store, now: i64) -> Result<()> {
    let done = shortened(store);
    let next: Option<i64> = store
        .db
        .query_row(
            "SELECT MIN(day) FROM pack WHERE kind = 'req' AND day > ?1 AND day <= ?2",
            [done, now - PRIVATE - DAY],
            |row| row.get(0),
        )
        .map_err(failed)?;
    let Some(day) = next else { return Ok(()) };
    let work = store.db.unchecked_transaction().map_err(failed)?;
    let mut list = requests(store, day)?;
    shorten(&mut list);
    work.execute(
        "UPDATE pack SET data = ?1 WHERE kind = 'req' AND day = ?2",
        params![pack_requests(&list)?, day],
    )
    .map_err(failed)?;
    store.put(SHORT, &day.to_string())?;
    work.commit().map_err(failed)
}

/// The oldest day that is no longer fresh and still has rows.
fn oldest(store: &Store, now: i64) -> Result<Option<i64>> {
    let oldest: Option<i64> = store
        .db
        .query_row(
            "SELECT MIN(t) FROM (SELECT MIN(t) AS t FROM req UNION ALL SELECT MIN(t) FROM sample)",
            [],
            |row| row.get(0),
        )
        .map_err(failed)?;
    Ok(oldest
        .map(|t| t - t.rem_euclid(DAY))
        .filter(|day| day + DAY + FRESH <= now))
}

/// Whether a day waits for [`tidy`].
///
/// # Errors
/// The database cannot be read.
pub fn behind(store: &Store, now: i64) -> Result<bool> {
    Ok(oldest(store, now)?.is_some())
}

/// Every request of a day, packed or not.
///
/// # Errors
/// The database or the packed day cannot be read.
pub fn whole_day(store: &Store, day: i64) -> Result<Vec<Request>> {
    let mut list = requests(store, day)?;
    list.extend(rows_of_requests(store, day)?);
    Ok(list)
}

/// Packs the oldest day that is no longer fresh and says which it was.
/// Sums that can be calculated from it again go with its rows.
///
/// # Errors
/// The database cannot be written, or a packed day does not read back as it
/// was; then the rows stay.
pub fn tidy(store: &Store, now: i64) -> Result<Option<i64>> {
    let Some(day) = oldest(store, now)? else {
        return Ok(None);
    };
    let work = store.db.unchecked_transaction().map_err(failed)?;
    let mut requests = whole_day(store, day)?;
    requests.sort_by_key(|r| r.time);
    if day + DAY + PRIVATE <= now {
        // Lines that came very late.
        shorten(&mut requests);
    }
    let measured = join(samples(store, day)?, rows_of_samples(store, day)?);
    let (first, second) = (pack_requests(&requests)?, pack_samples(&measured)?);
    if unpack_requests(&first)? != requests || !same(&measured, &unpack_samples(&second)?) {
        return Err(Error::failure(
            "web database: a packed day differs from its rows; the rows stay",
        ));
    }
    for (kind, data) in [("req", first), ("sample", second)] {
        work.execute(
            "INSERT OR REPLACE INTO pack VALUES (?1, ?2, ?3)",
            params![kind, day, data],
        )
        .map_err(failed)?;
    }
    for table in ["req", "sample", "agg", "lat", "hits", "tries"] {
        work.execute(&format!("DELETE FROM {table} WHERE t < ?1"), [day + DAY])
            .map_err(failed)?;
    }
    work.commit().map_err(failed)?;
    Ok(Some(day))
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_798_416_000 / DAY * DAY;

    fn request(n: i64) -> Request {
        Request {
            time: START + n * 9 + n % 3,
            stack: ["matrix", "beszel"][usize::try_from(n % 2).unwrap()].to_owned(),
            source: "browser".to_owned(),
            who: String::new(),
            ip: format!("203.0.113.{}", n * n % 40),
            program: "Firefox".to_owned(),
            verdict: "ok".to_owned(),
            line: format!("GET /ä/{}", n * 7 % 300),
            status: 200,
            ms: (n % 5 != 0).then(|| u32::try_from(n * 31 % 900).unwrap()),
            bytes: u64::try_from(n * 7919 % 90_000).unwrap(),
            up: 0,
        }
    }

    fn count(store: &Store, table: &str) -> i64 {
        store
            .db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn numbers_of_every_size_come_back() {
        let all = [0, 1, -1, 63, 64, -64, -65, 1 << 40, i64::MAX, i64::MIN];
        let mut out = Vec::new();
        for n in all {
            put(&mut out, n);
        }
        let mut from = Reader(&out);
        assert!(all.iter().all(|n| from.number().unwrap() == *n));
        assert!(from.number().is_err());
        for v in [0.0, 0.004, -12.5, 0.83, 97.0, 3.2e9] {
            assert!(
                (value(step(v)) - v).abs() <= (v.abs() + 1.0) * 0.0006,
                "{v}"
            );
        }
    }

    #[test]
    fn an_old_day_is_packed_without_loss_and_late_lines_join_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        let list: Vec<Request> = (0..9000).map(request).collect();
        store.add(&list[1..], "log", 1, 1).unwrap();
        let mut wave = 40.0_f64;
        for minute in 0..1440_i32 {
            wave += (f64::from(minute) * 1.7).sin();
            let mut values = vec![("cpu".to_owned(), wave)];
            // Not there the whole day.
            if !(300..500).contains(&minute) {
                values.push(("mem:x".to_owned(), 1.0e9 + f64::from(minute * 4096)));
            }
            store
                .measure(START + i64::from(minute) * 60, &values)
                .unwrap();
        }
        let before = rows_of_samples(&store, START).unwrap();
        // Still fresh.
        tidy(&store, START + FRESH + DAY - 1).unwrap();
        assert_eq!(count(&store, "pack"), 0);
        let later = START + FRESH + DAY;
        tidy(&store, later).unwrap();
        for table in ["req", "sample", "agg", "lat", "hits", "tries"] {
            assert_eq!(count(&store, table), 0, "{table}");
        }
        assert_eq!(requests(&store, START).unwrap(), list[1..]);
        let after = samples(&store, START).unwrap();
        assert!(same(&before, &after));
        assert_eq!(after.1["mem:x"][400], None);
        // The log of that day had one more line.
        store.add(&list[..1], "log", 1, 2).unwrap();
        tidy(&store, later).unwrap();
        assert_eq!(requests(&store, START).unwrap(), list);
        assert!(same(&before, &samples(&store, START).unwrap()));
        let size: i64 = store
            .db
            .query_row("SELECT SUM(LENGTH(data)) FROM pack", [], |r| r.get(0))
            .unwrap();
        assert!(size < 90_000, "{size}");
    }

    #[test]
    fn addresses_of_strangers_are_shortened_after_ninety_days() {
        for (ip, short) in [
            ("203.0.113.9", "203.0.113.0"),
            ("::ffff:203.0.113.9", "203.0.113.0"),
            ("2001:db8:5:1::7", "2001:db8::"),
            ("nonsense", ""),
        ] {
            assert_eq!(network_of(ip), short);
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("web.db")).unwrap();
        let mut home = request(1);
        home.source = "home".to_owned();
        home.ip = "192.0.2.44".to_owned();
        let mut other = request(2);
        other.ip = "203.0.113.9".to_owned();
        store
            .add(&[home.clone(), other.clone()], "log", 1, 1)
            .unwrap();
        tidy(&store, START + FRESH + DAY).unwrap();
        anonymize(&store, START + PRIVATE + DAY - 1).unwrap();
        assert_eq!(requests(&store, START).unwrap()[1].ip, "203.0.113.9");
        let later = START + PRIVATE + DAY;
        anonymize(&store, later).unwrap();
        other.ip = "203.0.113.0".to_owned();
        assert_eq!(requests(&store, START).unwrap(), [home, other]);
        // A line read very late does not bring a whole address back.
        store.add(&[request(3)], "log", 1, 2).unwrap();
        tidy(&store, later).unwrap();
        anonymize(&store, later).unwrap();
        assert!(requests(&store, START).unwrap()[2].ip.ends_with(".0"));
    }

    #[test]
    fn a_damaged_day_is_an_error_and_no_crash() {
        let whole = pack_requests(&(0..50).map(request).collect::<Vec<_>>()).unwrap();
        assert!(unpack_requests(&whole[..whole.len() / 2]).is_err());
        assert!(unpack_requests(&[9, 1, 2]).is_err());
        assert!(unpack_samples(&whole).is_err());
        assert!(unpack_requests(&[]).is_err());
    }
}
