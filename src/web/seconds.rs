//! A value every few seconds for about a day (V-384), in a file on the disk:
//! what happened shortly before a crash is still there after it. The minutes
//! in `web.db` stay what counts for longer.

use super::sample;
use crate::error::Result;
use crate::paths::Paths;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// One line in the files per so many seconds; an open page gets them more
/// often (V-574).
pub const EVERY: i64 = 10;
/// Seconds in one file; two files are kept.
const HALF: i64 = 43_200;
/// Lines the page shows: the last hour.
const SHOWN: usize = 360;
/// How often the hour is written for the page, in seconds.
const HOUR_EVERY: i64 = 10;
/// So long the values of the stream are kept in memory, for a page that is
/// loaded again (V-575).
const RECENT: i64 = 600;
/// The columns behind the time. New ones only at the end: the first six are
/// all that older lines have.
const COLUMNS: [&str; 17] = [
    "cpu",
    "mem.used",
    "swap.used",
    "disk.read",
    "disk.write",
    "load",
    "net.in",
    "net.out",
    "psi.cpu",
    "psi.mem",
    "psi.io",
    "iowait",
    "mem.cache",
    // V-728: from the counting service.
    "net.internet.in",
    "net.internet.out",
    "net.home.in",
    "net.home.out",
];
/// What follows for every container as `name=a;b;…`.
const PER_CONTAINER: [&str; 8] = ["cpu", "mem", "swap", "io", "net", "psi", "rx", "tx"];

#[must_use]
pub fn dir(paths: &Paths) -> PathBuf {
    paths.state_dir().join("seconds")
}

fn files(paths: &Paths) -> [PathBuf; 2] {
    let dir = dir(paths);
    [dir.join("earlier.csv"), dir.join("now.csv")]
}

/// The newest lines of the two files.
fn tail(paths: &Paths) -> VecDeque<String> {
    let mut lines = VecDeque::new();
    for file in files(paths) {
        for line in fs::read_to_string(file).unwrap_or_default().lines() {
            if lines.len() >= SHOWN {
                lines.pop_front();
            }
            lines.push_back(line.to_owned());
        }
    }
    lines
}

/// The counters of one reading and its time.
type Reading = (i64, BTreeMap<String, u64>);

/// What the counting service read last: the time in milliseconds and the
/// counters of the table.
type Counted = (i64, BTreeMap<String, u64>);

/// What it left, unless it has stopped writing.
fn counted(paths: &Paths, now: i64) -> Option<Counted> {
    let text = fs::read_to_string(super::count::file(paths)).ok()?;
    let found: Counted = serde_json::from_str(&text).ok()?;
    (-5..=30).contains(&(now - found.0 / 1000)).then_some(found)
}

/// Bytes a second between two of its readings.
fn between((from, old): &Counted, (to, new): &Counted) -> Option<Vec<(String, f64)>> {
    let passed = u32::try_from(to - from).ok().filter(|ms| *ms > 0)?;
    let rate = |(key, now): (&String, &u64)| {
        let more = u32::try_from(now.checked_sub(*old.get(key)?)?).map_or_else(
            #[allow(clippy::cast_precision_loss)] // shown with three digits
            |_| now.saturating_sub(old[key]) as f64,
            f64::from,
        );
        Some((key.clone(), more * 1000.0 / f64::from(passed)))
    };
    Some(new.iter().filter_map(rate).collect())
}

/// Keeps the counters of the readings before.
#[derive(Default)]
pub struct Seconds {
    last: Option<Reading>,
    /// The newest reading of the counting service, the rates up to it and the
    /// reading at the last line in the files.
    counted: Option<Counted>,
    rates: Vec<(String, f64)>,
    counted_written: Option<Counted>,
    /// The reading of the last line in the files.
    written: Option<Reading>,
    groups: sample::Groups,
    /// When the present file began.
    began: Option<i64>,
    /// The lines of the last hour, read from the files at the start.
    hour: Option<VecDeque<String>>,
    /// When the hour was last handed out.
    handed: Option<i64>,
    /// The time and the text of the values of the stream, newest last.
    recent: VecDeque<(i64, String)>,
    /// The newest values for the stream: the time, [`COLUMNS`], and an object
    /// with [`PER_CONTAINER`] of every container.
    pub newest: Vec<Value>,
}

