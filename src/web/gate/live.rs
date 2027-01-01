//! What an unlocked browser gets beyond the files (V-343, V-354): new
//! requests and the work of AXIOM as a stream of events, what a job says
//! while it runs, the logs of a container and the search. Everything comes
//! from files that root wrote and that this service can only read; for the
//! logs it says which container it is (V-384), with an empty file.

use super::http::Ask;
use crate::web::search::{self, Question};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Where the unit shows the folders.
pub const PLACE: &str = "/run/axiom-web";
/// Streams at the same time.
const STREAMS: usize = 24;
const PAUSE: Duration = Duration::from_millis(300);
/// How often a stream of logs says that it is still looked at.
const RENEW: Duration = Duration::from_secs(5);
/// After this time without news something is sent, so that a browser that
/// went away is noticed.
const QUIET: Duration = Duration::from_secs(15);
/// How often a stream asks whether the browser is still unlocked.
const AGAIN: Duration = Duration::from_secs(20);
/// No stream is longer; the browser comes back by itself.
const LONGEST: Duration = Duration::from_hours(1);
/// So much of what was said before is sent to begin with.
const BEFORE: u64 = 128 * 1024;

pub struct Live {
    place: PathBuf,
    /// Where the wishes for logs go: the own runtime folder.
    wanted: Option<PathBuf>,
    streams: AtomicUsize,
    /// One question at a time: a search may use the processor, not all of it.
    looking: Mutex<()>,
}

/// A file that is replaced as a whole.
struct Whole {
    file: PathBuf,
    seen: Option<(u64, SystemTime)>,
}

impl Whole {
    fn new(file: PathBuf) -> Self {
        Self { file, seen: None }
    }

    /// Takes what is there as seen.
    fn skip(&mut self) {
        let _ = self.news();
    }

    /// Its text, if it is another one than at the last look.
    fn news(&mut self) -> Option<String> {
        let meta = fs::metadata(&self.file).ok()?;
        let now = (meta.ino(), meta.modified().ok()?);
        if self.seen == Some(now) {
            return None;
        }
        let text = fs::read_to_string(&self.file).ok()?;
        self.seen = Some(now);
        Some(text)
    }
}

/// Whether the feed wrote `file` just now.
fn fresh(file: &Path) -> bool {
    fs::metadata(file)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < Duration::from_secs(30)))
}

/// The lines after number `last`, as one list, and the newest number.
fn after(text: &str, last: Option<i64>) -> (i64, Vec<&str>) {
    let mut newest = last.unwrap_or(0);
    let mut lines = Vec::new();
    for line in text.lines() {
        let Some(number) = line
            .strip_prefix('[')
            .and_then(|l| l.split(',').next())
            .and_then(|n| n.parse::<i64>().ok())
        else {
            continue;
        };
        if last.is_some_and(|l| number > l) {
            lines.push(line);
        }
        newest = newest.max(number);
    }
    (newest, lines)
}

/// Follows a file that grows.
struct Growing {
    file: PathBuf,
    inode: u64,
    at: u64,
}

impl Growing {
    /// Whole new lines, and whether they are of another run.
    fn news(&mut self) -> Option<(bool, String)> {
        let mut open = File::open(&self.file).ok()?;
        let meta = open.metadata().ok()?;
        let anew = meta.ino() != self.inode || meta.len() < self.at;
        if anew {
            self.inode = meta.ino();
            self.at = meta.len().saturating_sub(BEFORE);
        }
        if meta.len() == self.at {
            return anew.then(|| (true, String::new()));
        }
        open.seek(SeekFrom::Start(self.at)).ok()?;
        let mut data = Vec::new();
        open.take(1 << 20).read_to_end(&mut data).ok()?;
        let end = data.iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
        data.truncate(end);
        let begin = if anew && self.at > 0 {
            data.iter().position(|b| *b == b'\n').map_or(0, |p| p + 1)
        } else {
            0
        };
        self.at += end as u64;
        let text = String::from_utf8_lossy(&data[begin..]).into_owned();
        (anew || !text.is_empty()).then_some((anew, text))
    }
}

