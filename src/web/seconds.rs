//! A value every few seconds for about a day (V-384), in a file on the disk:
//! what happened shortly before a crash is still there after it. The minutes
//! in `web.db` stay what counts for longer.

use super::sample;
use crate::error::Result;
use crate::paths::Paths;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

/// One line per so many seconds.
pub const EVERY: i64 = 5;
/// Seconds in one file; two files are kept.
const HALF: i64 = 43_200;
/// The columns behind the time.
const COLUMNS: [&str; 6] = [
    "cpu",
    "mem.used",
    "swap.used",
    "disk.read",
    "disk.write",
    "load",
];

#[must_use]
pub fn dir(paths: &Paths) -> PathBuf {
    paths.state_dir().join("seconds")
}

fn files(paths: &Paths) -> [PathBuf; 2] {
    let dir = dir(paths);
    [dir.join("earlier.csv"), dir.join("now.csv")]
}

/// Keeps the counters of the reading before.
#[derive(Default)]
pub struct Seconds {
    last: Option<(i64, BTreeMap<String, u64>)>,
    /// When the present file began.
    began: Option<i64>,
    /// The newest values for the stream: the time, then [`COLUMNS`].
    pub newest: Vec<Value>,
}

impl Seconds {
    /// Reads and appends one line, if it is time for one.
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn tick(&mut self, paths: &Paths, now: i64) -> Result<()> {
        if self
            .last
            .as_ref()
            .is_some_and(|(at, _)| (0..EVERY).contains(&(now - at)))
        {
            return Ok(());
        }
        let root = paths.root();
        let mut new = sample::counters(root);
        new.extend(sample::disks(root));
        let before = self.last.replace((now, new));
        let (Some((at, old)), Some((_, new))) = (before, self.last.as_ref()) else {
            return Ok(());
        };
        let Ok(passed) = u32::try_from(now - at) else {
            return Ok(());
        };
        let mut values: BTreeMap<String, f64> = sample::rates(&old, new, f64::from(passed))
            .into_iter()
            .chain(sample::memory(root))
            .collect();
        if let Some(load) = fs::read_to_string(root.join("proc/loadavg"))
            .ok()
            .and_then(|t| t.split_whitespace().next()?.parse().ok())
        {
            values.insert("load".to_owned(), load);
        }
        let mut line = now.to_string();
        self.newest = std::iter::once(json!(now))
            .chain(
                COLUMNS
                    .iter()
                    .map(|c| json!(values.get(*c).map(|v| (v * 10.0).round() / 10.0))),
            )
            .collect();
        for column in COLUMNS {
            line.push(',');
            if let Some(value) = values.get(column) {
                // Writing into a `String` cannot fail.
                let _ = write!(line, "{value:.1}");
            }
        }
        line.push('\n');
        self.append(paths, now, &line)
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

/// The last `count` steps of `step` seconds, in the shape of a range of
/// [`super::resources`].
#[must_use]
pub fn recent(paths: &Paths, now: i64, step: i64, count: usize) -> Value {
    let span = step * i64::try_from(count).unwrap_or(0);
    let start = now - now.rem_euclid(step) + step - span;
    let mut avg = vec![vec![(0.0, 0.0_f64); count]; COLUMNS.len()];
    let mut max = vec![vec![None::<f64>; count]; COLUMNS.len()];
    for file in files(paths) {
        let text = fs::read_to_string(file).unwrap_or_default();
        for line in text.lines() {
            let mut fields = line.split(',');
            let Some(at) = fields
                .next()
                .and_then(|t| t.parse::<i64>().ok())
                .and_then(|t| usize::try_from((t - start).div_euclid(step)).ok())
                .filter(|at| *at < count)
            else {
                continue;
            };
            for (column, field) in fields.take(COLUMNS.len()).enumerate() {
                if let Ok(value) = field.parse::<f64>() {
                    avg[column][at].0 += value;
                    avg[column][at].1 += 1.0;
                    max[column][at] = Some(max[column][at].map_or(value, |m| m.max(value)));
                }
            }
        }
    }
    let mut averages = Map::new();
    let mut highest = Map::new();
    for (column, name) in COLUMNS.iter().enumerate() {
        averages.insert(
            (*name).to_owned(),
            avg[column]
                .iter()
                .map(|(sum, n)| (*n > 0.0).then(|| (sum / n * 10.0).round() / 10.0))
                .map(|v| json!(v))
                .collect(),
        );
        highest.insert((*name).to_owned(), json!(max[column]));
    }
    json!({"start": start, "step": step, "avg": averages, "max": highest})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn lines_are_appended_every_few_seconds_and_read_back_in_steps() {
        let b = Bench::new();
        b.write("proc/meminfo", "MemTotal: 1000 kB\nMemAvailable: 400 kB\n");
        b.write("proc/loadavg", "1.5 1.0 0.5 1/1 1\n");
        b.write("proc/stat", "cpu 0 0 0 100 0 0 0 0\n");
        let mut seconds = Seconds::default();
        seconds.tick(&b.paths, 1000).unwrap();
        b.write("proc/stat", "cpu 50 0 0 150 0 0 0 0\n");
        seconds.tick(&b.paths, 1002).unwrap();
        seconds.tick(&b.paths, 1005).unwrap();
        let seen = recent(&b.paths, 1009, 10, 2);
        assert_eq!(seconds.newest[..2], [json!(1005), json!(50.0)]);
        assert_eq!(seen["start"], 990);
        assert_eq!(seen["avg"]["cpu"], json!([null, 50.0]));
        assert_eq!(seen["avg"]["load"], json!([null, 1.5]));
        assert_eq!(seen["max"]["mem.used"], json!([null, 614_400.0]));
        // After twelve hours a new file begins and the old one is kept.
        seconds.tick(&b.paths, 1005 + HALF).unwrap();
        assert!(files(&b.paths).iter().all(|f| f.exists()));
    }
}
