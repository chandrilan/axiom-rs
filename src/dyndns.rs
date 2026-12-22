//! `axiom dyndns update [--force]` and `axiom dyndns status`: the `DynDNS`
//! update of the configured hosts. A cheap check of the local addresses runs
//! first ([`Dyndns::update`]); the full run follows only when needed.
//!
//! * Every configured host is updated. IPv4 and IPv6 are independent: a
//!   family that cannot be determined is left out of the request. A missing
//!   IPv6 is no problem; a missing IPv4 is.
//! * Only a validated public address is ever sent. Network, API,
//!   authentication and answer errors are failures and never count as an
//!   address change.
//! * The dependent actions (Caddy `remote_ip` file, `LiveKit` node IP) run
//!   only when the provider confirmed the first host in this run. A deferred or
//!   failed action repeats by itself after the waiting time.
//! * Credentials reach curl on standard input, never as arguments.

mod actions;
pub mod addr;

use crate::aio::State;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, Output, run_or_stop};
use crate::fsutil;
use crate::job::Env;
use crate::lock::{Locks, Mode};
use crate::monitor::checks::{RunKind, inspect_run_marker_at};
use crate::notify::{Level, Why};
use addr::{valid_ipv4, valid_ipv6};
use serde_json::json;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::time::Duration;

/// Consecutive failed full runs before an alert.
const ALERT_AFTER: u32 = 3;
/// Seconds after boot in which a run is skipped: the network is not up yet.
const BOOT_GRACE: i64 = 120;
/// After a failed full run the next try waits this long (an address change
/// does not wait).
const RETRY_AFTER: i64 = 240;
const IPV4_URLS: [&str; 4] = [
    "https://ipv4.icanhazip.com",
    "https://api4.ipify.org",
    "https://checkip.amazonaws.com",
    "https://v4.ident.me",
];
const IPV6_URLS: [&str; 3] = [
    "https://ipv6.icanhazip.com",
    "https://api6.ipify.org",
    "https://v6.ident.me",
];
/// Default of `DYNDNS_UPDATE_URL`; any provider with the dyndns2 protocol works.
const UPDATE_URL: &str = "https://dyndns.inwx.com/nic/update";
/// Default of `DYNDNS_ROUTER`.
const ROUTER: &str = "fritz.box";
/// `DYNDNS_ROUTER`: ask no router. A word, because an empty value means the
/// default, and `config sync` writes empty values.
const NO_ROUTER: &str = "off";
const UPNP_BODY: &str = r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:GetExternalIPAddress xmlns:u="urn:schemas-upnp-org:service:WANIPConnection:1"/></s:Body></s:Envelope>"#;
/// Curl failures of an unreachable service: no event on their own.
const CURL_EXPECTED: [i32; 7] = [6, 7, 22, 28, 35, 52, 56];

/// One host; empty fields are unset.
#[derive(Clone, Debug, Default)]
pub struct Host {
    pub id: String,
    pub user: String,
    pub password: String,
    pub hostname: String,
}

/// The `DynDNS` settings of the configuration.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// In fixed order: the first one confirms the dependent actions.
    pub hosts: Vec<Host>,
    /// The server's own host name (`HOSTNAME`).
    pub own_hostname: String,
    /// `DYNDNS_UPDATE_URL`; empty: the default.
    pub update_url: String,
    /// `DYNDNS_ROUTER`; empty: the default.
    pub router: String,
    pub caddy_file: String,
    pub livekit_env: String,
    pub livekit_compose: String,
}

