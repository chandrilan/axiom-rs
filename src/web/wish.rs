//! What the cockpit asks for (V-325). The service of the second lock has no
//! rights: it only leaves a wish in its runtime folder. `axiom web update`
//! does it within a minute, as root, notes it in the history and says so by
//! Matrix. Only the wishes named here are possible: muting alerts, lifting a
//! block of `CrowdSec` or of the login service, and starting one of AXIOM's own
//! commands in a unit of its own.

use crate::exec::Command;
use crate::job::Env;
use crate::monitor::muted::Muted;
use crate::notify::Level;
use crate::paths::Paths;
use rustix::fs::{AtFlags, Dir, Mode, OFlags, open, openat, unlinkat};
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::PathBuf;

/// So many wishes can wait.
pub const MOST: usize = 20;
/// So large one wish can be.
const MOST_BYTES: u64 = 1024;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Wish {
    /// `pause`, `release`, `accept`, `mute`, `unmute`, `dismiss`, `start`, `stop`,
    /// `restart`, `job`, `backup`, `reboot`, `unban`, `unblock` or `ncreset`.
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

/// A block of the login service: `user:ID` or `ip:ID`.
fn block(text: &str) -> Option<(&str, u32)> {
    let (kind, id) = text.split_once(':')?;
    let id = id.parse().ok().filter(|n| *n > 0)?;
    ["user", "ip"].contains(&kind).then_some((kind, id))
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
            "unban" | "ncreset" => self.key.parse::<std::net::IpAddr>().is_ok(),
            "unblock" => block(&self.key).is_some(),
            "startpage" => PAGES.contains(&self.key.as_str()),
            "reboot" => self.key.is_empty() || self.key == "off" || time(&self.key).is_some(),
            _ => false,
        }
    }
}

fn dir(paths: &Paths) -> PathBuf {
    paths.root().join("run/axiom-gate/wish")
}

/// The folder of wishes and the names waiting in it. The folder belongs to
/// the service of the second lock, root only visits it: it is never reached
/// through a link, and everything is done relative to the opened folder, so
/// that nothing outside of it can be read or removed. A wish is named by
/// digits only, as that service writes them.
fn waiting(paths: &Paths) -> Option<(OwnedFd, Vec<CString>)> {
    let folder = open(
        dir(paths),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let mut names: Vec<CString> = Dir::read_from(&folder)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_owned())
        .filter(|n| {
            let n = n.to_bytes();
            !n.is_empty() && n.iter().all(u8::is_ascii_digit)
        })
        .collect();
    names.sort();
    Some((folder, names))
}

/// The wish in the file, when it is a small ordinary file.
fn read(folder: &OwnedFd, name: &CStr) -> Option<Wish> {
    // Not through a link, and a pipe must not make root wait.
    let file = File::from(
        openat(
            folder,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?,
    );
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return None;
    }
    let mut text = Vec::new();
    file.take(MOST_BYTES + 1).read_to_end(&mut text).ok()?;
    if text.len() as u64 > MOST_BYTES {
        return None;
    }
    serde_json::from_slice::<Wish>(&text)
        .ok()
        .filter(Wish::valid)
}

#[must_use]
pub fn pending(paths: &Paths) -> bool {
    waiting(paths).is_some_and(|(_, names)| !names.is_empty())
}

fn perform(env: &Env<'_>, wish: &Wish, number: &str) -> Result<String, String> {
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
        "unban" => unban(env, &wish.key),
        "unblock" => unblock(env, &wish.key),
        "ncreset" => ncreset(env, &wish.key),
        _ => start(env, wish, number),
    }
}

/// The output of a program that succeeded.
fn answer(env: &Env<'_>, program: &str, args: &[&str]) -> Result<String, String> {
    let command = Command::new(program, args, std::time::Duration::from_secs(30));
    let out = env.runner.run(&command).map_err(|e| e.to_string())?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(format!("{program}: {}", out.combined().trim()))
    }
}

/// The cockpit reads the lists anew with its next page.
fn look_again(env: &Env<'_>) {
    if crate::fsutil::write_atomic(&crate::web::safety::again(env.paths), b"", 0o600).is_err() {
        env.logger
            .warn("The lists of blocks are read a few minutes later.");
    }
}