impl Seconds {
    /// Reads the values, if it is time for it: every `pace` seconds for the
    /// page, and every [`EVERY`] seconds a line for the files, which is the
    /// average since the line before. `containers`: name → first process, and
    /// whether it is on the network of the host.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn tick(
        &mut self,
        paths: &Paths,
        now: i64,
        pace: i64,
        containers: &BTreeMap<String, (u32, bool)>,
    ) -> Result<()> {
        let early = |from: &Option<Reading>, pace: i64| {
            from.as_ref()
                .is_some_and(|(at, _)| (0..pace).contains(&(now - at)))
        };
        // Each step of the files gets one line, however the pace falls.
        let due = self
            .written
            .as_ref()
            .is_none_or(|(at, _)| at.div_euclid(EVERY) != now.div_euclid(EVERY));
        if !due && early(&self.last, pace) {
            return Ok(());
        }
        let root = paths.root();
        let mut new = sample::counters(root);
        new.extend(sample::disks(root));
        let running = containers
            .iter()
            .map(|(n, (pid, host))| (n.as_str(), *pid, *host));
        let mut held = sample::containers(root, running, &mut new, &mut self.groups);
        held.extend(sample::units(root, &mut new));
        held.extend(sample::memory(root));
        let new = (now, new);
        match counted(paths, now) {
            // Until its next reading the last rates hold.
            Some(found) if self.counted.as_ref() != Some(&found) => {
                self.rates = self
                    .counted
                    .as_ref()
                    .and_then(|old| between(old, &found))
                    .unwrap_or_default();
                self.counted = Some(found);
            }
            Some(_) => {}
            None => {
                self.counted = None;
                self.rates.clear();
            }
        }
        let fine: Vec<(String, f64)> = held.iter().chain(&self.rates).cloned().collect();
        if let Some((_, newest)) = self
            .last
            .as_ref()
            .and_then(|old| row(old, &new, &fine, containers))
        {
            self.recent
                .push_back((now, Value::from(newest.clone()).to_string()));
            self.recent
                .retain(|(at, _)| (0..=RECENT).contains(&(now - at)));
            self.newest = newest;
        }
        let mut kept = Ok(());
        if due {
            // A line is the average since the line before.
            let since = self.counted_written.as_ref().zip(self.counted.as_ref());
            let whole = since
                .and_then(|(old, new)| between(old, new))
                .unwrap_or_else(|| self.rates.clone());
            let held: Vec<(String, f64)> = held.iter().cloned().chain(whole).collect();
            self.counted_written.clone_from(&self.counted);
            if let Some((mut line, _)) = self
                .written
                .as_ref()
                .and_then(|old| row(old, &new, &held, containers))
            {
                let hour = self.hour.get_or_insert_with(|| tail(paths));
                if hour.len() >= SHOWN {
                    hour.pop_front();
                }
                hour.push_back(line.clone());
                line.push('\n');
                kept = self.append(paths, now, &line);
            }
            self.written = Some(new.clone());
        }
        self.last = Some(new);
        kept
    }

    /// The last hour for the page, and under `recent` the values of the
    /// stream of the last minutes, as fine as they were read.
    pub fn due(&mut self, now: i64) -> Option<String> {
        let hour = self.hour.as_ref()?;
        if self
            .handed
            .is_some_and(|at| (0..HOUR_EVERY).contains(&(now - at)))
        {
            return None;
        }
        self.handed = Some(now);
        let lines = hour.iter().map(String::as_str);
        let mut text = steps(lines, now, EVERY, SHOWN).to_string();
        // The object is opened again for what already is text.
        text.pop();
        text.push_str(",\"recent\":[");
        for (i, (_, row)) in self.recent.iter().enumerate() {
            if i > 0 {
                text.push(',');
            }
            text.push_str(row);
        }
        text.push_str("]}");
        Some(text)
    }

    fn append(&mut self, paths: &Paths, now: i64, line: &str) -> Result<()> {
        let [earlier, present] = files(paths);
        fs::create_dir_all(dir(paths))?;
        let began = *self.began.get_or_insert_with(|| {
            fs::read_to_string(&present)
                .ok()
                .and_then(|t| t.split(',').next()?.parse().ok())
                .unwrap_or(now)
        });
        if now - began >= HALF {
            fs::rename(&present, &earlier)?;
            self.began = Some(now);
        }
        fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(present)?
            .write_all(line.as_bytes())?;
        Ok(())
    }
}

