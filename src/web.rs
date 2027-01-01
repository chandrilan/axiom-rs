//! The web cockpit (V-324, V-326, V-327): once a minute `axiom web update`
//! reads the state of the machine and writes it as `data.json` next to a
//! page that is part of the program. The reverse proxy serves the directory
//! as plain files; AXIOM opens no port and answers no request.
//!
//! The snapshot is built from named fields only, never from raw files.

pub mod backups;
pub mod caddy;
pub mod city;
pub mod count;
pub mod country;
pub mod databases;
pub mod door;
pub mod feed;
pub mod gate;
pub mod load;
pub mod logins;
pub mod logs;
pub mod outside;
pub mod own;
pub mod pack;
pub mod place;
pub mod procs;
pub mod raid;
pub mod resources;
pub mod rotated;
pub mod safety;
pub mod sample;
pub mod search;
pub mod seconds;
pub mod server;
pub mod space;
pub mod stacks;
pub mod store;
pub mod trouble;
pub mod used;
pub mod view;
pub mod wish;

use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::fsutil;
use crate::history::History;
use crate::log::Logger;
use crate::paths::Paths;
use jiff::tz::TimeZone;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// The table of `config.toml`.
pub const TABLE: &str = "web";

/// How often the long view is written, in seconds.
const LONG_EVERY: i64 = 900;

/// The page. Everything it needs comes from the same directory.
const ASSETS: &[(&str, &[u8])] = &[
    ("index.html", include_bytes!("../assets/web/index.html")),
    ("app.css", include_bytes!("../assets/web/app.css")),
    ("app.js", include_bytes!("../assets/web/app.js")),
    ("scene.js", include_bytes!("../assets/web/scene.js")),
    ("axiom.js", include_bytes!("../assets/web/axiom.js")),
    ("backups.js", include_bytes!("../assets/web/backups.js")),
    ("databases.js", include_bytes!("../assets/web/databases.js")),
    ("server.js", include_bytes!("../assets/web/server.js")),
    ("space.js", include_bytes!("../assets/web/space.js")),
    ("world.js", include_bytes!("../assets/web/world.js")),
    ("world.json", include_bytes!("../assets/web/world.json")),
    ("safety.js", include_bytes!("../assets/web/safety.js")),
    ("trouble.js", include_bytes!("../assets/web/trouble.js")),
    ("lang.js", include_bytes!("../assets/web/lang.js")),
    ("resources.js", include_bytes!("../assets/web/resources.js")),
    ("service.js", include_bytes!("../assets/web/service.js")),
    ("live.js", include_bytes!("../assets/web/live.js")),
    ("wish.js", include_bytes!("../assets/web/wish.js")),
    ("week.js", include_bytes!("../assets/web/week.js")),
    (
        "app.webmanifest",
        include_bytes!("../assets/web/app.webmanifest"),
    ),
    ("favicon.svg", include_bytes!("../assets/logo/favicon.svg")),
    ("icon-192.png", include_bytes!("../assets/web/icon-192.png")),
    ("icon-512.png", include_bytes!("../assets/web/icon-512.png")),
    (
        "icon-maskable.png",
        include_bytes!("../assets/web/icon-maskable.png"),
    ),
    ("title.woff2", include_bytes!("../assets/web/title.woff2")),
    ("text.woff2", include_bytes!("../assets/web/text.woff2")),
];

/// The table `[web]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    /// The host name of the page (for the second lock).
    pub host: Option<String>,
    /// Days a browser stays unlocked.
    pub unlock_days: i64,
    /// The Compose project of the reverse proxy.
    pub proxy: String,
    /// Folders with the access logs of Caddy (`*-access.log`).
    pub caddy_logs: Vec<PathBuf>,
    /// What else counts as home: addresses, networks or files with them.
    pub home: Vec<String>,
    /// Address → name of a known device.
    pub devices: BTreeMap<String, String>,
    /// Name of an access log → Compose project, where they differ.
    pub logs: BTreeMap<String, String>,
    /// Whether the list of countries is fetched (V-340).
    pub countries: bool,
    /// The TCP ports that shall be open from outside (V-346).
    pub ports: Option<Vec<u16>>,
    /// Megabits a second of the internet line, down and up (V-676).
    pub line: [Option<u32>; 2],
}