fn event(out: &mut impl Write, kind: &str, id: Option<i64>, data: &str) -> std::io::Result<()> {
    if let Some(id) = id {
        writeln!(out, "id: {id}")?;
    }
    // JSON has no line breaks of its own.
    write!(out, "event: {kind}\ndata: {data}\n\n")?;
    out.flush()
}

impl Live {
    #[must_use]
    pub fn new(place: &Path) -> Self {
        Self {
            place: place.to_path_buf(),
            wanted: None,
            streams: AtomicUsize::new(0),
            looking: Mutex::new(()),
        }
    }

    /// Lets streams ask for the logs of containers.
    #[must_use]
    pub fn wanting(mut self, folder: Option<PathBuf>) -> Self {
        self.wanted = folder.map(|f| f.join("wanted"));
        self
    }

    /// Says that somebody looks at this container.
    fn want(&self, name: &str, since: &str) -> std::io::Result<()> {
        let Some(folder) = &self.wanted else {
            return Ok(());
        };
        fs::create_dir_all(folder)?;
        let mut file = File::create(folder.join(name))?;
        file.write_all(since.as_bytes())?;
        file.set_modified(SystemTime::now())
    }

    /// Whether the feed writes: only then the page asks for more.
    #[must_use]
    pub fn there(&self) -> bool {
        self.place.join("live/state").exists()
    }

    /// The values of seconds as JSON.
    pub fn seconds(&self) -> String {
        std::fs::read_to_string(self.place.join("live/seconds"))
            .unwrap_or_else(|_| "null".to_owned())
    }

    /// The answer to a search as JSON.
    pub fn search(&self, ask: &Ask) -> String {
        let _one = self.looking.lock();
        search::look(&self.place.join("search"), &Question::parse(&ask.query)).to_string()
    }

    /// A window of past measurements as JSON.
    pub fn past(&self, ask: &Ask) -> String {
        let _one = self.looking.lock();
        crate::web::resources::past(&self.place.join("search"), &ask.query).to_string()
    }

    /// The programs of `from` to `to`, as the feed looked at them.
    pub fn programs(&self, ask: &Ask) -> String {
        let time = |key: &str| ask.value(key).parse::<i64>().unwrap_or(0);
        crate::web::procs::looks(&self.place.join("live"), time("from"), time("to"))
    }

    /// Serves a stream until the browser goes away, is locked, or an hour
    /// has passed. `open` tells whether the browser is still unlocked.
    pub fn stream(&self, ask: &Ask, out: &mut impl Write, open: &dyn Fn() -> bool) {
        if self.streams.fetch_add(1, Ordering::SeqCst) < STREAMS {
            let _ = self.serve(ask, out, open);
        } else {
            let _ = super::http::Answer::empty(503).write(out);
        }
        self.streams.fetch_sub(1, Ordering::SeqCst);
    }