/// Takes the decisions of `CrowdSec` about an address away.
fn unban(env: &Env<'_>, ip: &str) -> Result<String, String> {
    answer(env, "cscli", &["decisions", "delete", "--ip", ip])?;
    look_again(env);
    Ok(format!("{ip} is no longer blocked by CrowdSec."))
}

/// Forgets the failed tries Nextcloud counts for an address (V-681).
fn ncreset(env: &Env<'_>, ip: &str) -> Result<String, String> {
    let args = crate::web::safety::occ("security:bruteforce:reset", ip);
    answer(env, "docker", &args)?;
    look_again(env);
    Ok(format!("Nextcloud no longer slows {ip} down."))
}

/// Lifts one block of the login service.
fn unblock(env: &Env<'_>, key: &str) -> Result<String, String> {
    let (kind, id) = block(key).ok_or("Not a block.")?;
    let ps = ["ps", "--format", "{{.Names}}\t{{.Image}}"];
    let list = answer(env, "docker", &ps)?;
    let name = crate::web::logins::container(&list).ok_or("No login service runs.")?;
    let id = id.to_string();
    let said = answer(
        env,
        "docker",
        &[
            "exec", name, "authelia", "storage", "bans", kind, "revoke", "--id", &id,
        ],
    )?;
    look_again(env);
    // It also succeeds where nothing was lifted; its table tells.
    if said.contains("SUCCESS") {
        Ok(format!(
            "The block {id} ({kind}) of the login service is lifted."
        ))
    } else {
        Err(format!(
            "The login service did not lift the block: {}",
            said.trim()
        ))
    }
}

/// Names the wish to the command it starts (V-773), as JSON.
const ASKED: &str = "AXIOM_COCKPIT";
/// So long the page shows an action that failed, in seconds.
const SHOWN: i64 = 3600;

/// The wish this command was started for. Steps and jobs below it have
/// messages of their own.
#[must_use]
pub fn asked() -> Option<Wish> {
    let below = |name: &str| std::env::var_os(name).is_some();
    if below("AXIOM_NIGHTLY_RUN_ID") || below("AXIOM_TICK_JOB") {
        return None;
    }
    serde_json::from_str::<Wish>(&std::env::var(ASKED).ok()?)
        .ok()
        .filter(Wish::valid)
}

/// Notes for the page that an action failed, and says so unless a message
/// went out already.
pub fn failed(
    wish: &Wish,
    reason: &str,
    now: i64,
    logger: &crate::log::Logger,
    history: Option<&crate::history::History>,
    notify: Option<&dyn crate::notify::Notify>,
) {
    let what = format!("{} {}", wish.what, wish.key);
    let what = what.trim();
    logger.warn(&format!("The cockpit asked in vain: {what}: {reason}"));
    if let Some(history) = history {
        history.record(
            logger,
            now,
            "action",
            None,
            &[
                ("what", wish.what.as_str().into()),
                ("key", wish.key.as_str().into()),
                ("by", wish.by.as_str().into()),
                ("why", logger.redactor().apply(reason).into()),
            ],
        );
    }
    if let Some(notify) = notify {
        notify.notify(
            Level::Info,
            "AXIOM action from the cockpit failed",
            &format!("{what}: {reason} (cockpit, {})", wish.by),
            None,
        );
    }
}

/// The actions that failed within the last hour and were not asked for again,
/// the newest first: time, what, key and the reason.
#[must_use]
pub fn failures(events: &[crate::history::Event], now: i64) -> Vec<(i64, String, String, String)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut found = Vec::new();
    for event in events.iter().rev() {
        let text = |key: &str| {
            let value = event.data.get(key).and_then(|v| v.as_str());
            value.unwrap_or_default().to_owned()
        };
        if event.time > now - SHOWN
            && seen.insert((text("what"), text("key")))
            && !text("why").is_empty()
        {
            found.push((event.time, text("what"), text("key"), text("why")));
        }
    }
    found
}

const AXIOM: &str = "/usr/local/bin/axiom";
/// The unit of a planned restart.
const REBOOT: &str = "axiom-cockpit-reboot";

