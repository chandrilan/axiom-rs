//! The second lock of the web cockpit (V-328): after the login of the proxy
//! a code or a passkey opens the page for one browser, for a fixed time.
//!
//! `axiom web gate` runs as a user of its own, without rights and network.
//! systemd hands it the listening socket as standard input; only the proxy
//! reaches it. The secret comes from root (`axiom web enroll`) and is
//! read-only here; sessions and passkeys are in the state directory of the
//! service. Without a readable secret the service does not start and the
//! proxy shows nothing.

mod http;
mod keys;
pub mod live;

use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::fsutil;
use crate::paths::Paths;
use http::{Answer, Ask};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DAY: i64 = 86_400;
const COOKIE: &str = "__Host-axiom-gate";
/// A challenge for a passkey is good for this long.
const CHALLENGE: i64 = 180;
/// So soon after unlocking a new passkey may be added.
const FRESH: i64 = 600;
/// So long after an unlock a browser may ask for actions (V-325).
const ACTS: i64 = 3600;
/// Wrong codes that cost nothing.
const FREE: u32 = 5;
/// Connections served at the same time.
const BUSY: usize = 64;

const FILES: &[(&str, &str, &[u8])] = &[
    (
        "/gate/",
        "text/html; charset=utf-8",
        include_bytes!("../../assets/web/gate.html"),
    ),
    (
        "/gate/gate.js",
        "text/javascript",
        include_bytes!("../../assets/web/gate.js"),
    ),
    (
        "/gate/lang.js",
        "text/javascript",
        include_bytes!("../../assets/web/lang.js"),
    ),
    (
        "/gate/app.css",
        "text/css",
        include_bytes!("../../assets/web/app.css"),
    ),
    (
        "/gate/favicon.svg",
        "image/svg+xml",
        include_bytes!("../../assets/logo/favicon.svg"),
    ),
    (
        "/gate/title.woff2",
        "font/woff2",
        include_bytes!("../../assets/web/title.woff2"),
    ),
    (
        "/gate/text.woff2",
        "font/woff2",
        include_bytes!("../../assets/web/text.woff2"),
    ),
];