    fn serve(
        &self,
        ask: &Ask,
        out: &mut impl Write,
        open: &dyn Fn() -> bool,
    ) -> std::io::Result<()> {
        let job = ask.value("job");
        if !job.is_empty() && !crate::scripts::valid_name(&job) {
            return super::http::Answer::empty(400).write(out);
        }
        let logs = ask.value("logs");
        let logs: Vec<&str> = logs.split(',').filter(|n| !n.is_empty()).collect();
        if logs.len() > crate::web::logs::MOST || !logs.iter().all(|n| crate::web::logs::name_ok(n))
        {
            return super::http::Answer::empty(400).write(out);
        }
        out.write_all(
            b"HTTP/1.1 200 -\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nretry: 3000\n\n",
        )?;
        let mut requests = Whole::new(self.place.join("live/requests"));
        let mut state = Whole::new(self.place.join("live/state"));
        // V-643: the feed makes none while nobody looks; what lies there
        // from the last look is of no use.
        if !fresh(&state.file) {
            state.skip();
        }
        let mut said = Growing {
            file: self.place.join("output").join(&job),
            inode: 0,
            at: 0,
        };
        let mut log: Vec<(&str, Whole)> = logs
            .iter()
            .map(|n| (*n, Whole::new(self.place.join("live/logs").join(n))))
            .collect();
        let mut programs: Vec<(&str, Whole)> = logs
            .iter()
            .map(|n| (*n, Whole::new(self.place.join("live/procs").join(n))))
            .collect();
        let mut renewed = None::<Instant>;
        // After a break the browser names the last request it got.
        let mut last = ask.header("last-event-id").parse::<i64>().ok();
        // The live view begins with what is still kept (V-414).
        if ask.value("all") == "1" {
            last = last.or(Some(0));
        }
        let begin = Instant::now();
        let (mut spoke, mut checked) = (begin, begin);
        while begin.elapsed() < LONGEST {
            if checked.elapsed() >= AGAIN {
                if !open() {
                    return Ok(());
                }
                checked = Instant::now();
            }
            let before = spoke;
            if !logs.is_empty() {
                if renewed.is_none_or(|at| at.elapsed() >= RENEW) {
                    for name in &logs {
                        self.want(
                            name,
                            crate::web::logs::range(&ask.value("since")).unwrap_or(""),
                        )?;
                    }
                    renewed = Some(Instant::now());
                }
                for (kind, said) in of_containers(&mut log, &mut programs) {
                    event(out, kind, None, &said)?;
                    spoke = Instant::now();
                }
            } else if job.is_empty() {
                if let Some(text) = requests.news() {
                    let (newest, lines) = after(&text, last);
                    last = Some(newest);
                    if !lines.is_empty() {
                        event(
                            out,
                            "requests",
                            Some(newest),
                            &format!("[{}]", lines.join(",")),
                        )?;
                        spoke = Instant::now();
                    }
                }
                if let Some(text) = state.news() {
                    event(out, "state", None, text.trim())?;
                    spoke = Instant::now();
                }
            } else if let Some((anew, text)) = said.news() {
                event(
                    out,
                    if anew { "anew" } else { "more" },
                    None,
                    &serde_json::Value::from(text).to_string(),
                )?;
                spoke = Instant::now();
            }
            if spoke == before && spoke.elapsed() >= QUIET {
                out.write_all(b": still here\n\n")?;
                out.flush()?;
                spoke = Instant::now();
            }
            std::thread::sleep(PAUSE);
        }
        Ok(())
    }
}

