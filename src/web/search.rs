//! The search over all requests ever kept (V-343). `axiom web update` lays
//! every day down as one packed file; the service of the second lock looks
//! through them, the newest first, a second and a half per question. It
//! gives back where it stopped, so the page can go on.
//!
//! Requests of old days are there with shortened addresses, as in `web.db`.

use super::Env;
use super::pack::{self, DAY};
use super::store::{Request, Store};
use crate::error::{Error, Result};
use crate::fsutil;
use crate::paths::Paths;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// How old the file of the running day may be, in seconds.
const TODAY: i64 = 300;
/// The same while nobody looks.
const TODAY_UNSEEN: i64 = 3600;
/// So long after its end a day can still get lines of a log read late.
const LATE: i64 = 3600;
/// Packed days written per run: the first run does not take minutes.
const PER_RUN: usize = 20;
/// The most a question gives back at once.
const ROWS: usize = 100;
const TIME: Duration = Duration::from_millis(1500);

/// Where the days lie.
#[must_use]
pub fn dir(paths: &Paths) -> PathBuf {
    paths.state_dir().join("web-search")
}

/// Writes the days that are missing or not complete.
///
/// # Errors
/// The database cannot be read or a file cannot be written.
pub fn export(env: &Env<'_>, store: &Store) -> Result<()> {
    let today = if crate::web::looked(env.paths, env.now) {
        TODAY
    } else {
        TODAY_UNSEEN
    };
    let dir = dir(env.paths);
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))
        .map_err(|e| Error::failure(format!("cannot open {}: {e}", dir.display())))?;
    let mut have: BTreeMap<String, i64> = fs::read_dir(&dir)?
        .flatten()
        .map(|e| {
            let at = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_secs()).ok())
                .unwrap_or(0);
            (e.file_name().to_string_lossy().into_owned(), at)
        })
        .collect();
    let write = |name: &str, data: &[u8]| fsutil::write_atomic(&dir.join(name), data, 0o644);
    let short = pack::shortened(store);
    let mut written = 0;
    for day in pack::packed_days(store)?.into_iter().rev() {
        // Another name after the addresses were shortened: the file with the
        // whole ones goes away.
        let name = format!("{day}{}", if day <= short { "s" } else { "p" });
        if have.remove(&name).is_none() {
            if written == PER_RUN {
                // The rows of a fresh day are still there under its number.
                have.remove(&day.to_string());
                continue;
            }
            written += 1;
            if let Some(data) = pack::packed_requests(store, day)? {
                write(&name, &data)?;
            }
        }
    }
    for day in pack::fresh_days(store)? {
        let name = day.to_string();
        let done = have
            .remove(&name)
            .is_some_and(|at| at >= day + DAY + LATE || (0..today).contains(&(env.now - at)));
        if !done {
            write(&name, &pack::pack_fresh(store, day)?)?;
        }
    }
    // The measurements of every day, for looking back (V-552): "m" is a
    // whole day, "n" one that still gets values.
    for (day, fresh) in pack::sample_days(store)?.into_iter().rev() {
        let name = format!("{day}{}", if fresh { "n" } else { "m" });
        let done = have.remove(&name).is_some_and(|at| {
            !fresh || at >= day + DAY + LATE || (0..today).contains(&(env.now - at))
        });
        if done {
            continue;
        }
        if written == PER_RUN && !fresh {
            continue;
        }
        written += usize::from(!fresh);
        write(&name, &pack::sample_file(store, day)?)?;
    }
    for name in have.keys() {
        fs::remove_file(dir.join(name))?;
    }
    Ok(())
}

/// Takes away the files of a day that got more requests; [`export`] writes
/// them anew.
///
/// # Errors
/// A file cannot be removed.
pub fn forget(paths: &Paths, day: i64) -> Result<()> {
    for kind in ["", "p", "s"] {
        match fs::remove_file(dir(paths).join(format!("{day}{kind}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

/// One question of the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Question {
    /// All of these must be somewhere in the request, or in the named field.
    words: Vec<(String, String)>,
    /// The time from and to which it reaches, in seconds.
    from: i64,
    to: i64,
    /// Where the answer before stopped: the day, and its first request that
    /// was seen already.
    day: i64,
    at: usize,
}

/// `a%20b+c` as text.
#[must_use]
pub fn plain(text: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let hex = [bytes.next().unwrap_or(0), bytes.next().unwrap_or(0)];
                std::str::from_utf8(&hex)
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .unwrap_or(b' ')
            }
            b => b,
        });
    }
    String::from_utf8_lossy(&out).into_owned()
}

