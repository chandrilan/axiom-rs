//! What the cockpit asks for (V-325). The service of the second lock has no
//! rights: it only leaves a wish in its runtime folder. `axiom web update`
//! does it within a minute, as root, notes it in the history and says so by
//! Matrix. Only the wishes named here are possible: muting alerts, and
//! starting one of AXIOM's own commands in a unit of its own.

use crate::exec::Command;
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
    /// `pause`, `release`, `accept`, `mute`, `unmute`, `dismiss`, `start`, `stop`,
    /// `restart`, `job`, `backup` or `reboot`.
    pub what: String,
    #[serde(default)]
    pub minutes: u64,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub by: String,
}

/// The name of a stack or a job: nothing that could be read as an option or a
/// path.
fn name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && !text.starts_with(['-', '.'])
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// The pages one of which can be the start page.
const PAGES: [&str; 8] = [
    "live",
    "resources",
    "services",
    "traffic",
    "storage",
    "backup",
    "security",
    "system",
];

/// Where the start page chosen for all browsers is kept.
fn start_file(paths: &Paths) -> PathBuf {
    paths.state_dir().join("web-start")
}

#[must_use]
pub fn start_page(paths: &Paths) -> Option<String> {
    let text = fs::read_to_string(start_file(paths)).ok()?;
    let page = text.trim();
    PAGES.contains(&page).then(|| page.to_owned())
}

/// `HH:MM`.
fn time(text: &str) -> Option<jiff::civil::Time> {
    (text.len() == 5)
        .then(|| jiff::civil::Time::strptime("%H:%M", text).ok())
        .flatten()
}

impl Wish {
    /// Whether it runs something, not only quiets alerts: then the browser
    /// has to have unlocked within the last hour.
    #[must_use]
    pub fn acts(&self) -> bool {
        !matches!(
            self.what.as_str(),
            "pause" | "release" | "accept" | "mute" | "unmute" | "dismiss" | "startpage"
        )
    }

    /// Whether it is one AXIOM knows, with everything it needs.
    #[must_use]
    pub fn valid(&self) -> bool {
        let key = !self.key.is_empty()
            && self.key.len() <= 200
            && !self.key.chars().any(char::is_control);
        match self.what.as_str() {
            "pause" => (1..=1440).contains(&self.minutes),
            "release" | "accept" | "backup" => true,
            "mute" | "unmute" | "dismiss" => key,
            "start" | "stop" | "restart" => {
                name(&self.key) && !["aio", "services", "all"].contains(&self.key.as_str())
            }
            "job" => name(&self.key),
            "startpage" => PAGES.contains(&self.key.as_str()),
            "reboot" => self.key.is_empty() || self.key == "off" || time(&self.key).is_some(),
            _ => false,
        }
    }
}

fn dir(paths: &Paths) -> PathBuf {
    paths.root().join("run/axiom-gate/wish")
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
        "dismiss" => match Muted::dismiss(env.paths, &wish.key) {
            Ok(true) => Ok(format!(
                "{} is off the list until it says something new.",
                wish.key
            )),
            Ok(false) => Err(format!("{} is not an open finding.", wish.key)),
            Err(e) => Err(said(&e)),
        },
        "mute" => match Muted::add(env.paths, &wish.key, env.now) {
            Ok(true) => Ok(format!(
                "No more reminders about {} until it changes or ends, at most 7 days.",
                wish.key
            )),
            Ok(false) => Err(format!("{} is not an open finding.", wish.key)),
            Err(e) => Err(said(&e)),
        },
        "unmute" => Muted::remove(env.paths, &wish.key)
            .map(|()| format!("Reminders about {} come again.", wish.key))
            .map_err(|e| said(&e)),
        _ => start(env, wish),
    }
}

const AXIOM: &str = "/usr/local/bin/axiom";
/// The unit of a planned restart.
const REBOOT: &str = "axiom-cockpit-reboot";