/// What root hands over.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Secret {
    /// The host name of the page, as the browser shows it.
    host: String,
    /// How long a browser stays unlocked.
    days: i64,
    /// The secret of the codes (base32).
    code: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Passkey {
    user: String,
    id: String,
    key: String,
    added: i64,
    /// The browser it was made in, as the page names it.
    #[serde(default)]
    name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Session {
    /// The hash of the cookie, never the cookie.
    hash: String,
    user: String,
    since: i64,
    /// The passkey that opened it; empty for a code.
    #[serde(default)]
    by: String,
    /// The browser, as the page names it.
    #[serde(default)]
    name: String,
    /// When it last asked, to the hour.
    #[serde(default)]
    seen: i64,
}

impl Session {
    /// Names it to other browsers; says nothing about the cookie.
    fn id(&self) -> &str {
        self.hash.get(..16).unwrap_or(&self.hash)
    }
}

/// The name a page gives its browser.
fn name_of(ask: &Ask) -> String {
    let name = ask.text("name").chars();
    name.filter(|c| !c.is_control()).take(40).collect()
}

/// Says to the journal who changed what; the cockpit reads it there (V-346).
fn tell(what: &str, user: &str, browser: &str) {
    let line = json!({"a": what, "u": user, "b": browser});
    eprintln!("{}{line}", super::safety::CHANGE);
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    /// Belongs to this secret; with a new one everything ends.
    of: String,
    /// The time step of the last accepted code: each works once.
    step: i64,
    wrong: u32,
    wait: i64,
    passkeys: Vec<Passkey>,
    sessions: Vec<Session>,
}

pub struct Gate {
    secret: Secret,
    code: Vec<u8>,
    file: PathBuf,
    state: State,
    /// Open challenges: value, user, time.
    asked: Vec<(String, String, i64)>,
    /// Where wishes wait for AXIOM (V-325).
    wishes: Option<PathBuf>,
}

impl Gate {
    fn new(secret: Secret, file: PathBuf) -> Result<Self> {
        let code = keys::from_base32(&secret.code)
            .filter(|c| c.len() >= 16)
            .ok_or_else(|| Error::config("the secret of the web cockpit is damaged."))?;
        let of = keys::hash(secret.code.as_bytes());
        let state = fs::read(&file)
            .ok()
            .and_then(|t| serde_json::from_slice::<State>(&t).ok())
            .filter(|s| s.of == of)
            .unwrap_or(State {
                of,
                ..State::default()
            });
        Ok(Self {
            secret,
            code,
            file,
            state,
            asked: Vec::new(),
            wishes: None,
        })
    }

    /// V-536: an open, visible page says so with every look for new data.
    /// AXIOM then makes the page every minute. After a pause, `wake` starts
    /// it at once.
    fn looking(&self, ask: &Ask, now: i64) -> Result<Answer> {
        if self.session(ask, now).is_none() {
            return Ok(Answer::empty(403));
        }
        if let Some(run) = self.wishes.as_ref().and_then(|w| w.parent()) {
            let look = run.join(crate::web::LOOK);
            let paused = !fs::metadata(&look)
                .and_then(|m| m.modified())
                .is_ok_and(|at| {
                    at.elapsed()
                        .is_ok_and(|since| since.as_secs() < crate::web::LOOKED)
                });
            fs::write(&look, "")?;
            if ask.value("fine") == "1" {
                fs::write(run.join(crate::web::FINE), "")?;
            }
            if paused {
                fs::write(run.join(crate::web::WAKE), "")?;
            }
        }
        Ok(Answer::empty(204))
    }

    /// An unlocked browser asks for something: only a note for AXIOM, which
    /// checks it again. What runs something needs an unlock within the hour.
    fn wish(&self, ask: &Ask, now: i64) -> Result<Answer> {
        let Some(since) = self.session(ask, now).map(|s| s.since) else {
            return Ok(Answer::empty(403));
        };
        let wish = crate::web::wish::Wish {
            what: ask.text("what").to_owned(),
            minutes: ask.text("minutes").parse().unwrap_or(0),
            key: ask.text("key").to_owned(),
            by: ask.user().to_owned(),
        };
        let Some(folder) = self.wishes.as_ref().filter(|_| wish.valid()) else {
            return Ok(Answer::empty(400));
        };
        if wish.acts() && now - since >= ACTS {
            return Ok(Answer::json(403, &json!({"fresh": false})));
        }
        fs::create_dir_all(folder)?;
        if fs::read_dir(folder)?.count() >= crate::web::wish::MOST {
            return Ok(Answer::empty(429));
        }
        // In the order they came.
        let name = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let part = folder.join(format!(".{name}"));
        fs::write(&part, serde_json::json!(wish).to_string())?;
        fs::rename(&part, folder.join(format!("{name}")))?;
        // Done at once, not with the next run of the minute.
        if let Some(run) = folder.parent() {
            fs::write(run.join(crate::web::WAKE), "")?;
        }
        Ok(Answer::empty(202))
    }

    fn save(&self) -> Result<()> {
        let text = serde_json::to_vec(&self.state)
            .map_err(|e| Error::failure(format!("cannot write the state: {e}")))?;
        fsutil::write_atomic(&self.file, &text, 0o600)
    }

    fn session(&self, ask: &Ask, now: i64) -> Option<&Session> {
        let hash = keys::hash(ask.cookie(COOKIE)?.as_bytes());
        self.state.sessions.iter().find(|s| {
            s.hash == hash
                && s.user == ask.user()
                && (s.since..s.since + self.secret.days * DAY).contains(&now)
        })
    }

    /// Opens the page for this browser.
    fn open(&mut self, ask: &Ask, by: &str, now: i64) -> Result<Answer> {
        let cookie = keys::random()?;
        let days = self.secret.days;
        self.state.sessions.retain(|s| now < s.since + days * DAY);
        self.state.sessions.push(Session {
            hash: keys::hash(cookie.as_bytes()),
            user: ask.user().to_owned(),
            since: now,
            by: by.to_owned(),
            name: name_of(ask),
            seen: now,
        });
        self.state.wrong = 0;
        self.state.wait = 0;
        // Only what is on the disk counts: otherwise a code could be used
        // twice after a restart.
        self.save()?;
        let how = if by.is_empty() { "code" } else { "passkey" };
        tell(how, ask.user(), &name_of(ask));
        Ok(Answer::empty(204).with(
            "Set-Cookie",
            format!(
                "{COOKIE}={cookie}; Path=/; Max-Age={}; Secure; HttpOnly; SameSite=Strict",
                days * DAY
            ),
        ))
    }

    fn code(&mut self, ask: &Ask, now: i64) -> Result<Answer> {
        if now < self.state.wait {
            return Ok(Answer::json(429, &json!({"wait": self.state.wait - now})));
        }
        let given: String = ask
            .text("code")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let step = now / 30;
        let found = (step - 1..=step + 1)
            .find(|s| *s > self.state.step && keys::same(&keys::code(&self.code, *s), &given));
        if let Some(step) = found {
            self.state.step = step;
            return self.open(ask, "", now);
        }
        self.state.wrong += 1;
        if self.state.wrong >= FREE {
            let doubled = 30_i64 << (self.state.wrong - FREE).min(5);
            self.state.wait = now + doubled.min(900);
        }
        tell("wrong-code", ask.user(), &name_of(ask));
        self.save()?;
        Ok(Answer::json(
            403,
            &json!({"wait": (self.state.wait - now).max(0)}),
        ))
    }

    fn challenge(&mut self, ask: &Ask, now: i64) -> Result<Answer> {
        let value = keys::random()?;
        self.asked.retain(|(_, _, at)| now - at < CHALLENGE);
        if self.asked.len() >= 64 {
            self.asked.remove(0);
        }
        self.asked.push((value.clone(), ask.user().to_owned(), now));
        let ids: Vec<&str> = self.own(ask.user()).map(|p| p.id.as_str()).collect();
        let host = self.secret.host.split(':').next();
        Ok(Answer::json(
            200,
            &json!({"challenge": value, "ids": ids, "host": host, "user": ask.user()}),
        ))
    }

    fn own<'a>(&'a self, user: &'a str) -> impl Iterator<Item = &'a Passkey> {
        self.state.passkeys.iter().filter(move |p| p.user == user)
    }

    /// Whether the browser signed one of our open questions for this page.
    /// The question is used up either way.
    fn answered(&mut self, client: &[u8], kind: &str, user: &str, now: i64) -> bool {
        let Ok(data) = serde_json::from_slice::<Value>(client) else {
            return false;
        };
        let is = |key: &str, wanted: &str| data.get(key).and_then(Value::as_str) == Some(wanted);
        let Some(place) = self.asked.iter().position(|(c, _, _)| is("challenge", c)) else {
            return false;
        };
        let (_, asked, at) = self.asked.remove(place);
        asked == user
            && now - at < CHALLENGE
            && is("type", kind)
            && is("origin", &format!("https://{}", self.secret.host))
    }

    fn passkey(&mut self, ask: &Ask, now: i64) -> Result<Answer> {
        let (client, auth, signature) = (
            ask.bytes("client"),
            ask.bytes("auth"),
            ask.bytes("signature"),
        );
        let id = ask.text("id");
        let key = self
            .own(ask.user())
            .find(|p| p.id == id)
            .and_then(|p| keys::from_base64(&p.key));
        let known = self.answered(&client, "webauthn.get", ask.user(), now);
        let host = self.secret.host.split(':').next().unwrap_or_default();
        if let Some(key) = key
            && known
            && keys::signed(&key, host, &auth, &client, &signature)
        {
            return self.open(ask, id, now);
        }
        tell("wrong-passkey", ask.user(), &name_of(ask));
        Ok(Answer::json(403, &json!({"wait": 0})))
    }

    fn register(&mut self, ask: &Ask, now: i64) -> Result<Answer> {
        if self
            .session(ask, now)
            .is_none_or(|s| now - s.since >= FRESH)
        {
            return Ok(Answer::json(403, &json!({"fresh": false})));
        }
        let id = ask.text("id").to_owned();
        let key = keys::public(&ask.bytes("key"));
        if !self.answered(&ask.bytes("client"), "webauthn.create", ask.user(), now)
            || keys::from_base64(&id).is_none_or(|i| i.is_empty() || i.len() > 1023)
            || self.state.passkeys.len() >= 20
        {
            return Ok(Answer::empty(400));
        }
        let Some(key) = key else {
            return Ok(Answer::empty(400));
        };
        if self
            .state
            .passkeys
            .iter()
            .any(|p| p.id == id && p.user != ask.user())
        {
            return Ok(Answer::empty(400));
        }
        self.state.passkeys.retain(|p| p.id != id);
        self.state.passkeys.push(Passkey {
            user: ask.user().to_owned(),
            id,
            key: keys::to_base64(&key),
            added: now,
            name: name_of(ask),
        });
        self.save()?;
        tell("passkey-added", ask.user(), &name_of(ask));
        Ok(Answer::empty(204))
    }

    /// Deletes one passkey and locks the browsers it opened. The one that
    /// asks stays open.
    fn forget(&mut self, ask: &Ask, now: i64) -> Result<Answer> {
        let Some(own) = self.session(ask, now).map(|s| s.hash.clone()) else {
            return Ok(Answer::empty(403));
        };
        let (id, user) = (ask.text("id"), ask.user());
        let Some(name) = self
            .own(user)
            .find(|p| p.id == id && !id.is_empty())
            .map(|p| p.name.clone())
        else {
            return Ok(Answer::empty(404));
        };
        self.state.passkeys.retain(|p| p.id != id || p.user != user);
        self.state
            .sessions
            .retain(|s| s.by != id || s.user != user || s.hash == own);
        self.save()?;
        tell("passkey-deleted", user, &name);
        Ok(Answer::empty(204))
    }

    /// Locks the browser that asks, or the one it names: also that of another
    /// account, because all of them see and may the same.
    fn lock(&mut self, ask: &Ask, now: i64) -> Result<Answer> {
        let Some(own) = self.session(ask, now).map(|s| s.id().to_owned()) else {
            return Ok(Answer::empty(204));
        };
        let id = Some(ask.text("id")).filter(|id| !id.is_empty());
        let id = id.unwrap_or(&own);
        let Some(place) = self.state.sessions.iter().position(|s| s.id() == id) else {
            return Ok(Answer::empty(404));
        };
        let gone = self.state.sessions.remove(place);
        self.save()?;
        tell("locked", ask.user(), &gone.name);
        Ok(Answer::empty(204))
    }

    /// Notes once an hour that a browser is in use; only for the list.
    fn used(&mut self, ask: &Ask, now: i64) {
        let Some(id) = self
            .session(ask, now)
            .filter(|s| now - s.seen >= 3600)
            .map(|s| s.id().to_owned())
        else {
            return;
        };
        for session in self.state.sessions.iter_mut().filter(|s| s.id() == id) {
            session.seen = now;
        }
        let _ = self.save();
    }

    /// Every browser that is unlocked, for one that is itself.
    fn browsers(&self, own: &Session, now: i64) -> Vec<Value> {
        let days = self.secret.days * DAY;
        let open = self.state.sessions.iter();
        open.filter(|s| (s.since..s.since + days).contains(&now))
            .map(|s| {
                json!({
                    "id": s.id(), "name": s.name, "user": s.user, "since": s.since,
                    "until": s.since + days, "seen": s.seen.max(s.since),
                    "passkey": !s.by.is_empty(), "here": s.hash == own.hash,
                })
            })
            .collect()
    }

    /// Answers one request.
    fn answer(&mut self, ask: &Ask, now: i64) -> Result<Answer> {
        // The proxy names the user it let in. Without one it is set up wrong.
        if ask.user().is_empty() {
            return Ok(Answer::empty(403));
        }
        match (ask.method.as_str(), ask.path.as_str()) {
            (_, "/check") => {
                self.used(ask, now);
                Ok(if self.session(ask, now).is_some() {
                    Answer::empty(204)
                } else {
                    Answer::empty(302).with("Location", "/gate/".to_owned())
                })
            }
            ("GET", "/gate/state") => {
                let session = self.session(ask, now);
                Ok(Answer::json(
                    200,
                    &json!({
                        "until": session.map(|s| s.since + self.secret.days * DAY),
                        "fresh": session.is_some_and(|s| now - s.since < FRESH),
                        "passkeys": self.own(ask.user()).count(),
                        // Which ones, only an unlocked browser sees.
                        "list": session.map(|_| self.own(ask.user())
                            .map(|p| json!({"id": p.id, "name": p.name, "added": p.added}))
                            .collect::<Vec<_>>()),
                        "browsers": session.map(|s| self.browsers(s, now)),
                        "wait": (self.state.wait - now).max(0),
                        "days": self.secret.days,
                    }),
                ))
            }
            ("GET", path) => Ok(FILES
                .iter()
                .find(|(name, _, _)| *name == path)
                .map_or_else(|| Answer::empty(404), |(_, kind, b)| Answer::file(kind, b))),
            // A form or script of another site cannot send this origin.
            ("POST", _) if ask.header("origin") != format!("https://{}", self.secret.host) => {
                Ok(Answer::empty(403))
            }
            ("POST", "/gate/code") => self.code(ask, now),
            ("POST", "/gate/challenge") => self.challenge(ask, now),
            ("POST", "/gate/passkey") => self.passkey(ask, now),
            ("POST", "/gate/register") => self.register(ask, now),
            ("POST", "/gate/forget") => self.forget(ask, now),
            ("POST", "/gate/lock") => self.lock(ask, now),
            ("POST", "/gate/wish") => self.wish(ask, now),
            ("POST", "/gate/looking") => self.looking(ask, now),
            _ => Ok(Answer::empty(404)),
        }
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// Serves the socket that is the standard input until the service ends.
///
/// # Errors
/// It was not started by systemd, or the secret cannot be read.
pub fn run() -> Result<()> {
    let folder = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| Error::usage("axiom web gate is started by axiom-gate.service only."))
    };
    let secret = fs::read(folder("CREDENTIALS_DIRECTORY")?.join("gate"))
        .map_err(|e| Error::config(format!("no secret (sudo axiom web enroll): {e}")))?;
    let secret: Secret = serde_json::from_slice(&secret)
        .map_err(|e| Error::config(format!("the secret of the web cockpit is damaged: {e}")))?;
    let mut gate = Gate::new(secret, folder("STATE_DIRECTORY")?.join("state.json"))?;
    gate.wishes = std::env::var_os("RUNTIME_DIRECTORY").map(|f| PathBuf::from(f).join("wish"));
    let socket = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map(UnixListener::from)?;
    let gate = Mutex::new(gate);
    let live = live::Live::new(Path::new(live::PLACE))
        .wanting(std::env::var_os("RUNTIME_DIRECTORY").map(PathBuf::from));
    let busy = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        // AXIOM catches SIGTERM; without this the service would hang until
        // systemd kills it. With the lock no answer is cut off.
        scope.spawn(|| {
            while crate::signals::pending().is_none() {
                std::thread::sleep(Duration::from_millis(200));
            }
            let _last = gate.lock();
            std::process::exit(0);
        });
        loop {
            let Ok((mut stream, _)) = socket.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            if busy.fetch_add(1, Ordering::SeqCst) >= BUSY {
                busy.fetch_sub(1, Ordering::SeqCst);
                continue;
            }
            let (gate, busy, live) = (&gate, &busy, &live);
            let served = std::thread::Builder::new().spawn_scoped(scope, move || {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let answer = match http::read(&mut stream) {
                    Some(ask) if ask.method == "GET" && ask.path.starts_with("/gate/live/") => {
                        // Never with the lock held: a stream lasts an hour.
                        let open = || {
                            gate.lock()
                                .is_ok_and(|gate| gate.session(&ask, now()).is_some())
                        };
                        let answer = match &*ask.path {
                            _ if !open() => Some(Answer::empty(403)),
                            "/gate/live/stream" => {
                                live.stream(&ask, &mut stream, &open);
                                None
                            }
                            "/gate/live/seconds" => {
                                Some(Answer::file("application/json", live.seconds().as_bytes()))
                            }
                            "/gate/live/programs" => Some(Answer::file(
                                "application/json",
                                live.programs(&ask).as_bytes(),
                            )),
                            "/gate/live/past" => {
                                Some(Answer::file("application/json", live.past(&ask).as_bytes()))
                            }
                            "/gate/live/search" => Some(Answer::file(
                                "application/json",
                                live.search(&ask).as_bytes(),
                            )),
                            _ => Some(Answer::empty(404)),
                        };
                        if let Some(answer) = answer {
                            let _ = answer.write(&mut stream);
                        }
                        busy.fetch_sub(1, Ordering::SeqCst);
                        return;
                    }
                    Some(ask) => gate.lock().map_or_else(
                        |_| Answer::empty(500),
                        |mut gate| {
                            gate.answer(&ask, now()).unwrap_or_else(|error| {
                                eprintln!("axiom web gate: {}", error.message());
                                Answer::empty(500)
                            })
                        },
                    ),
                    None => Answer::empty(400),
                };
                let _ = answer.write(&mut stream);
                busy.fetch_sub(1, Ordering::SeqCst);
            });
            if served.is_err() {
                busy.fetch_sub(1, Ordering::SeqCst);
            }
        }
    })
}