/// What happened between two readings, as a line of the files and as the
/// values for the stream.
fn row(
    (at, old): &Reading,
    (now, new): &Reading,
    held: &[(String, f64)],
    containers: &BTreeMap<String, (u32, bool)>,
) -> Option<(String, Vec<Value>)> {
    let passed = u32::try_from(now - at).ok().filter(|p| *p > 0)?;
    let values: BTreeMap<String, f64> = sample::rates(old, new, f64::from(passed))
        .into_iter()
        .chain(held.iter().cloned())
        .collect();
    let tenth = |v: f64| (v * 10.0).round() / 10.0;
    let mut line = now.to_string();
    let mut newest = vec![json!(now)];
    for column in COLUMNS {
        line.push(',');
        let value = values.get(column).copied();
        if let Some(value) = value {
            // Writing into a `String` cannot fail.
            let _ = write!(line, "{value:.1}");
        }
        newest.push(json!(value.map(tenth)));
    }
    let mut each = Map::new();
    for name in containers.keys() {
        let of: Vec<Option<f64>> = PER_CONTAINER
            .iter()
            .map(|kind| values.get(&format!("c.{kind}:{name}")).copied().map(tenth))
            .collect();
        if of.iter().all(Option::is_none) {
            continue;
        }
        let _ = write!(line, ",{name}=");
        for (at, value) in of.iter().enumerate() {
            if at > 0 {
                line.push(';');
            }
            if let Some(value) = value {
                let _ = write!(line, "{value}");
            }
        }
        each.insert(name.clone(), json!(of));
    }
    // The services of the host follow as `@name=cpu;mem`.
    let units: BTreeSet<&str> = values
        .keys()
        .filter(|k| k.starts_with("u."))
        .filter_map(|k| Some(k.split_once(':')?.1))
        .collect();
    for name in units {
        let value = |kind: &str| values.get(&format!("u.{kind}:{name}")).copied();
        let of = PER_CONTAINER[..6]
            .iter()
            .map(|k| value(k))
            .collect::<Vec<_>>();
        // A service that only holds a little memory is not worth a line.
        let small = value("mem").is_none_or(|m| m < sample::UNIT_LEAST.1);
        if small && of.iter().enumerate().all(|(i, v)| i == 1 || v.is_none()) {
            continue;
        }
        let of: Vec<_> = of.into_iter().map(|v| v.map(tenth)).collect();
        let text: Vec<_> = of
            .iter()
            .map(|v| v.map_or(String::new(), |v| v.to_string()))
            .collect();
        let _ = write!(line, ",@{name}={}", text.join(";"));
        each.insert(format!("@{name}"), json!(of));
    }
    newest.push(Value::Object(each));
    Some((line, newest))
}

/// The last `count` steps of `step` seconds, in the shape of a range of
/// [`super::resources`].
#[must_use]
pub fn recent(paths: &Paths, now: i64, step: i64, count: usize) -> Value {
    let text: Vec<String> = files(paths)
        .iter()
        .map(|file| fs::read_to_string(file).unwrap_or_default())
        .collect();
    steps(text.iter().flat_map(|t| t.lines()), now, step, count)
}