fn names(section: &toml::Table, key: &str, shown: &str) -> Result<BTreeMap<String, String>> {
    let bad = || {
        Error::config(format!(
            "{shown}: web.{key} must be a table of texts, such as {{ name = \"value\" }}."
        ))
    };
    let Some(value) = section.get(key) else {
        return Ok(BTreeMap::new());
    };
    value
        .as_table()
        .ok_or_else(bad)?
        .iter()
        .map(|(k, v)| {
            v.as_str()
                .filter(|v| !v.is_empty() && v.len() <= 60)
                .map(|v| (k.clone(), v.to_owned()))
                .ok_or_else(bad)
        })
        .collect()
}

/// The list `ports`; `None` if it is not set.
fn ports(section: &toml::Table, shown: &str) -> Result<Option<Vec<u16>>> {
    let Some(value) = section.get("ports") else {
        return Ok(None);
    };
    let port = |p: &toml::Value| u16::try_from(p.as_integer()?).ok().filter(|p| *p > 0);
    value
        .as_array()
        .and_then(|list| list.iter().map(port).collect::<Option<Vec<u16>>>())
        .map(Some)
        .ok_or_else(|| {
            Error::config(format!(
                "{shown}: web: ports must be a list of port numbers."
            ))
        })
}

/// The speed of the line, down and up.
fn line(section: &toml::Table, shown: &str) -> Result<[Option<u32>; 2]> {
    Ok([
        speed(section, "line_down_mbit", shown)?,
        speed(section, "line_up_mbit", shown)?,
    ])
}

/// A speed of the line in megabits a second; `None` if it is not set.
fn speed(section: &toml::Table, key: &str, shown: &str) -> Result<Option<u32>> {
    let Some(value) = section.get(key) else {
        return Ok(None);
    };
    value
        .as_integer()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (1..=1_000_000).contains(n))
        .map(Some)
        .ok_or_else(|| {
            Error::config(format!(
                "{shown}: web: {key} must be a whole number of megabits a second."
            ))
        })
}

/// The keys of `[web]`.
const KEYS: [&str; 12] = [
    "line_down_mbit",
    "line_up_mbit",
    "ports",
    "countries",
    "home",
    "enabled",
    "host",
    "unlock_days",
    "proxy",
    "caddy_logs",
    "devices",
    "logs",
];

/// Reads `[web]`. Without the table the cockpit is off.
///
/// # Errors
/// Configuration error (exit 3) naming the first problem.
pub fn settings(table: &toml::Table, shown: &str) -> Result<Settings> {
    let bad = |what: &str| Error::config(format!("{shown}: web: {what}"));
    let Some(section) = table.get(TABLE) else {
        return Ok(Settings::default());
    };
    let section = section
        .as_table()
        .ok_or_else(|| bad("must be a table [web]."))?;
    if let Some(key) = section.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(bad(&format!("unknown key {key}.")));
    }
    let enabled = match section.get("enabled") {
        None => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| bad("enabled must be true or false."))?,
    };
    let countries = match section.get("countries") {
        None => true,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| bad("countries must be true or false."))?,
    };
    let host = match section.get("host") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .filter(|v| {
                    !v.is_empty()
                        && v.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b".-:".contains(&b)
                        })
                })
                .ok_or_else(|| bad("host must be a host name, without https://."))?
                .to_owned(),
        ),
    };
    let unlock_days = match section.get("unlock_days") {
        None => 7,
        Some(value) => value
            .as_integer()
            .filter(|d| (1..=90).contains(d))
            .ok_or_else(|| bad("unlock_days must be a number from 1 to 90."))?,
    };
    let proxy = match section.get("proxy") {
        None => "caddy".to_owned(),
        Some(value) => value
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| bad("proxy must be the name of a Compose project."))?
            .to_owned(),
    };
    let mut caddy_logs = Vec::new();
    if let Some(list) = section.get("caddy_logs") {
        let list = list
            .as_array()
            .ok_or_else(|| bad("caddy_logs must be a list of folders."))?;
        for item in list {
            let folder = item
                .as_str()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && !p.components().any(|c| c == Component::ParentDir))
                .ok_or_else(|| bad("caddy_logs must hold absolute paths without '..'."))?;
            caddy_logs.push(folder);
        }
    }
    let mut home = Vec::new();
    if let Some(list) = section.get("home") {
        for item in list.as_array().ok_or_else(|| bad("home must be a list."))? {
            let entry = item
                .as_str()
                .filter(|e| e.starts_with('/') || place::network(e).is_some())
                .ok_or_else(|| {
                    bad("home must hold addresses, networks or absolute paths of files.")
                })?;
            home.push(entry.to_owned());
        }
    }
    let devices = names(section, "devices", shown)?;
    if let Some(ip) = devices
        .keys()
        .find(|ip| ip.parse::<std::net::IpAddr>().is_err())
    {
        return Err(bad(&format!("devices: {ip} is no IP address.")));
    }
    Ok(Settings {
        enabled,
        host,
        unlock_days,
        proxy,
        caddy_logs,
        home,
        devices,
        logs: names(section, "logs", shown)?,
        countries,
        ports: ports(section, shown)?,
        line: line(section, shown)?,
    })
}