/// What is new of the containers one looks at: the event and its data.
fn of_containers(
    log: &mut [(&str, Whole)],
    programs: &mut [(&str, Whole)],
) -> Vec<(&'static str, String)> {
    let mut news = Vec::new();
    for (name, file) in log {
        if let Some(text) = file.news() {
            news.push((
                "log",
                serde_json::json!({ "n": name, "t": text }).to_string(),
            ));
        }
    }
    for (name, file) in programs {
        if let Some(text) = file.news()
            && let Ok(found) = serde_json::from_str::<serde_json::Value>(&text)
        {
            news.push((
                "procs",
                serde_json::json!({ "n": name, "p": found }).to_string(),
            ));
        }
    }
    news
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A browser that goes away after some events.
    struct Browser {
        got: String,
        stay: usize,
    }

    impl Write for Browser {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.got.push_str(&String::from_utf8_lossy(data));
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.stay -= 1;
            if self.stay == 0 {
                return Err(std::io::Error::other("gone"));
            }
            Ok(())
        }
    }

    fn ask(target: &str, more: &str) -> Ask {
        Ask::parse(&format!("GET {target} HTTP/1.1\r\n{more}"), &[]).unwrap()
    }

    #[test]
    fn a_stream_goes_on_where_it_broke_off() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("live")).unwrap();
        fs::write(dir.path().join("live/requests"), "[5,1]\n[6,1]\n[7,1]\n").unwrap();
        fs::write(dir.path().join("live/state"), "{\"at\":1}").unwrap();
        let live = Live::new(dir.path());
        assert!(live.there());
        let got = |more: &str, stay| {
            let mut browser = Browser {
                got: String::new(),
                stay,
            };
            live.stream(&ask("/gate/live/stream", more), &mut browser, &|| true);
            browser.got
        };
        let text = got("last-event-id: 5\r\n", 2);
        assert!(
            text.contains("id: 7\nevent: requests\ndata: [[6,1],[7,1]]\n\n"),
            "{text}"
        );
        assert!(text.contains("event: state\ndata: {\"at\":1}\n\n"));
        // A page that just opened has the old ones already.
        assert!(!got("", 1).contains("event: requests"));
        assert_eq!(live.streams.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn what_a_job_says_is_followed_also_into_the_next_run() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("job");
        fs::write(&file, "one\ntwo\nhal").unwrap();
        let mut said = Growing {
            file: file.clone(),
            inode: 0,
            at: 0,
        };
        assert_eq!(said.news(), Some((true, "one\ntwo\n".to_owned())));
        assert_eq!(said.news(), None);
        fs::write(&file, "one\ntwo\nhalf\n").unwrap();
        assert_eq!(said.news(), Some((false, "half\n".to_owned())));
        fs::write(&file, "new\n").unwrap();
        assert_eq!(said.news(), Some((true, "new\n".to_owned())));
    }

    #[test]
    fn logs_are_asked_for_by_name_and_followed() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("live/logs")).unwrap();
        fs::write(dir.path().join("live/logs/app"), "one\ntwo").unwrap();
        let live = Live::new(dir.path()).wanting(Some(dir.path().join("own")));
        let mut browser = Browser {
            got: String::new(),
            stay: 1,
        };
        live.stream(
            &ask("/gate/live/stream?logs=app", ""),
            &mut browser,
            &|| true,
        );
        assert!(
            browser
                .got
                .contains("event: log\ndata: {\"n\":\"app\",\"t\":\"one\\ntwo\"}")
        );
        assert!(dir.path().join("own/wanted/app").exists());
        // Several containers in one stream, each with its name.
        fs::write(dir.path().join("live/logs/db"), "three").unwrap();
        let mut both = Browser {
            got: String::new(),
            stay: 2,
        };
        live.stream(
            &ask("/gate/live/stream?logs=app,db", ""),
            &mut both,
            &|| true,
        );
        assert!(both.got.contains("\"n\":\"app\"") && both.got.contains("\"n\":\"db\""));
        assert!(dir.path().join("own/wanted/db").exists());
        let mut out = Vec::new();
        live.stream(&ask("/gate/live/stream?logs=..%2Fx", ""), &mut out, &|| {
            true
        });
        assert!(out.starts_with(b"HTTP/1.1 400"));
    }

    #[test]
    fn the_live_view_begins_with_what_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("live")).unwrap();
        fs::write(dir.path().join("live/requests"), "[7,1]\n").unwrap();
        let live = Live::new(dir.path());
        let mut browser = Browser {
            got: String::new(),
            stay: 1,
        };
        live.stream(&ask("/gate/live/stream?all=1", ""), &mut browser, &|| true);
        assert!(browser.got.contains("event: requests\ndata: [[7,1]]"));
    }

    #[test]
    fn a_job_is_a_name_and_no_path() {
        let live = Live::new(Path::new("/nonexistent"));
        let mut out = Vec::new();
        live.stream(
            &ask("/gate/live/stream?job=..%2Fstate", ""),
            &mut out,
            &|| true,
        );
        assert!(out.starts_with(b"HTTP/1.1 400"));
        assert!(!live.there());
    }
}