/// Sum and number of the values of each step, and the highest.
#[derive(Clone)]
struct Line {
    of: Vec<(f64, f64)>,
    max: Vec<Option<f64>>,
}

impl Line {
    fn new(count: usize) -> Self {
        Self {
            of: vec![(0.0, 0.0); count],
            max: vec![None; count],
        }
    }

    fn add(&mut self, at: usize, field: &str) {
        if let Ok(value) = field.parse::<f64>() {
            self.of[at].0 += value;
            self.of[at].1 += 1.0;
            self.max[at] = Some(self.max[at].map_or(value, |m| m.max(value)));
        }
    }

    fn average(&self) -> Value {
        self.of
            .iter()
            .map(|(sum, n)| json!((*n > 0.0).then(|| (sum / n * 10.0).round() / 10.0)))
            .collect()
    }
}

/// The server has average and highest value, a container only the average.
fn steps<'a>(lines: impl Iterator<Item = &'a str>, now: i64, step: i64, count: usize) -> Value {
    let span = step * i64::try_from(count).unwrap_or(0);
    let start = now - now.rem_euclid(step) + step - span;
    let mut server = vec![Line::new(count); COLUMNS.len()];
    let mut containers: BTreeMap<String, Line> = BTreeMap::new();
    // How many samples each step has.
    let mut samples = vec![0.0_f64; count];
    for line in lines {
        let mut fields = line.split(',');
        let Some(at) = fields
            .next()
            .and_then(|t| t.parse::<i64>().ok())
            .and_then(|t| usize::try_from((t - start).div_euclid(step)).ok())
            .filter(|at| *at < count)
        else {
            continue;
        };
        samples[at] += 1.0;
        for (column, field) in fields.enumerate() {
            if let Some((name, values)) = field.split_once('=') {
                let (prefix, name, kinds): (_, _, &[&str]) = match name.strip_prefix('@') {
                    Some(unit) => ("u", unit, &PER_CONTAINER[..6]),
                    None => ("c", name, &PER_CONTAINER),
                };
                for (kind, value) in kinds.iter().zip(values.split(';')) {
                    if !value.is_empty() {
                        containers
                            .entry(format!("{prefix}.{kind}:{name}"))
                            .or_insert_with(|| Line::new(count))
                            .add(at, value);
                    }
                }
            } else if let Some(of) = server.get_mut(column) {
                of.add(at, field);
            }
        }
    }
    // A service that is started anew each time, or a container of a job, is
    // only there while it works: what it takes counts over every sample of
    // the step, not only over those, or a job of seconds would look as busy
    // as one that never ends.
    for line in containers.values_mut() {
        for (of, taken) in line.of.iter_mut().zip(&samples) {
            of.1 = *taken;
        }
    }
    let mut averages = Map::new();
    let mut highest = Map::new();
    for (name, line) in COLUMNS.iter().zip(&server) {
        averages.insert((*name).to_owned(), line.average());
        highest.insert((*name).to_owned(), json!(line.max));
    }
    for (name, line) in &containers {
        averages.insert(name.clone(), line.average());
    }
    json!({"start": start, "step": step, "avg": averages, "max": highest})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    /// V-728: what the counting service read becomes rates, which hold until
    /// its next reading; a service that stopped writing gives none.
    #[test]
    fn the_counted_places_are_in_the_values_of_seconds() {
        let b = Bench::new();
        let left = |at: i64, bytes: u64| {
            b.write(
                "run/axiom/count/counters",
                &json!([at, {"net.internet.in": bytes}]).to_string(),
            );
        };
        let mut seconds = Seconds::default();
        let none = BTreeMap::new();
        left(1_000_000, 100);
        seconds.tick(&b.paths, 1000, 1, &none).unwrap();
        left(1_002_000, 4100);
        seconds.tick(&b.paths, 1002, 1, &none).unwrap();
        seconds.tick(&b.paths, 1003, 1, &none).unwrap();
        // Column 14 of the row: behind the time and thirteen others.
        assert_eq!(seconds.newest[14], json!(2000.0));
        seconds.tick(&b.paths, 1100, 1, &none).unwrap();
        assert_eq!(seconds.newest[14], Value::Null);
    }

    #[test]
    fn lines_are_appended_every_few_seconds_and_read_back_in_steps() {
        let b = Bench::new();
        b.write("proc/meminfo", "MemTotal: 1000 kB\nMemAvailable: 400 kB\n");
        b.write("proc/loadavg", "1.5 1.0 0.5 1/1 1\n");
        b.write("proc/stat", "cpu 0 0 0 100 0 0 0 0\n");
        b.write("proc/7/cgroup", "0::/app\n");
        b.write("sys/fs/cgroup/app/memory.current", "2048\n");
        let running = BTreeMap::from([("app".to_owned(), (7, true))]);
        let mut seconds = Seconds::default();
        seconds.tick(&b.paths, 1000, 10, &running).unwrap();
        b.write("proc/stat", "cpu 50 0 0 150 0 0 0 0\n");
        // The page gets a value after three seconds, the file only one per step.
        seconds.tick(&b.paths, 1002, 3, &running).unwrap();
        assert!(seconds.newest.is_empty());
        seconds.tick(&b.paths, 1003, 3, &running).unwrap();
        assert_eq!(seconds.newest[..2], [json!(1003), json!(50.0)]);
        assert!(
            recent(&b.paths, 1009, 10, 2)["avg"]
                .get("c.mem:app")
                .is_none()
        );
        seconds.tick(&b.paths, 1010, 10, &running).unwrap();
        let seen = recent(&b.paths, 1019, 10, 2);
        assert_eq!(seen["start"], 1000);
        assert_eq!(seen["avg"]["cpu"], json!([null, 50.0]));
        assert_eq!(seen["avg"]["load"], json!([null, 1.5]));
        assert_eq!(seen["max"]["mem.used"], json!([null, 614_400.0]));
        assert_eq!(seen["avg"]["c.mem:app"], json!([null, 2048.0]));
        assert_eq!(seen["max"]["c.mem:app"], Value::Null);
        assert_eq!(seconds.newest[18]["app"][1], json!(2048.0));
        let hour: Value = serde_json::from_str(&seconds.due(1019).unwrap()).unwrap();
        assert_eq!(hour["avg"]["c.mem:app"][359], 2048.0);
        assert_eq!(hour["recent"][0][0], 1003);
        assert_eq!(hour["recent"][1][0], 1010);
        assert!(seconds.due(1020).is_none());
        let host = steps(
            ["1001,1,,,,,,,,,,,@docker=2.5;100"].into_iter(),
            1009,
            10,
            1,
        );
        assert_eq!(host["avg"]["u.cpu:docker"], json!([2.5]));
        assert_eq!(host["avg"]["u.mem:docker"], json!([100.0]));
        // There in one of four samples: a quarter of what it took meanwhile.
        let brief = steps(
            [
                "1000,1",
                "1002,1,,,,,,,,,,,@tick=40;100",
                "1004,1",
                "1006,1",
            ]
            .into_iter(),
            1009,
            10,
            1,
        );
        assert_eq!(brief["avg"]["u.cpu:tick"], json!([10.0]));
        // Lines of older versions have six columns and no containers.
        let old = steps(["1001,1,2,3,4,5,6"].into_iter(), 1009, 10, 1);
        assert_eq!(old["avg"]["load"], json!([6.0]));
        assert_eq!(old["avg"]["net.in"], json!([null]));
        // After twelve hours a new file begins and the old one is kept.
        seconds.tick(&b.paths, 1020 + HALF, 10, &running).unwrap();
        assert!(files(&b.paths).iter().all(|f| f.exists()));
    }
}