impl Settings {
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        let text = |key: &str| config.text(key).unwrap_or_default().to_owned();
        Self {
            hosts: config
                .dyndns()
                .iter()
                .map(|host| Host {
                    id: host.name.clone(),
                    user: host.user.clone(),
                    password: host.password.clone(),
                    hostname: host.hostname.clone(),
                })
                .collect(),
            own_hostname: text("HOSTNAME"),
            update_url: text("DYNDNS_UPDATE_URL"),
            router: text("DYNDNS_ROUTER"),
            caddy_file: text("CADDY_EXTRA_CONF"),
            livekit_env: text("LIVEKIT_ENV_FILE"),
            livekit_compose: text("LIVEKIT_COMPOSE_FILE"),
        }
    }

    fn update_url(&self) -> &str {
        if self.update_url.is_empty() {
            UPDATE_URL
        } else {
            &self.update_url
        }
    }

    /// `UPnP` address that tells the public IPv4 address, if a router is asked.
    fn router_url(&self) -> Option<String> {
        let router = match self.router.as_str() {
            NO_ROUTER => return None,
            "" => ROUTER,
            other => other,
        };
        Some(format!("http://{router}:49000/igdupnp/control/WANIPConn1"))
    }
}

/// The result of one update.
enum Update {
    NotConfigured,
    Confirmed(&'static str),
    Failed(String),
}

/// The cheap reading and the result of the last full run (`dyndns-quick`).
#[derive(Debug, Default)]
struct Quick {
    ip4: String,
    ip6: String,
    ok: bool,
    full_at: i64,
}

fn epoch(text: &str) -> Option<i64> {
    (!text.is_empty() && text.len() <= 12 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// A regular file's content, `None` for a missing file or a link.
/// The problem counters of the state file: `fail.<check>=<runs in a row>`.
/// An IPv6 failure is no problem any more.
fn fails(text: &str) -> impl Iterator<Item = (&str, u32)> {
    crate::kv::pairs(text).filter_map(|(key, value)| {
        let name = key.strip_prefix("fail.")?;
        let valid_name = (1..=40).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b':' || b == b'-');
        let valid_value =
            (1..=6).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit());
        (valid_name && valid_value && name != "ip6")
            .then(|| (name, value.parse().unwrap_or(u32::MAX)))
    })
}

/// Everything one `DynDNS` run owns.
pub struct Dyndns<'a> {
    env: &'a Env<'a>,
    settings: &'a Settings,
    locks: &'a Locks,
    sleep: &'a dyn Fn(Duration),
    has_docker: bool,
    fails: BTreeMap<String, u32>,
    /// Key → `true` if judged ok in this run.
    seen: BTreeMap<String, bool>,
    reasons: BTreeMap<String, String>,
    ipv4: String,
    ipv6: String,
    ran: bool,
    deferred: bool,
}

impl<'a> Dyndns<'a> {
    #[must_use]
    pub fn new(
        env: &'a Env<'a>,
        settings: &'a Settings,
        locks: &'a Locks,
        sleep: &'a dyn Fn(Duration),
        has_docker: bool,
    ) -> Self {
        Self {
            env,
            settings,
            locks,
            sleep,
            has_docker,
            fails: BTreeMap::new(),
            seen: BTreeMap::new(),
            reasons: BTreeMap::new(),
            ipv4: String::new(),
            ipv6: String::new(),
            ran: false,
            deferred: false,
        }
    }

    fn state_file(&self) -> std::path::PathBuf {
        self.env.paths.state_dir().join("dyndns-state")
    }

    fn quick_file(&self) -> std::path::PathBuf {
        self.env.paths.state_dir().join("dyndns-quick")
    }

    fn probe(&self, command: &Command, expected: &[i32]) -> Output {
        run_or_stop(
            self.env.runner,
            self.env.logger,
            command,
            LogOptions {
                expected,
                quiet_ok: true,
            },
        )
    }

    // --- addresses -------------------------------------------------------