/// Where root keeps the secret.
#[must_use]
pub fn secret_file(paths: &Paths) -> PathBuf {
    paths.state_dir().join("web-gate.json")
}

/// `axiom web enroll`: makes the secret and shows it once. `anew` replaces
/// an existing one, which ends all sessions and forgets all passkeys.
///
/// # Errors
/// There is one already, `web.host` is missing, or a file cannot be written.
pub fn enroll(
    paths: &Paths,
    runner: &dyn Runner,
    settings: &super::Settings,
    anew: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let file = secret_file(paths);
    let Some(host) = settings.host.clone().filter(|_| settings.enabled) else {
        return Err(Error::config(
            "set enabled = true and host = \"NAME\" in [web] of config.toml first.",
        ));
    };
    if file.exists() && !anew {
        return Err(Error::usage(
            "there is a secret already. 'axiom web enroll --new' replaces it: every browser is locked and all passkeys are forgotten.",
        ));
    }
    let code = keys::to_base32(&keys::bytes::<20>()?);
    let label = format!("AXIOM:{}", host.replace(':', "%3A"));
    let secret = Secret {
        host,
        days: settings.unlock_days,
        code: code.clone(),
    };
    let text = serde_json::to_vec(&secret)
        .map_err(|e| Error::failure(format!("cannot write the secret: {e}")))?;
    fsutil::write_atomic(&file, &text, 0o600)?;
    let spaced = code
        .as_bytes()
        .chunks(4)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(
        out,
        "Secret for the authenticator app (shown only now, time-based, 6 digits):\n\n  {spaced}\n\n  otpauth://totp/{label}?secret={code}&issuer=AXIOM\n\nThe page asks for a code once per browser, every {} days. Passkeys are added there.",
        secret.days
    )?;
    // The service reads the secret only when it starts.
    let stop = Command::new(
        "systemctl",
        &["stop", "axiom-gate.service"],
        Duration::from_secs(30),
    );
    let start = Command::new(
        "systemctl",
        &["restart", "axiom-gate.socket"],
        Duration::from_secs(30),
    );
    let _ = runner.run(&stop);
    if !runner.run(&start).is_ok_and(|o| o.success()) {
        writeln!(
            out,
            "\nThe service is not set up yet: sudo axiom setup --enable-timers"
        )?;
    }
    Ok(())
}

/// Whether the second lock is in use (the page then links to it).
#[must_use]
pub fn in_use(paths: &Paths) -> bool {
    Path::new(&secret_file(paths)).exists()
}

#[cfg(test)]
mod tests;