const FIELDS: [&str; 8] = [
    "service", "status", "ip", "path", "device", "program", "from", "answer",
];

impl Question {
    /// Reads what follows the `?`.
    #[must_use]
    pub fn parse(query: &str) -> Self {
        let mut this = Self {
            to: i64::MAX,
            day: i64::MAX,
            at: usize::MAX,
            ..Self::default()
        };
        for (key, value) in query.split('&').filter_map(|p| p.split_once('=')) {
            let value = plain(value);
            match key {
                "q" => {
                    this.words = value
                        .to_lowercase()
                        .split_whitespace()
                        .take(12)
                        .map(|word| match word.split_once(':') {
                            Some((field, rest)) if FIELDS.contains(&field) => {
                                (field.to_owned(), rest.to_owned())
                            }
                            _ => (String::new(), word.to_owned()),
                        })
                        .collect();
                }
                "from" => this.from = value.parse().unwrap_or(0),
                "to" => this.to = value.parse().unwrap_or(i64::MAX),
                "day" => this.day = value.parse().unwrap_or(i64::MAX),
                "at" => this.at = value.parse().unwrap_or(usize::MAX),
                _ => {}
            }
        }
        this
    }

    fn fits(&self, r: &Request, status: &str, whole: &str) -> bool {
        self.words.iter().all(|(field, word)| match &**field {
            "" => whole.contains(word),
            "status" => status.starts_with(word),
            "service" => r.stack.to_lowercase().contains(word),
            "ip" => r.ip.starts_with(word),
            "path" => r.line.to_lowercase().contains(word),
            "device" => r.who.to_lowercase().contains(word),
            "program" => r.program.to_lowercase().contains(word),
            "from" => r.source == *word,
            _ => r.verdict == *word,
        })
    }
}