/// Starts the command of an action in a unit of its own: it takes minutes and
/// the page is made every minute. Its own locks and messages apply.
fn start(env: &Env<'_>, wish: &Wish) -> Result<String, String> {
    let key = wish.key.as_str();
    let run = |program: &str, args: &[&str]| -> Result<(), String> {
        let command = Command::new(program, args, std::time::Duration::from_secs(30));
        let out = env.runner.run(&command).map_err(|e| e.to_string())?;
        if out.success() {
            Ok(())
        } else {
            Err(format!("{program}: {}", out.combined().trim()))
        }
    };
    if wish.what == "reboot" && key == "off" {
        run("systemctl", &["stop", &format!("{REBOOT}.timer")])?;
        return Ok("The planned restart is cancelled.".to_owned());
    }
    let words: Vec<&str> = match wish.what.as_str() {
        "job" => vec!["schedule", "run", key],
        "backup" => vec!["backup", "run"],
        // Restarts also when nothing asks for it; what forbids it still does.
        "reboot" => vec!["reboot", "run", "--test"],
        verb => vec![verb, key],
    };
    let mut args = vec!["--quiet".to_owned()];
    let (said, unit) = if let Some(at) = time(key).filter(|_| wish.what == "reboot") {
        let now = jiff::Timestamp::from_second(env.now)
            .map_err(|e| e.to_string())?
            .to_zoned_datetime(env.zone.clone());
        let mut day = now.date();
        if at <= now.time() {
            day = day.tomorrow().map_err(|e| e.to_string())?;
        }
        // One planned restart: the new time takes the place of the old one.
        let _ = run("systemctl", &["stop", &format!("{REBOOT}.timer")]);
        let when = format!("{day} {key}");
        args.extend([format!("--on-calendar={when}:00"), "--collect".to_owned()]);
        (
            format!("The server restarts at {when}, if nothing forbids it then."),
            REBOOT.to_owned(),
        )
    } else {
        args.push("--no-block".to_owned());
        let unit = format!("axiom-cockpit-{}-{}", wish.what, env.now);
        (
            format!(
                "Started 'axiom {}' (journalctl -u {unit}).",
                words.join(" ")
            ),
            unit,
        )
    };
    args.push(format!("--unit={unit}"));
    args.push(AXIOM.to_owned());
    args.extend(words.into_iter().map(str::to_owned));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run("systemd-run", &args)?;
    Ok(said)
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
        // A choice of looks: no message and no line in the history.
        if wish.what == "startpage" {
            if crate::fsutil::write_atomic(&start_file(env.paths), wish.key.as_bytes(), 0o600)
                .is_err()
            {
                env.logger.warn("The start page could not be kept.");
            }
            continue;
        }
        match perform(env, &wish) {
            Ok(text) => {
                if let Some(history) = env.history {
                    history.record(
                        env.logger,
                        env.now,
                        if wish.acts() { "action" } else { "mute" },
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
                let title = if wish.acts() {
                    "AXIOM action from the cockpit"
                } else {
                    "AXIOM alerts changed"
                };
                env.notify.notify(Level::Info, title, &text, None);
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
    fn an_action_runs_the_command_of_axiom_in_its_own_unit() {
        let b = Bench::new();
        let wishes = [
            ("1", r#"{"what":"stop","key":"blog","by":"op"}"#),
            ("2", r#"{"what":"job","key":"nightly","by":"op"}"#),
            ("3", r#"{"what":"reboot","key":"04:00","by":"op"}"#),
            // None of these is a wish.
            ("4", r#"{"what":"stop","key":"--help"}"#),
            ("5", r#"{"what":"stop","key":"all"}"#),
            ("6", r#"{"what":"job","key":"a b"}"#),
            ("7", r#"{"what":"reboot","key":"now; reboot"}"#),
        ];
        for (file, text) in wishes {
            b.write(&format!("run/axiom-gate/wish/{file}"), text);
        }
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
        for command in [
            format!(
                "systemd-run --quiet --no-block --unit=axiom-cockpit-stop-{NOW} {AXIOM} stop blog"
            ),
            format!(
                "systemd-run --quiet --no-block --unit=axiom-cockpit-job-{NOW} {AXIOM} schedule run nightly"
            ),
            format!(
                "systemd-run --quiet --on-calendar=2027-01-16 04:00:00 --collect --unit={REBOOT} {AXIOM} reboot run --test"
            ),
        ] {
            b.route(&command, "");
        }
        apply(&env);
        let ran: Vec<String> = b
            .runner
            .calls()
            .iter()
            .map(crate::exec::Command::display)
            .filter(|c| c.starts_with("systemd-run"))
            .collect();
        assert_eq!(
            ran,
            [
                format!(
                    "systemd-run --quiet --no-block --unit=axiom-cockpit-stop-{NOW} {AXIOM} stop blog"
                ),
                format!(
                    "systemd-run --quiet --no-block --unit=axiom-cockpit-job-{NOW} {AXIOM} schedule run nightly"
                ),
                format!(
                    "systemd-run --quiet --on-calendar=2027-01-16 04:00:00 --collect --unit={REBOOT} {AXIOM} reboot run --test"
                ),
            ]
        );
        assert_eq!(b.notify.sent().len(), 3);
    }

    #[test]
    fn wishes_are_done_once_and_told() {
        let b = Bench::new();
        b.write(
            "var/lib/axiom/monitor-state.tsv",
            &format!("disk:/\t3\t{NOW}\t{NOW}\t{NOW}\t{NOW}\tdisk 91 % full\n"),
        );
        b.write(
            "run/axiom-gate/wish/1",
            r#"{"what":"pause","minutes":60,"by":"op"}"#,
        );
        b.write(
            "run/axiom-gate/wish/2",
            r#"{"what":"mute","key":"disk:/","by":"op"}"#,
        );
        b.write(
            "run/axiom-gate/wish/3",
            r#"{"what":"pause","minutes":99999}"#,
        );
        b.write("run/axiom-gate/wish/4", "rm -rf /");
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
            // Told again as news.
            found.new.len() + found.remind.len()
        };
        assert_eq!(check("disk 97 % full"), 0);
        assert_eq!(check("disk cannot be read"), 1);
        assert_eq!(Muted::load(&b.paths).keys().count(), 0);
    }
}
