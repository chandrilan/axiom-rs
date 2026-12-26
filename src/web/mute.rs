//! Alerts muted from the cockpit (V-325). The service of the second lock has
//! no rights: it only leaves a wish in its runtime folder. `axiom web update`
//! does it within a minute, as root, notes it in the history and says so by
//! Matrix. Nothing else than these wishes is possible.

use crate::job::Env;
use crate::monitor::muted::Muted;
use crate::notify::Level;
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// So many wishes can wait.
pub const MOST: usize = 20;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Wish {
    /// `pause`, `release`, `accept`, `mute` or `unmute`.
    pub what: String,
    #[serde(default)]
    pub minutes: u64,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub by: String,
}

impl Wish {
    /// Whether it is one AXIOM knows, with everything it needs.
    #[must_use]
    pub fn valid(&self) -> bool {
        let key = !self.key.is_empty()
            && self.key.len() <= 200
            && !self.key.chars().any(char::is_control);
        match self.what.as_str() {
            "pause" => (1..=1440).contains(&self.minutes),
            "release" | "accept" => true,
            "mute" | "unmute" => key,
            _ => false,
        }
    }
}

fn dir(paths: &Paths) -> PathBuf {
    paths.root().join("run/axiom-gate/mute")
}

fn files(paths: &Paths) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir(paths))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

#[must_use]
pub fn pending(paths: &Paths) -> bool {
    !files(paths).is_empty()
}

fn perform(env: &Env<'_>, wish: &Wish) -> Result<String, String> {
    let said = |e: &crate::error::Error| e.message().to_owned();
    match wish.what.as_str() {
        "pause" => crate::monitor::hold(
            env.paths,
            &env.zone,
            env.now,
            Some(&wish.minutes.to_string()),
        )
        .map_err(|e| said(&e)),
        "release" => crate::monitor::state::release(env.paths).map_err(|e| said(&e)),
        "accept" => {
            let health = crate::health::Env {
                paths: env.paths,
                runner: env.runner,
                logger: env.logger,
                history: env.history,
                now: env.now,
                zone: env.zone.clone(),
            };
            crate::health::accept(&health, &mut Vec::new()).map_err(|e| e.to_string())?;
            crate::monitor::checks::accept_disk_values(env.paths);
            Ok("The disk error counters are accepted as they are now.".to_owned())
        }
        "mute" => match Muted::add(env.paths, &wish.key, env.now) {
            Ok(true) => Ok(format!(
                "No more reminders about {} until it changes or ends, at most 7 days.",
                wish.key
            )),
            Ok(false) => Err(format!("{} is not an open finding.", wish.key)),
            Err(e) => Err(said(&e)),
        },
        _ => Muted::remove(env.paths, &wish.key)
            .map(|()| format!("Reminders about {} come again.", wish.key))
            .map_err(|e| said(&e)),
    }
}

/// Does every waiting wish once.
pub fn apply(env: &Env<'_>) {
    for file in files(env.paths) {
        // Of the entry itself: a link is no wish.
        let small = fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= 1024);
        let wish = small
            .then(|| fs::read(&file).ok())
            .flatten()
            .and_then(|text| serde_json::from_slice::<Wish>(&text).ok())
            .filter(Wish::valid);
        // Gone before it is done: never twice.
        if fs::remove_file(&file).is_err() {
            env.logger
                .warn("A wish of the cockpit cannot be removed; it is not done.");
            continue;
        }
        let Some(wish) = wish else {
            continue;
        };
        match perform(env, &wish) {
            Ok(text) => {
                if let Some(history) = env.history {
                    history.record(
                        env.logger,
                        env.now,
                        "mute",
                        None,
                        &[
                            ("what", wish.what.as_str().into()),
                            ("key", wish.key.as_str().into()),
                            ("by", wish.by.as_str().into()),
                        ],
                    );
                }
                let text = format!("{text} (cockpit, {})", wish.by);
                env.logger.info(&text);
                env.notify
                    .notify(Level::Info, "AXIOM alerts changed", &text, None);
            }
            Err(reason) => env
                .logger
                .warn(&format!("The cockpit asked in vain: {reason}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::state::Evaluation;
    use crate::testing::Bench;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn wishes_are_done_once_and_told() {
        let b = Bench::new();
        b.write(
            "var/lib/axiom/monitor-state.tsv",
            &format!("disk:/\t3\t{NOW}\t{NOW}\t{NOW}\t{NOW}\tdisk 91 % full\n"),
        );
        b.write(
            "run/axiom-gate/mute/1",
            r#"{"what":"pause","minutes":60,"by":"op"}"#,
        );
        b.write(
            "run/axiom-gate/mute/2",
            r#"{"what":"mute","key":"disk:/","by":"op"}"#,
        );
        b.write(
            "run/axiom-gate/mute/3",
            r#"{"what":"pause","minutes":99999}"#,
        );
        b.write("run/axiom-gate/mute/4", "rm -rf /");
        let facts = crate::record::Facts::from_env(&b.paths);
        let env = Env {
            paths: &b.paths,
            runner: &b.runner,
            logger: &b.logger,
            notify: &b.notify,
            history: Some(&b.history),
            facts: &facts,
            now: NOW,
            zone: jiff::tz::TimeZone::UTC,
            nightly_run_id: None,
            aio: false,
        };
        assert!(pending(&b.paths));
        apply(&env);
        assert!(!pending(&b.paths));
        assert!(crate::monitor::on_hold(&b.paths, NOW + 3599));
        assert!(!crate::monitor::on_hold(&b.paths, NOW + 3601));
        assert_eq!(b.notify.sent().len(), 2);
        assert_eq!(Muted::load(&b.paths).keys().collect::<Vec<_>>(), ["disk:/"]);

        // Muted while only the number moves; told again when the words do.
        let check = |detail: &str| {
            b.write(
                "var/lib/axiom/monitor-state.tsv",
                &format!("disk:/\t4\t{NOW}\t{NOW}\t{NOW}\t{NOW}\t{detail}\n"),
            );
            let (store, _) =
                crate::monitor::state::Store::load(&b.paths.state_dir().join("monitor-state.tsv"));
            let mut found = Evaluation {
                remind: vec!["disk:/".to_owned()],
                ..Evaluation::default()
            };
            Muted::apply(&b.paths, &store, &mut found, NOW + 60);
            found.remind.len()
        };
        assert_eq!(check("disk 97 % full"), 0);
        assert_eq!(check("disk cannot be read"), 1);
        assert_eq!(Muted::load(&b.paths).keys().count(), 0);
    }
}