/// Looks for the newest requests that fit. `next` in the answer is where to
/// go on, `null` at the end.
#[must_use]
pub fn look(dir: &Path, ask: &Question) -> Value {
    let begin = Instant::now();
    let mut days: Vec<(i64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let day = name.trim_end_matches(['s', 'p']).parse::<i64>().ok()?;
            Some((day, e.path()))
        })
        .filter(|(day, _)| *day <= ask.to.min(ask.day) && day + DAY > ask.from)
        .collect();
    days.sort_unstable_by_key(|(day, _)| std::cmp::Reverse(*day));
    let mut rows = Vec::new();
    for (day, file) in days {
        // At least one day per question, or it would never end.
        if begin.elapsed() >= TIME {
            return json!({"rows": rows, "next": [day, null]});
        }
        let list = fs::read(&file)
            .ok()
            .and_then(|data| pack::unpack_requests(&data).ok())
            .unwrap_or_default();
        let end = if day == ask.day { ask.at } else { usize::MAX };
        for (index, r) in list.iter().enumerate().take(end).rev() {
            if r.time > ask.to || r.time < ask.from {
                continue;
            }
            let status = r.status.to_string();
            let whole = [
                &*r.stack, &r.source, &r.who, &r.ip, &r.program, &r.verdict, &r.line, &status,
            ]
            .join(" ")
            .to_lowercase();
            if ask.fits(r, &status, &whole) {
                rows.push(json!([
                    r.time, r.source, r.who, r.ip, r.verdict, r.stack, r.line, r.status, r.ms,
                    r.program
                ]));
                if rows.len() == ROWS {
                    return json!({"rows": rows, "next": [day, index]});
                }
            }
        }
    }
    json!({"rows": rows, "next": null})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    fn request(time: i64, stack: &str, status: u16, ip: &str) -> Request {
        Request {
            time,
            stack: stack.to_owned(),
            source: "browser".to_owned(),
            ip: ip.to_owned(),
            program: "Firefox".to_owned(),
            verdict: if status < 400 { "ok" } else { "failed" }.to_owned(),
            line: "GET /Album/1".to_owned(),
            status,
            ..Request::default()
        }
    }

    fn env<'a>(b: &'a Bench, settings: &'a super::super::Settings, now: i64) -> Env<'a> {
        Env {
            paths: &b.paths,
            runner: b.runner.as_ref(),
            logger: &b.logger,
            history: None,
            settings,
            hostname: "",
            now,
            zone: Box::leak(Box::new(jiff::tz::TimeZone::UTC)),
            fetch: &|_, _| Ok(()),
        }
    }

    #[test]
    fn a_question_is_read_from_the_address() {
        let ask = Question::parse("q=status%3A50+Blog%20x%2By&from=5&day=86400&at=3");
        assert_eq!(
            ask.words,
            [("status", "50"), ("", "blog"), ("", "x+y")]
                .map(|(a, b)| (a.to_owned(), b.to_owned()))
        );
        assert_eq!(
            (ask.from, ask.to, ask.day, ask.at),
            (5, i64::MAX, 86_400, 3)
        );
        assert_eq!(plain("%zz%4"), "  ");
    }

    #[test]
    fn everything_ever_kept_is_found_the_newest_first_and_in_parts() {
        let b = Bench::new();
        fs::create_dir_all(b.paths.state_dir()).unwrap();
        let settings = super::super::Settings::default();
        let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
        let today = 1_798_023_600;
        let old = today - 200 * DAY;
        let mut all: Vec<Request> = (0..250)
            .map(|n| request(today - 250 + n, "photos", 200, "203.0.113.9"))
            .collect();
        all.push(request(old, "blog", 502, "203.0.113.77"));
        store.add(&all, "log", 1, 1).unwrap();
        // The old day moves into the packed form, its address is shortened.
        pack::tidy(&store, today).unwrap();
        pack::anonymize(&store, today).unwrap();
        export(&env(&b, &settings, today), &store).unwrap();
        let dir = dir(&b.paths);
        let find = |query: &str| look(&dir, &Question::parse(query));
        let found = find("q=status:502");
        assert_eq!(found["rows"].as_array().unwrap().len(), 1);
        assert_eq!(found["rows"][0][3], "203.0.113.0");
        assert_eq!(found["next"], Value::Null);
        assert_eq!(find("q=service:photos+status:5")["rows"], json!([]));
        assert_eq!(find("q=ALBUM+blog")["rows"].as_array().unwrap().len(), 1);
        // In parts of a hundred, none twice and none missing.
        let (mut seen, mut query) = (Vec::new(), "q=photos".to_owned());
        loop {
            let found = find(&query);
            seen.extend(
                found["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r[0].as_i64().unwrap()),
            );
            let Some(next) = found["next"].as_array() else {
                break;
            };
            query = format!("q=photos&day={}&at={}", next[0], next[1]);
        }
        assert_eq!(seen, (0..250).map(|n| today - 1 - n).collect::<Vec<_>>());
        assert_eq!(
            find(&format!("q=photos&to={}", today - 250))["rows"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn the_file_with_the_whole_addresses_goes_when_they_are_shortened() {
        let b = Bench::new();
        fs::create_dir_all(b.paths.state_dir()).unwrap();
        let settings = super::super::Settings::default();
        let store = Store::open(&b.paths.state_dir().join("web.db")).unwrap();
        let day = 20_000 * DAY;
        store
            .add(
                &[request(day + 5, "blog", 200, "203.0.113.77")],
                "log",
                1,
                1,
            )
            .unwrap();
        let names = || {
            let mut names: Vec<_> = fs::read_dir(dir(&b.paths))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().into_string().unwrap())
                // The files of the measurements have their own test.
                .filter(|n| !n.ends_with(['m', 'n']))
                .collect();
            names.sort();
            names
        };
        export(&env(&b, &settings, day + 60), &store).unwrap();
        assert_eq!(names(), [day.to_string()]);
        pack::tidy(&store, day + 12 * DAY).unwrap();
        export(&env(&b, &settings, day + 12 * DAY), &store).unwrap();
        assert_eq!(names(), [format!("{day}p")]);
        pack::anonymize(&store, day + 92 * DAY).unwrap();
        export(&env(&b, &settings, day + 92 * DAY), &store).unwrap();
        assert_eq!(names(), [format!("{day}s")]);
    }
}