/// [`settings`] of the installed `config.toml`.
///
/// # Errors
/// The file cannot be read or `[web]` is not usable.
pub fn settings_of(paths: &Paths) -> Result<Settings> {
    let table = crate::lists::read_config(paths)?;
    settings(
        &table,
        &crate::lists::config_file(paths).display().to_string(),
    )
}

/// Whether the cockpit is on; an unusable file counts as off (the units are
/// written before the configuration is complete).
#[must_use]
pub fn enabled(paths: &Paths) -> bool {
    settings_of(paths).is_ok_and(|s| s.enabled)
}

/// Where the page and its data lie (`/var/lib/axiom/web`).
#[must_use]
pub fn dir(paths: &Paths) -> PathBuf {
    paths.state_dir().join("web")
}

/// Fetches a public text and hands it over line by line.
pub type Fetch<'a> = &'a dyn Fn(&str, &mut dyn FnMut(&str)) -> Result<()>;

/// The [`Fetch`] of the real world.
///
/// # Errors
/// No connection, a status other than 200, or a text that is no UTF-8.
pub fn fetch(url: &str, take: &mut dyn FnMut(&str)) -> Result<()> {
    use std::io::BufRead as _;
    let request = crate::notify::agent(Duration::from_mins(5)).get(url);
    let mut answer = crate::notify::stay_encrypted(request, url)
        .call()
        .map_err(|e| Error::failure(crate::notify::reason(e)))?;
    let status = answer.status().as_u16();
    if status != 200 {
        return Err(Error::failure(format!("HTTP {status}")));
    }
    let body = answer.body_mut().with_config().limit(1 << 28).reader();
    for line in std::io::BufReader::new(body).lines() {
        take(&line?);
    }
    Ok(())
}

/// What an update reads.
pub struct Env<'a> {
    pub paths: &'a Paths,
    pub runner: &'a dyn Runner,
    pub logger: &'a Logger,
    pub history: Option<&'a History>,
    pub settings: &'a Settings,
    pub hostname: &'a str,
    pub now: i64,
    pub zone: &'a TimeZone,
    pub fetch: Fetch<'a>,
}

/// The web server runs as another user: the directory and its files are
/// readable, the state directory above them stays closed.
fn write_public(file: &Path, data: &[u8]) -> Result<()> {
    if fs::read(file).is_ok_and(|current| current == data) {
        return Ok(());
    }
    fsutil::write_atomic(file, data, 0o644)
}

/// The services of the cockpit run on after an update of AXIOM; the first
/// run of the new version starts them anew. Sessions stay.
fn renew_gate(env: &Env<'_>, store: &store::Store) -> Result<()> {
    let version = crate::version();
    if !gate::in_use(env.paths) || store.get("gate").as_deref() == Some(version) {
        return Ok(());
    }
    let command = Command::new(
        "systemctl",
        &[
            "try-restart",
            "axiom-feed.service",
            "axiom-gate.service",
            "axiom-count.service",
        ],
        Duration::from_secs(30),
    );
    if !env.runner.run(&command).is_ok_and(|out| out.success()) {
        env.logger.warn(
            "The services of the cockpit were not started anew; run 'axiom setup --enable-timers'.",
        );
    }
    store.put("gate", version)
}

/// So long a run packs old days; the next one goes on.
const PACKING: Duration = Duration::from_secs(10);

/// Written by the second lock while a page is open and visible, in its run
/// folder; `WAKE` when somebody opens one after a pause.
pub(crate) const LOOK: &str = "look";
pub(crate) const WAKE: &str = "wake";
/// Written while the page shows one minute of the resources (V-574).
pub(crate) const FINE: &str = "fine";
/// So long after the last sign somebody still looks, in seconds.
pub(crate) const LOOKED: u64 = 90;
/// Without anybody looking the page is made this often, in seconds.
const PAGE_EVERY: i64 = 600;
const PAGE_MADE: &str = "page-made";

/// So long the finest values go on after the page last asked for them.
const FINE_FOR: u64 = 120;