/// Starts the command of an action in a unit of its own: it takes minutes and
/// the page is made every minute. Its own locks and messages apply.
fn start(env: &Env<'_>, wish: &Wish, number: &str) -> Result<String, String> {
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
        let unit = format!("axiom-cockpit-{}-{}-{number}", wish.what, env.now);
        (
            format!(
                "Started 'axiom {}' (journalctl -u {unit}).",
                words.join(" ")
            ),
            unit,
        )
    };
    args.push(format!("--unit={unit}"));
    let asked = serde_json::to_string(wish).map_err(|e| e.to_string())?;
    args.push(format!("--setenv={ASKED}={asked}"));
    args.push(AXIOM.to_owned());
    args.extend(words.into_iter().map(str::to_owned));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run("systemd-run", &args)?;
    Ok(said)
}

/// Does every waiting wish once.
pub fn apply(env: &Env<'_>) {
    let Some((folder, names)) = waiting(env.paths) else {
        return;
    };
    for name in names {
        let wish = read(&folder, &name);
        // Gone before it is done: never twice.
        if unlinkat(&folder, &name, AtFlags::empty()).is_err() {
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
        match perform(env, &wish, &name.to_string_lossy()) {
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
            Err(reason) => failed(
                &wish,
                &reason,
                env.now,
                env.logger,
                env.history,
                Some(env.notify),
            ),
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
                "systemd-run --quiet --no-block --unit=axiom-cockpit-stop-{NOW}-1 --setenv=AXIOM_COCKPIT={{\"what\":\"stop\",\"minutes\":0,\"key\":\"blog\",\"by\":\"op\"}} {AXIOM} stop blog"
            ),
            format!(
                "systemd-run --quiet --no-block --unit=axiom-cockpit-job-{NOW}-2 --setenv=AXIOM_COCKPIT={{\"what\":\"job\",\"minutes\":0,\"key\":\"nightly\",\"by\":\"op\"}} {AXIOM} schedule run nightly"
            ),
            format!(
                "systemd-run --quiet --on-calendar=2027-01-16 04:00:00 --collect --unit={REBOOT} --setenv=AXIOM_COCKPIT={{\"what\":\"reboot\",\"minutes\":0,\"key\":\"04:00\",\"by\":\"op\"}} {AXIOM} reboot run --test"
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
                    "systemd-run --quiet --no-block --unit=axiom-cockpit-stop-{NOW}-1 --setenv=AXIOM_COCKPIT={{\"what\":\"stop\",\"minutes\":0,\"key\":\"blog\",\"by\":\"op\"}} {AXIOM} stop blog"
                ),
                format!(
                    "systemd-run --quiet --no-block --unit=axiom-cockpit-job-{NOW}-2 --setenv=AXIOM_COCKPIT={{\"what\":\"job\",\"minutes\":0,\"key\":\"nightly\",\"by\":\"op\"}} {AXIOM} schedule run nightly"
                ),
                format!(
                    "systemd-run --quiet --on-calendar=2027-01-16 04:00:00 --collect --unit={REBOOT} --setenv=AXIOM_COCKPIT={{\"what\":\"reboot\",\"minutes\":0,\"key\":\"04:00\",\"by\":\"op\"}} {AXIOM} reboot run --test"
                ),
            ]
        );
        assert_eq!(b.notify.sent().len(), 3);
    }

    #[test]
    fn a_block_is_named_by_its_address_or_number_only() {
        let wish = |what: &str, key: &str| Wish {
            what: what.to_owned(),
            key: key.to_owned(),
            ..Wish::default()
        };
        assert!(wish("unban", "203.0.113.9").valid());
        assert!(wish("unban", "2001:db8::1").valid());
        assert!(wish("ncreset", "203.0.113.9").valid());
        assert!(!wish("ncreset", "--all").valid());
        assert!(wish("unblock", "user:3").valid());
        assert!(wish("unblock", "ip:12").valid());
        for (what, key) in [
            ("unban", "--all"),
            ("unban", "203.0.113.0/24"),
            ("unblock", "user:0"),
            ("unblock", "user:anna"),
            ("unblock", "all:1"),
        ] {
            assert!(!wish(what, key).valid(), "{what} {key}");
        }
        // Lifting a block wants a fresh unlock.
        assert!(wish("unban", "203.0.113.9").acts());
        assert!(wish("unblock", "ip:1").acts());
    }

    #[test]
    fn blocks_are_lifted_and_the_lists_read_anew() {
        let b = Bench::new();
        std::fs::create_dir_all(b.paths.state_dir()).unwrap();
        b.write(
            "run/axiom-gate/wish/1",
            r#"{"what":"unban","key":"203.0.113.9","by":"op"}"#,
        );
        b.write(
            "run/axiom-gate/wish/2",
            r#"{"what":"unblock","key":"user:3","by":"op"}"#,
        );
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
        let unban = "cscli decisions delete --ip 203.0.113.9";
        let unblock = "docker exec login authelia storage bans user revoke --id 3";
        b.route(unban, "");
        b.route(
            "docker ps --format {{.Names}}\t{{.Image}}",
            "login\tauthelia/authelia:latest\n",
        );
        b.route(
            unblock,
            "ID Username Result  Information\n3  anna     SUCCESS N/A\n",
        );
        apply(&env);
        let ran: Vec<String> = b
            .runner
            .calls()
            .iter()
            .map(crate::exec::Command::display)
            .collect();
        assert!(ran.iter().any(|c| c == unban), "{ran:?}");
        assert!(ran.iter().any(|c| c == unblock), "{ran:?}");
        assert_eq!(b.notify.sent().len(), 2);
        assert!(crate::web::safety::again(&b.paths).exists());
    }

    #[test]
    fn an_action_that_fails_is_told_and_shown_until_it_is_asked_for_again() {
        // V-773.
        let b = Bench::new();
        b.write(
            "run/axiom-gate/wish/1",
            r#"{"what":"unban","key":"203.0.113.9","by":"op"}"#,
        );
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
        b.runner.route(
            "cscli decisions delete --ip 203.0.113.9",
            crate::exec::Output::exited(1, "", "no connection"),
        );
        apply(&env);
        let sent = b.notify.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1, "AXIOM action from the cockpit failed");
        let events = || {
            b.history
                .events(&crate::history::Query {
                    kind: Some("action".to_owned()),
                    since: None,
                    until: None,
                })
                .unwrap()
        };
        let found = failures(&events(), NOW + 60);
        assert_eq!(found.len(), 1);
        assert_eq!((&*found[0].1, &*found[0].2), ("unban", "203.0.113.9"));
        assert!(found[0].3.contains("no connection"), "{found:?}");
        assert!(failures(&events(), NOW + SHOWN).is_empty());
        b.history
            .try_record(
                NOW + 90,
                "action",
                None,
                &[("what", "unban".into()), ("key", "203.0.113.9".into())],
            )
            .unwrap();
        assert!(failures(&events(), NOW + 120).is_empty());
    }

    #[test]
    fn a_linked_folder_of_wishes_is_left_alone() {
        let b = Bench::new();
        b.write("etc/passwd", "root");
        b.write("etc/1", r#"{"what":"pause","minutes":60}"#);
        fs::create_dir_all(b.paths.root().join("run/axiom-gate")).unwrap();
        std::os::unix::fs::symlink(b.paths.root().join("etc"), dir(&b.paths)).unwrap();
        assert!(!pending(&b.paths));
        assert!(waiting(&b.paths).is_none());
    }

    #[test]
    fn only_what_is_named_like_a_wish_is_touched() {
        let b = Bench::new();
        b.write("run/axiom-gate/wish/passwd", "root");
        b.write("outside", r#"{"what":"pause","minutes":60}"#);
        std::os::unix::fs::symlink(b.paths.root().join("outside"), dir(&b.paths).join("1"))
            .unwrap();
        let (folder, names) = waiting(&b.paths).unwrap();
        assert_eq!(names, [CString::new("1").unwrap()]);
        assert!(read(&folder, &names[0]).is_none());
        assert!(dir(&b.paths).join("passwd").exists());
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
            let (mut store, _) =
                crate::monitor::state::Store::load(&b.paths.state_dir().join("monitor-state.tsv"));
            let mut found = Evaluation {
                remind: vec!["disk:/".to_owned()],
                ..Evaluation::default()
            };
            Muted::apply(&b.paths, &mut store, &mut found, NOW + 60);
            // Told again as news.
            found.new.len() + found.remind.len()
        };
        assert_eq!(check("disk 97 % full"), 0);
        assert_eq!(check("disk cannot be read"), 1);
        assert_eq!(Muted::load(&b.paths).keys().count(), 0);
    }
}
