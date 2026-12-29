//! `tick-status`: what the last tick says about itself, in the run directory.

use crate::kv;
use crate::paths::Paths;
use std::path::PathBuf;

/// The content of the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub last_tick: Option<i64>,
    /// `ok`, `failed`, `overrun`, …; empty before the first tick.
    pub state: String,
    pub mode: String,
    /// Ticks since the boot that found another one still running.
    pub busy_ticks: usize,
    pub duration_ms: u64,
    pub last_overrun: Option<i64>,
    /// When the slow ticks of the last hour were.
    pub slow: Vec<i64>,
    /// What the last overrun was.
    pub overrun: String,
}

impl Status {
    #[must_use]
    pub fn file(paths: &Paths) -> PathBuf {
        paths.run_dir().join("tick-status")
    }

    /// The status of the last tick; `None` if there is no readable file.
    #[must_use]
    pub fn read(paths: &Paths) -> Option<Self> {
        kv::read(&Self::file(paths)).map(|text| Self::parse(&text))
    }

    fn parse(text: &str) -> Self {
        let value = |key: &str| kv::field(text, key).unwrap_or_default().to_owned();
        Self {
            last_tick: kv::number(text, "last_tick"),
            state: value("state"),
            mode: value("mode"),
            busy_ticks: value("busy_ticks").parse().unwrap_or(0),
            duration_ms: value("duration_ms").parse().unwrap_or(0),
            last_overrun: kv::number(text, "last_overrun"),
            slow: value("slow").split(',').filter_map(kv::digits).collect(),
            overrun: value("overrun"),
        }
    }

    /// The text of the file.
    #[must_use]
    pub fn render(&self) -> String {
        let number = |n: Option<i64>| n.map_or_else(String::new, |n| n.to_string());
        let slow: Vec<String> = self.slow.iter().map(i64::to_string).collect();
        format!(
            "format=1\nlast_tick={}\nstate={}\nmode={}\nbusy_ticks={}\nduration_ms={}\nlast_overrun={}\nslow={}\noverrun={}\n",
            number(self.last_tick),
            self.state,
            self.mode,
            self.busy_ticks,
            self.duration_ms,
            number(self.last_overrun),
            slow.join(","),
            self.overrun
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_survives_writing_and_reading() {
        let status = Status {
            last_tick: Some(100),
            state: "overrun".to_owned(),
            mode: "run".to_owned(),
            busy_ticks: 2,
            duration_ms: 3,
            last_overrun: Some(90),
            slow: vec![80, 90],
            overrun: "a tick took 61 s".to_owned(),
        };
        assert_eq!(Status::parse(&status.render()), status);
        assert_eq!(Status::parse(""), Status::default());
    }
}