/// Whether somebody has a page open and visible.
pub(crate) fn looked(paths: &Paths, now: i64) -> bool {
    signed(paths, now, LOOK, LOOKED)
}

/// Seconds between two readings of the values for the page (V-574).
pub(crate) fn pace(paths: &Paths, now: i64) -> i64 {
    if !looked(paths, now) {
        seconds::EVERY
    } else if signed(paths, now, FINE, FINE_FOR) {
        1
    } else {
        3
    }
}

/// Whether the second lock wrote `file` in the last `within` seconds.
fn signed(paths: &Paths, now: i64, file: &str, within: u64) -> bool {
    fs::metadata(paths.root().join("run/axiom-gate").join(file))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|at| i64::try_from(at.as_secs()).ok())
        .is_some_and(|at| now - at < within.cast_signed())
}

/// Whether this run writes the long view. It changes slowly and grows for
/// years; a new program writes it at once, it may read the history
/// differently.
fn long_due(env: &Env<'_>, dir: &Path, store: &store::Store) -> bool {
    let same = store.get("long-by").as_deref() == Some(env!("CARGO_PKG_VERSION"));
    let last = store
        .get("long")
        .filter(|_| same)
        .and_then(|t| t.parse::<i64>().ok());
    !dir.join("long.json").exists()
        || !dir.join("res-long.json").exists()
        || last.is_none_or(|t| !(0..LONG_EVERY).contains(&(env.now - t)))
}

/// Whether this run makes the page: at a terminal, without a second lock
/// (nobody can tell then), while somebody looks, during a night or another
/// maintenance run (V-571), after an update and else every ten minutes.
fn page_due(env: &Env<'_>, dir: &Path, store: &store::Store, asked: bool) -> bool {
    if asked || !gate::in_use(env.paths) || !dir.join("data.json").exists() {
        return true;
    }
    looked(env.paths, env.now)
        || crate::watch::running(env.paths, env.now).is_some()
        || store.get(PAGE_MADE).is_none_or(|made| {
            let (at, version) = made.split_once(' ').unwrap_or_default();
            version != env!("CARGO_PKG_VERSION")
                || at
                    .parse::<i64>()
                    .is_ok_and(|at| !(0..PAGE_EVERY).contains(&(env.now - at)))
        })
}