    /// Asks the address services one after the other; the first valid
    /// address wins. Only the last failed attempt is reported at full
    /// volume: a service that is down while the next one answers is no news.
    fn fetch_ip(&self, version: u8) -> Option<String> {
        let urls: &[&str] = if version == 4 { &IPV4_URLS } else { &IPV6_URLS };
        let family = if version == 4 { "-4" } else { "-6" };
        let mut unusable = String::new();
        for (index, url) in urls.iter().enumerate() {
            let last = index + 1 == urls.len();
            let mut args = vec![family, "--silent"];
            if last {
                args.push("--show-error");
            }
            args.extend(["--fail", "--connect-timeout", "10", "--max-time", "20", url]);
            let command = Command::new("curl", &args, Duration::from_secs(30));
            let expected: &[i32] = if last { &[] } else { &CURL_EXPECTED };
            let output = self.probe(&command, expected);
            if !output.success() {
                continue;
            }
            let value: String = output
                .stdout
                .bytes()
                .take(100)
                .map(char::from)
                .filter(|c| !c.is_whitespace())
                .collect();
            let valid = if version == 4 {
                valid_ipv4(&value)
            } else {
                valid_ipv6(&value)
            };
            if valid {
                return Some(value);
            }
            unusable = value
                .chars()
                .take(60)
                .map(|c| {
                    if c.is_ascii_graphic() || c == ' ' {
                        c
                    } else {
                        '?'
                    }
                })
                .collect();
            self.env.logger.debug(&format!(
                "An IPv{version} address service returned something unusable (answer: {unusable})."
            ));
        }
        if !unusable.is_empty() {
            self.env.logger.info(&format!(
                "No IPv{version} service returned a public address (last unusable answer: {unusable})."
            ));
        }
        None
    }

    /// The global IPv6 addresses of this host (no temporary, deprecated or
    /// tentative ones), sorted and joined by commas; empty if unknown.
    fn quick_ipv6(&self) -> String {
        let command = Command::new(
            "ip",
            &["-j", "-6", "addr", "show", "scope", "global"],
            Duration::from_secs(15),
        );
        let output = self.probe(&command, &[]);
        if !output.success() {
            return String::new();
        }
        match parse_global_ipv6(&output.stdout) {
            Ok(found) => found.join(","),
            Err(reason) => {
                self.env.logger.warn(&format!(
                    "The output of ip -j has an unknown format ({reason}); the IPv6 addresses are unknown. Update AXIOM or iproute2."
                ));
                String::new()
            }
        }
    }

    /// The public IPv4 address as the router reports it by `UPnP`; empty if
    /// unknown. An unreachable router is no event: this runs every minute.
    /// Without a router the first address service that answers is asked.
    fn quick_ipv4(&self) -> String {
        let Some(url) = self.settings.router_url() else {
            return self.fetch_ip(4).unwrap_or_default();
        };
        let command = Command::new(
            "curl",
            &[
                "--silent",
                "--fail",
                "--connect-timeout",
                "3",
                "--max-time",
                "5",
                &url,
                "-H",
                "Content-Type: text/xml; charset=\"utf-8\"",
                "-H",
                "SoapAction: urn:schemas-upnp-org:service:WANIPConnection:1#GetExternalIPAddress",
                "-d",
                UPNP_BODY,
            ],
            Duration::from_secs(15),
        );
        let output = self.probe(&command, &CURL_EXPECTED);
        if !output.success() {
            return String::new();
        }
        let head: String = output.stdout.chars().take(2000).collect();
        let value = head
            .split_once("<NewExternalIPAddress>")
            .and_then(|(_, rest)| rest.split_once('<'))
            .map_or("", |(value, _)| value);
        if valid_ipv4(value) {
            value.to_owned()
        } else {
            String::new()
        }
    }

    // --- the provider ------------------------------------------------------------

