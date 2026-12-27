//! Monitor settings with their allowed ranges.

use crate::config::Config;

/// (key, default); the ranges stand in the schema (V-260).
const DEFAULTS: [(&str, u64); 12] = [
    ("MONITOR_THRESHOLD", 2),
    ("MONITOR_REMIND_HOURS", 24),
    ("MONITOR_MAINT_GRACE_MINUTES", 15),
    ("MISSED_RUN_HOURS", 26),
    ("OFFSITE_PULL_OVERDUE_SECONDS", 259_200),
    ("NIGHTLY_RUNTIME_WARN_FACTOR", 3),
    ("NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES", 120),
    ("LOAD_MINUTES", 30),
    ("CPU_BUSY_MINUTES", 60),
    ("TEMP_CPU_WARN", 85),
    ("TEMP_DISK_WARN", 60),
    ("MONITOR_STOPPED_MINUTES", 15),
];

/// A setting outside its allowed range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutOfRange {
    pub key: String,
    pub value: u64,
    pub min: u64,
    pub max: u64,
    pub default: u64,
}

/// Effective settings (defaults where unset or out of range).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Consecutive failures before an alert.
    pub threshold: u32,
    /// Hours between reminders of problems that endanger data; 0 = none.
    pub remind_hours: u64,
    /// The same for all other problems. 0 where a nightly report lists them;
    /// a machine without one is reminded weekly (V-227).
    pub rest_remind_hours: u64,
    /// Minutes of silence after maintenance ended.
    pub maint_grace_minutes: u64,
    /// Hours without a successful nightly run before an alert.
    pub missed_run_hours: u64,
    /// Seconds without an offsite pull before an alert.
    pub offsite_pull_overdue: u64,
    /// Factor of the usual nightly run time that counts as too long.
    pub runtime_factor: u64,
    /// Margin (minutes) for the same limit.
    pub runtime_margin_minutes: u64,
    /// Minutes the load must stay over the limit before an alert (V-107).
    pub load_minutes: u64,
    /// Minutes the processor must stay above 90 % before an alert; 0 = off.
    pub cpu_busy_minutes: u64,
    /// Degrees Celsius of the processor that warn; 0 = off (V-423).
    pub temp_cpu_warn: u64,
    /// The same for the warmest disk.
    pub temp_disk_warn: u64,
    /// Minutes a service may stand during maintenance; 0 = off (V-469).
    pub stopped_minutes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            threshold: 2,
            remind_hours: 24,
            rest_remind_hours: 0,
            maint_grace_minutes: 15,
            missed_run_hours: 26,
            offsite_pull_overdue: 259_200,
            runtime_factor: 3,
            runtime_margin_minutes: 120,
            load_minutes: 30,
            cpu_busy_minutes: 60,
            temp_cpu_warn: 85,
            temp_disk_warn: 60,
            stopped_minutes: 15,
        }
    }
}

impl Settings {
    /// Reads the settings; the second value lists the out-of-range ones.
    #[must_use]
    pub fn from_config(config: &Config) -> (Self, Vec<OutOfRange>) {
        let mut bad = Vec::new();
        let mut value = |key: &str| {
            let Some((_, default)) = DEFAULTS.iter().find(|r| r.0 == key).copied() else {
                return 0;
            };
            let (min, max) = crate::config::range(key);
            match config.integer(key) {
                Some(v) if (min..=max).contains(&v) => v,
                Some(v) => {
                    bad.push(OutOfRange {
                        key: key.to_owned(),
                        value: v,
                        min,
                        max,
                        default,
                    });
                    default
                }
                None => default,
            }
        };
        let mut settings = Self {
            threshold: u32::try_from(value("MONITOR_THRESHOLD")).unwrap_or(2),
            remind_hours: value("MONITOR_REMIND_HOURS"),
            rest_remind_hours: 0,
            maint_grace_minutes: value("MONITOR_MAINT_GRACE_MINUTES"),
            missed_run_hours: value("MISSED_RUN_HOURS"),
            offsite_pull_overdue: value("OFFSITE_PULL_OVERDUE_SECONDS"),
            runtime_factor: 3,
            runtime_margin_minutes: 120,
            load_minutes: value("LOAD_MINUTES"),
            cpu_busy_minutes: value("CPU_BUSY_MINUTES"),
            temp_cpu_warn: value("TEMP_CPU_WARN"),
            temp_disk_warn: value("TEMP_DISK_WARN"),
            stopped_minutes: value("MONITOR_STOPPED_MINUTES"),
        };
        settings.runtime_factor = value("NIGHTLY_RUNTIME_WARN_FACTOR");
        settings.runtime_margin_minutes = value("NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES");
        (settings, bad)
    }

    /// The warning for an out-of-range value, as the monitor logs it.
    #[must_use]
    pub fn warning(bad: &OutOfRange) -> String {
        let OutOfRange {
            key,
            value,
            min,
            max,
            default,
        } = bad;
        format!("{key}={value} is outside {min}..{max}; the default {default} is used.")
    }
}