/// Whether somebody opened the page after a pause and it was not made since.
fn woken(paths: &Paths, store: &store::Store, now: i64) -> bool {
    let Some(at) = fs::metadata(paths.root().join("run/axiom-gate").join(WAKE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|at| i64::try_from(at.as_secs()).ok())
    else {
        return false;
    };
    looked(paths, now)
        && store.get(PAGE_MADE).is_none_or(|made| {
            made.split_once(' ')
                .and_then(|(made, _)| made.parse::<i64>().ok())
                .is_none_or(|made| made < at)
        })
}

/// [`woken`] for a run that does not hold the database yet.
pub(crate) fn waited_for(paths: &Paths, now: i64) -> bool {
    store::Store::open(&paths.state_dir().join("web.db"))
        .is_ok_and(|store| woken(paths, &store, now))
}

/// Writes the files the page reads.
fn write_page(
    env: &Env<'_>,
    store: &store::Store,
    dir: &Path,
    seen: &view::Seen<'_>,
    watch: &mut Stopwatch,
) -> Result<()> {
    let data = view::build(env, store, seen, &mut |part| watch.lap(part))?;
    let near = resources::near(env, store, seen.found)?;
    // V-630: first, the page loads it as soon as `data.json` is new.
    write_public(&dir.join("res.json"), near.to_string().as_bytes())?;
    watch.lap("resources data");
    write_public(&dir.join("data.json"), data.to_string().as_bytes())?;
    watch.lap("page data");
    store.put(
        PAGE_MADE,
        &format!("{} {}", env.now, env!("CARGO_PKG_VERSION")),
    )
}

/// Says at a terminal how long each part of a job took.
struct Stopwatch {
    last: std::time::Instant,
    shown: bool,
}

impl Stopwatch {
    fn new() -> Self {
        Self {
            last: std::time::Instant::now(),
            shown: std::io::IsTerminal::is_terminal(&std::io::stdout()),
        }
    }

    fn lap(&mut self, part: &str) {
        if self.shown {
            println!("{:>7.2} s  {part}", self.last.elapsed().as_secs_f64());
        }
        self.last = std::time::Instant::now();
    }
}

/// Measures, reads the access logs and writes page and data.
///
/// # Errors
/// The directory, the database or a file cannot be written. A source that
/// cannot be read is only missing in the data.
pub fn update(env: &Env<'_>) -> Result<()> {
    // At a terminal, what each part took.
    let mut watch = Stopwatch::new();
    let dir = dir(env.paths);
    fsutil::create_private_dir(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))
        .map_err(|e| Error::failure(format!("cannot open {}: {e}", dir.display())))?;
    for (name, data) in ASSETS {
        write_public(&dir.join(name), data)?;
    }
    let store = store::Store::open(&env.paths.state_dir().join("web.db"))?;
    let found = stacks::read(env);
    watch.lap("containers");
    let places = place::read(env);
    let land = country::read(env);
    let log = caddy::follow(env, &store, &found, &places)?;
    watch.lap("places and access logs");
    let outside = outside::record(env, &store, &found, &places, land.as_ref())?;
    watch.lap("outside");
    let seen = view::Seen {
        found: &found,
        log: &log,
        places: &places,
        land: land.as_ref(),
        outside,
    };
    // V-629: somebody who just opened the page gets it first, with what was
    // measured a minute ago at the most; this run's values follow.
    let first = woken(env.paths, &store, env.now);
    if first {
        store.summarize(env.now, env.zone, true)?;
        write_page(env, &store, &dir, &seen, &mut watch)?;
    }
    sample::record(env, &store, &found)?;
    procs::record(env, &store)?;
    databases::record(env, &store, &found)?;
    databases::count(env, &store, &found)?;
    load::record(env, &store, &found)?;
    server::record(env, &store, &found)?;
    watch.lap("measurements and databases");
    // Both say what this run writes; the sums per day of the curves are only
    // needed for that, and writing them every minute costs gigabytes a day.
    let page = !first && page_due(env, &dir, &store, watch.shown);
    let weeks = long_due(env, &dir, &store);
    if !first || weeks {
        store.summarize(env.now, env.zone, page || weeks)?;
    }
    // After the sums per day: it adds to them.
    rotated::read(env, &store, &found, &places)?;
    let begin = std::time::Instant::now();
    while let Some(day) = pack::tidy(&store, env.now)? {
        search::forget(env.paths, day)?;
        if begin.elapsed() > PACKING {
            break;
        }
    }
    pack::anonymize(&store, env.now)?;
    search::export(env, &store)?;
    watch.lap("sums, packing, search");
    own::record(env, &store)?;
    safety::record(env, &store, &places)?;
    space::forget_names(env, &store)?;
    trouble::record(env, &store)?;
    feed::keep(
        env.paths,
        &feed::Sources {
            places: places.clone(),
            logs: log.stacks.clone(),
            containers: found
                .details
                .iter()
                .filter(|(_, d)| d.pid > 0)
                .map(|(n, d)| (n.clone(), (d.pid, d.host_network)))
                .collect(),
            members: raid::members(&raid::read(env, &raid::found(env))),
        },
    )?;
    renew_gate(env, &store)?;
    watch.lap("safety, trouble, feed");
    // V-536: the page is the expensive part and only for somebody who looks.
    if page {
        write_page(env, &store, &dir, &seen, &mut watch)?;
    }
    // The long view changes slowly and grows for years: a file of its own.
    // A new program writes it at once: it may read the history differently.
    if weeks {
        let history = view::long(env, &store)?;
        write_public(&dir.join("long.json"), history.to_string().as_bytes())?;
        let far = resources::far(env, &store)?;
        write_public(&dir.join("res-long.json"), far.to_string().as_bytes())?;
        store.put("long", &env.now.to_string())?;
        store.put("long-by", env!("CARGO_PKG_VERSION"))?;
    }
    // Last, because it can take a minute: the page is written already.
    country::renew(env, &store)
}

/// What happened in the cockpit and is told by message, one line each.
///
/// # Errors
/// The database cannot be read or written.
pub fn gate_news(paths: &Paths) -> Result<String> {
    let file = paths.state_dir().join("web.db");
    if !file.exists() {
        return Ok(String::new());
    }
    safety::news(&store::Store::open(&file)?)
}

/// `axiom web space` (V-341): who uses the space, once a night. A job of its
/// own, because the walk over the disks takes minutes.
///
/// # Errors
/// See [`space::measure`].
pub fn measure_space(env: &Env<'_>) -> Result<()> {
    let store = store::Store::open(&env.paths.state_dir().join("web.db"))?;
    space::measure(env, &store)
}

#[cfg(test)]
mod tests;