    fn send_update(&self, host: &Host) -> Update {
        let id = &host.id;
        if host.user.is_empty() && host.password.is_empty() && host.hostname.is_empty() {
            return Update::NotConfigured;
        }
        if host.user.is_empty() || host.password.is_empty() || host.hostname.is_empty() {
            return Update::Failed(format!(
                "the DynDNS settings of {id} are incomplete (user, password and hostname are needed)"
            ));
        }
        let credentials = format!("{}{}", host.user, host.password);
        if credentials.contains('\n') || credentials.contains('\r') {
            return Update::Failed(format!(
                "the DynDNS credentials of {id} contain a line break"
            ));
        }
        if !host
            .hostname
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            return Update::Failed(format!(
                "the DynDNS hostname of {id} has characters that a host name does not have"
            ));
        }
        let mut url = format!("{}?hostname={}", self.settings.update_url(), host.hostname);
        if !self.ipv4.is_empty() {
            url.push_str("&myip=");
            url.push_str(&self.ipv4);
        }
        if !self.ipv6.is_empty() {
            url.push_str("&myipv6=");
            url.push_str(&self.ipv6);
        }
        let escaped = format!("{}:{}", host.user, host.password)
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let mut command = Command::new(
            "curl",
            &[
                "--silent",
                "--show-error",
                "--connect-timeout",
                "10",
                "--max-time",
                "30",
                "--config",
                "-",
            ],
            Duration::from_secs(45),
        )
        .stdin(format!("user = \"{escaped}\"\nurl = \"{url}\"\n"));
        command.kill_after = Duration::from_secs(10);
        // Not logged: the command line and the answer may carry credentials.
        let output = crate::exec::or_stop(self.env.runner.run(&command));
        if !output.success() {
            return Update::Failed(format!(
                "the DynDNS request for {id} failed (curl status {})",
                output.status_number()
            ));
        }
        let first: String = output
            .stdout
            .bytes()
            .take(200)
            .map(char::from)
            .collect::<String>()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    c
                } else {
                    '?'
                }
            })
            .collect();
        let response = self.env.logger.redactor().apply(&first);
        match response.split(' ').next().unwrap_or_default() {
            "good" => Update::Confirmed("good"),
            "nochg" => Update::Confirmed("nochg"),
            _ => Update::Failed(format!(
                "the DynDNS provider rejected the update for {id}: {}",
                if response.is_empty() {
                    "empty answer"
                } else {
                    &response
                }
            )),
        }
    }

    // --- bookkeeping of problems ------------------------------------------

    fn load_state(&mut self) {
        self.fails.clear();
        let Some(text) = crate::kv::read(&self.state_file()) else {
            return;
        };
        self.fails
            .extend(fails(&text).map(|(name, count)| (name.to_owned(), count)));
    }

    fn save_state(&self) {
        let mut text = format!("format=1\nlast_run={}\n", self.env.now);
        for (key, count) in &self.fails {
            if *count > 0 {
                let _ = writeln!(text, "fail.{key}={count}");
            }
        }
        if fsutil::write_atomic(&self.state_file(), text.as_bytes(), 0o600).is_err() {
            self.env.logger.warn("Cannot write the DynDNS state file.");
        }
    }

    fn ok(&mut self, key: &str) {
        self.seen.insert(key.to_owned(), true);
    }

    fn fail(&mut self, key: &str, reason: &str) {
        self.seen.insert(key.to_owned(), false);
        self.reasons.insert(key.to_owned(), reason.to_owned());
        self.env.logger.warn(&format!("DynDNS: {reason}"));
    }

    /// Counts failures, alerts once when a problem reaches [`ALERT_AFTER`]
    /// runs in a row, reports the recovery once. `true` if any problem
    /// occurred in this run.
    fn evaluate(&mut self) -> bool {
        let (mut problems, mut alert, mut recovered) = (false, String::new(), String::new());
        let mut alerting: Vec<String> = Vec::new();
        for (key, ok) in &self.seen {
            if *ok {
                if self.fails.get(key).copied().unwrap_or(0) >= ALERT_AFTER {
                    let _ = writeln!(recovered, "{key} is working again");
                }
                self.fails.remove(key);
            } else {
                problems = true;
                let count = self.fails.get(key).copied().unwrap_or(0) + 1;
                self.fails.insert(key.clone(), count);
                if count == ALERT_AFTER {
                    let reason = self.reasons.get(key).map_or("", String::as_str);
                    let _ = writeln!(alert, "{reason} (failed in {count} runs in a row)");
                    alerting.push(key.clone());
                }
            }
        }
        if !alert.is_empty() {
            let mut evidence = crate::record::Evidence::begin(
                "DynDNS keeps failing",
                self.env.logger.run_id().as_str(),
            );
            evidence.add_text("problems", &alert);
            let raised =
                self.env
                    .recorder()
                    .raise("dyndns", "DynDNS keeps failing", Some(evidence), None);
            let channel = self.env.notify.notify(
                Level::Alert(Why::ServiceDown),
                "AXIOM DynDNS has a problem",
                &format!("{alert}{}", raised.note()),
                None,
            );
            // Nobody got it (V-116): the next run reaches the threshold
            // again and says it again, instead of never.
            if channel == crate::notify::Channel::None {
                for key in alerting {
                    self.fails.insert(key, ALERT_AFTER - 1);
                }
            }
        }
        if !recovered.is_empty() {
            self.env
                .notify
                .notify(Level::Info, "AXIOM DynDNS recovered", &recovered, None);
        }
        problems
    }

    /// `Some(reason)` if maintenance or AIO activity must not be disturbed.
    fn actions_blocked(&self) -> Option<String> {
        let marker = inspect_run_marker_at(self.env.paths);
        match marker.kind {
            RunKind::Active => {
                return Some(format!("a maintenance run is active ({})", marker.detail));
            }
            RunKind::Stale => {
                return Some(
                    "an unfinished run is left over and recovery has not resolved it".to_owned(),
                );
            }
            RunKind::None => {}
        }
        if self.has_docker {
            let state = self.env.inspect_aio().state;
            if matches!(state, State::Busy | State::Restore) {
                return Some(format!("Nextcloud AIO reports {state}"));
            }
        }
        None
    }

    // --- the full run ------------------------------------------------------

    /// The full run. `Ok(false)`: finished with problems.
    #[allow(clippy::too_many_lines)]
    fn run(&mut self) -> Result<bool> {
        let Some(_lock) = self
            .locks
            .acquire("dyndns", Mode::Exclusive, Duration::ZERO)?
        else {
            self.env
                .logger
                .info("Another DynDNS run is active; this run will not start.");
            return Ok(true);
        };
        self.seen.clear();
        self.reasons.clear();
        self.ipv4.clear();
        self.ipv6.clear();
        self.load_state();
        if self
            .settings
            .hosts
            .iter()
            .all(|h| h.user.is_empty() && h.password.is_empty() && h.hostname.is_empty())
        {
            return Err(Error::config(
                "No DynDNS host is configured ([[dyndns]] in config.toml, [dyndns] in secrets.toml).",
            ));
        }
        self.ran = true;
        // The address families are independent: a missing one never keeps
        // the other from being sent.
        if let Some(address) = self.fetch_ip(4) {
            self.ipv4 = address;
            self.ok("ip4");
        } else {
            self.fail("ip4", "the public IPv4 address could not be determined");
        }
        if let Some(address) = self.fetch_ip(6) {
            self.ipv6 = address;
            self.ok("ip6");
        } else {
            self.env
                .logger
                .debug("No public IPv6 address determined; IPv4 is sent on its own.");
        }
        let mut changed = false;
        if !self.ipv4.is_empty() || !self.ipv6.is_empty() {
            let mut first_ok = false;
            for (index, host) in self.settings.hosts.iter().enumerate() {
                match self.send_update(host) {
                    Update::Confirmed(word) => {
                        let detail = format!("the DynDNS provider answered {word} for {}", host.id);
                        if word == "good" {
                            changed = true;
                            if let Some(history) = self.env.history {
                                history.record(
                                    self.env.logger,
                                    self.env.now,
                                    "ip",
                                    None,
                                    &[("st", json!("changed")), ("h", json!(host.id))],
                                );
                            }
                            self.env.logger.info(&crate::error::sentence(&detail));
                        } else {
                            self.env.logger.debug(&crate::error::sentence(&detail));
                        }
                        // The key keeps its old name: counters and history use it.
                        self.seen.insert(format!("inwx-{}", host.id), true);
                        first_ok |= index == 0;
                    }
                    Update::Failed(detail) => {
                        let key = format!("inwx-{}", host.id);
                        self.fail(&key, &detail);
                    }
                    Update::NotConfigured => self
                        .env
                        .logger
                        .debug(&format!("Host {} is not configured.", host.id)),
                }
            }
            if first_ok {
                if let Some(reason) = self.actions_blocked() {
                    self.env.logger.info(&format!(
                        "The dependent Caddy and LiveKit actions are deferred: {reason}."
                    ));
                    // Not finished: the next try after the waiting time
                    // applies them.
                    self.deferred = true;
                } else if self.has_docker {
                    self.action_caddy();
                    self.action_livekit();
                } else {
                    self.fail("caddy", "docker is not available for the dependent actions");
                }
            }
        }
        let families = [
            (!self.ipv4.is_empty()).then_some("IPv4"),
            (!self.ipv6.is_empty()).then_some("IPv6"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" and ");
        let problems = self.evaluate();
        self.save_state();
        if problems {
            self.env.logger.error("DynDNS finished with problems.");
            return Ok(false);
        }
        let families = if families.is_empty() {
            "no address"
        } else {
            &families
        };
        if changed {
            self.env
                .logger
                .info(&format!("DynDNS finished: {families} confirmed."));
        } else {
            self.env.logger.debug(&format!(
                "DynDNS finished: {families} confirmed (nothing changed)."
            ));
        }
        Ok(true)
    }

    fn read_quick(&self) -> Quick {
        let Some(text) = crate::kv::read(&self.quick_file()) else {
            return Quick::default();
        };
        Quick {
            ip4: crate::kv::field(&text, "ip4")
                .map(str::to_owned)
                .unwrap_or_default(),
            ip6: crate::kv::field(&text, "ip6")
                .map(str::to_owned)
                .unwrap_or_default(),
            ok: crate::kv::field(&text, "ok")
                .map(str::to_owned)
                .is_some_and(|v| v == "1"),
            full_at: crate::kv::field(&text, "full_at")
                .map(str::to_owned)
                .as_deref()
                .and_then(epoch)
                .unwrap_or(0),
        }
    }

    /// Records the time of a check that found nothing to do, so that `status`
    /// can tell "checked a minute ago" from "last full run".
    fn note_check(&self, saved: &Quick, now: i64) {
        let text = format!(
            "format=1\nip4={}\nip6={}\nok={}\nfull_at={}\nchecked_at={now}\n",
            saved.ip4,
            saved.ip6,
            u8::from(saved.ok),
            saved.full_at
        );
        // A failed write only makes the status show an older check time.
        let _ = fsutil::write_atomic(&self.quick_file(), text.as_bytes(), 0o600);
    }

    /// The job entry point (every minute or every five minutes, the tick
    /// decides). `Ok(false)`: the run finished with problems.
    ///
    /// # Errors
    /// Nothing is configured, or a lock could not be used.
    pub fn update(&mut self, force: bool) -> Result<bool> {
        let logger = self.env.logger;
        // Right after a boot the name resolution is not available yet and
        // every address lookup fails. The job runs again soon, so this run
        // is skipped without a problem entry or a state change.
        let uptime = fs::read_to_string(self.env.paths.proc_dir().join("uptime"))
            .ok()
            .and_then(|t| t.split_whitespace().next().map(str::to_owned))
            .and_then(|u| u.split('.').next().and_then(|s| s.parse::<i64>().ok()));
        if let Some(seconds) = uptime.filter(|s| *s < BOOT_GRACE) {
            logger.info(&format!(
                "DynDNS skips this run: the server booted {seconds} s ago and the network may not be ready."
            ));
            return Ok(true);
        }
        let now = self.env.now;
        let ip4 = Some(self.quick_ipv4())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "-".to_owned());
        let ip6 = Some(self.quick_ipv6())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "-".to_owned());
        if !force {
            let saved = self.read_quick();
            if ip4 == saved.ip4 && ip6 == saved.ip6 {
                if saved.ok && ip4 != "-" {
                    logger.debug("DynDNS: no address change seen.");
                    self.note_check(&saved, now);
                    return Ok(true);
                }
                if !saved.ok && saved.full_at <= now && now - saved.full_at < RETRY_AFTER {
                    logger.debug(&format!(
                        "DynDNS: the last run failed; the next try follows in {} s.",
                        RETRY_AFTER - (now - saved.full_at)
                    ));
                    self.note_check(&saved, now);
                    return Ok(true);
                }
            }
        }
        self.ran = false;
        self.deferred = false;
        let result = self.run();
        let finished = *result.as_ref().unwrap_or(&false);
        // The readings and the addresses sent must agree. After a prefix
        // change the IPv6 lookup can still fail or answer with the old
        // address; then the next try (after the waiting time) must not be
        // skipped.
        let sent6 = self.ipv6.to_ascii_lowercase();
        let mismatch6 =
            ip6 != "-" && (sent6.is_empty() || !format!(",{ip6},").contains(&format!(",{sent6},")));
        let mismatch4 = ip4 != "-" && self.ipv4 != ip4;
        if self.ran {
            let ok = finished && !self.deferred && !mismatch6 && !mismatch4;
            let text = format!(
                "format=1\nip4={ip4}\nip6={ip6}\nok={}\nfull_at={now}\nchecked_at={now}\n",
                u8::from(ok)
            );
            if fsutil::write_atomic(&self.quick_file(), text.as_bytes(), 0o600).is_err() {
                logger.warn("Cannot write the DynDNS check file.");
            }
        }
        result
    }
}

/// Read-only view for `axiom status` and `axiom dyndns status`. The
/// settings are only given with a loaded configuration.
pub fn status(
    paths: &crate::paths::Paths,
    now: i64,
    settings: Option<&Settings>,
    out: &mut dyn Write,
) {
    let file = paths.state_dir().join("dyndns-state");
    let text = crate::kv::read(&file);
    match text
        .as_deref()
        .and_then(|t| crate::kv::field(t, "last_run"))
        .and_then(epoch)
    {
        Some(last) => {
            // V-266: a run that finished while `status` was working is "now".
            let full = (now - last).max(0) / 60;
            let checked = crate::kv::read(&paths.state_dir().join("dyndns-quick"))
                .as_deref()
                .and_then(|t| crate::kv::field(t, "checked_at"))
                .and_then(epoch);
            if let Some(at) = checked {
                let _ = writeln!(
                    out,
                    "dyndns: last check {} min ago, last full run {full} min ago",
                    (now - at).max(0) / 60
                );
            } else {
                let _ = writeln!(out, "dyndns: last run {full} min ago");
            }
            let mut problems = 0;
            for (name, count) in fails(text.as_deref().unwrap_or_default()) {
                let _ = writeln!(out, "dyndns problem: {name} ({count} runs in a row)");
                problems += 1;
            }
            if problems == 0 {
                let _ = writeln!(out, "dyndns: no open problems");
            }
        }
        None => {
            let _ = writeln!(out, "dyndns: no run recorded");
        }
    }
    // An unconfigured LiveKit action is skipped silently on every run, so
    // the status says it; otherwise a changed address would never reach it.
    if let Some(settings) = settings
        && !settings.own_hostname.is_empty()
        && settings.livekit_env.is_empty()
        && settings.livekit_compose.is_empty()
    {
        let _ = writeln!(
            out,
            "dyndns: LiveKit node IP not managed (LIVEKIT_ENV_FILE and LIVEKIT_COMPOSE_FILE are empty)"
        );
    }
}

/// The global IPv6 addresses of `ip -j -6 addr show scope global` (no
/// temporary, deprecated or tentative ones), sorted.
///
/// # Errors
///
/// A text with the reason if the output is not the expected JSON array.
fn parse_global_ipv6(text: &str) -> std::result::Result<Vec<String>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
    let interfaces = root.as_array().ok_or("not a list")?;
    let mut found = Vec::new();
    for interface in interfaces {
        let infos = interface
            .get("addr_info")
            .and_then(serde_json::Value::as_array)
            .ok_or("an interface has no addr_info")?;
        for info in infos {
            // The kernel output ends every list with an empty object.
            let Some(local) = info.get("local").and_then(serde_json::Value::as_str) else {
                if info.as_object().is_some_and(serde_json::Map::is_empty) {
                    continue;
                }
                return Err("an address has no local field".to_owned());
            };
            let flag = |key: &str| info.get(key).and_then(serde_json::Value::as_bool) == Some(true);
            if flag("temporary") || flag("deprecated") || flag("tentative") {
                continue;
            }
            if valid_ipv6(local) {
                found.push(local.to_owned());
            }
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests;
