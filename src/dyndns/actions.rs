//! The dependent actions: the Caddy `remote_ip` file and the `LiveKit` node
//! address. Files are validated before they are activated and restored when
//! the activation fails.

use super::Dyndns;
use super::addr::{valid_ipv4, valid_ipv6};
use crate::exec::{Command, LogOptions, run_logged};
use crate::fsutil;
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

const CADDY_CONTAINER: &str = "caddy";
const CADDYFILE: &str = "/etc/caddy/Caddyfile";

/// A usable managed file: not a link, a regular file if it exists, and its
/// directory exists.
fn usable(path: &Path) -> bool {
    let dir_ok = path
        .parent()
        .is_some_and(|d| fs::metadata(d).is_ok_and(|m| m.is_dir()));
    let kind_ok = match fs::symlink_metadata(path) {
        Ok(meta) => meta.file_type().is_file(),
        Err(_) => true,
    };
    dir_ok && kind_ok
}

/// The file's text without trailing newlines (`$(<file)`), empty if absent.
fn current_text(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim_end_matches('\n')
        .to_owned()
}

/// The first line of the file that matches `pick` (kept when no new address
/// is known).
fn existing(path: &Path, pick: impl Fn(&str) -> Option<String>) -> String {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return String::new();
    };
    if !meta.file_type().is_file() {
        return String::new();
    }
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .find_map(pick)
        .unwrap_or_default()
}

/// The text of a `remote_ip <address>` line, if `address` is plain.
fn remote_ip(line: &str, ok: impl Fn(&str) -> bool, chars: impl Fn(u8) -> bool) -> Option<String> {
    let address = line.strip_prefix("remote_ip ")?;
    (!address.is_empty() && address.bytes().all(chars) && ok(address)).then(|| address.to_owned())
}

impl Dyndns<'_> {
    fn docker(&self, limit: Duration, args: &[&str]) -> bool {
        let command = Command::new("docker", args, limit);
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .is_ok_and(|o| o.success())
    }

    /// Puts the saved copy back into the managed file (the same inode,
    /// because it may be bind-mounted into the container). The text says
    /// whether it worked, so the alert never claims a restore that did not
    /// happen.
    fn restore_caddy(&self, backup: &str, file: &Path) -> &'static str {
        if fs::write(file, backup).is_ok() {
            "the previous file was restored"
        } else {
            self.env.logger.warn(&format!(
                "DynDNS: the previous file could NOT be restored; check the Caddy remote_ip file by hand ({}).",
                file.display()
            ));
            "the previous file could NOT be restored; check the Caddy remote_ip file by hand"
        }
    }

    /// Caddy: the managed file holds the allowed `remote_ip` lines. It is
    /// rewritten in place, validated by Caddy and restored when validation
    /// or reload fails.
    pub(super) fn action_caddy(&mut self) {
        let name = self.settings.caddy_file.clone();
        if name.is_empty() {
            return;
        }
        let file = Path::new(&name);
        if !usable(file) {
            self.fail("caddy", "the Caddy file for remote_ip is not usable");
            return;
        }
        // A family that is unknown in this run keeps the address already in
        // the file.
        let old4 = existing(file, |l| {
            remote_ip(l, valid_ipv4, |b| b.is_ascii_digit() || b == b'.')
        });
        let old6 = existing(file, |l| {
            remote_ip(l, valid_ipv6, |b| b.is_ascii_hexdigit() || b == b':')
        });
        let ipv4 = if self.ipv4.is_empty() {
            old4
        } else {
            self.ipv4.clone()
        };
        let ipv6 = if self.ipv6.is_empty() {
            old6
        } else {
            self.ipv6.clone()
        };
        let mut lines = Vec::new();
        if !ipv4.is_empty() {
            lines.push(format!("remote_ip {ipv4}"));
        }
        if !ipv6.is_empty() {
            lines.push(format!("remote_ip {ipv6}"));
        }
        let desired = lines.join("\n");
        if desired.is_empty() || current_text(file) == desired {
            self.ok("caddy");
            return;
        }
        self.env
            .logger
            .info("The Caddy remote_ip file differs from the confirmed address; updating it.");
        let backup = if fs::symlink_metadata(file).is_ok() {
            let Ok(text) = fs::read_to_string(file) else {
                self.fail("caddy", "cannot keep a copy of the Caddy file");
                return;
            };
            text
        } else {
            String::new()
        };
        if fs::write(file, format!("{desired}\n")).is_err() {
            let note = self.restore_caddy(&backup, file);
            self.fail("caddy", &format!("cannot write the Caddy file; {note}"));
            return;
        }
        let limit = Duration::from_mins(1);
        let exec = ["exec", "-w", "/etc/caddy", CADDY_CONTAINER, "caddy"];
        let with = |extra: &[&str]| -> Vec<String> {
            exec.iter().chain(extra).map(|s| (*s).to_owned()).collect()
        };
        let run = |extra: &[&str]| {
            let args = with(extra);
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            self.docker(limit, &refs)
        };
        if !run(&["validate", "--config", CADDYFILE, "--adapter", "caddyfile"]) {
            let note = self.restore_caddy(&backup, file);
            self.fail(
                "caddy",
                &format!("Caddy rejected the new remote_ip file; {note}"),
            );
            return;
        }
        if !run(&["reload"]) {
            let note = self.restore_caddy(&backup, file);
            let again = if run(&["reload"]) {
                "the reload with the old file worked"
            } else {
                "the reload with the old file failed too: the running Caddy configuration is unknown"
            };
            self.fail(
                "caddy",
                &format!("the Caddy reload failed; {note}; {again}"),
            );
            return;
        }
        self.env
            .logger
            .info("Caddy reloaded with the new remote_ip file.");
        self.ok("caddy");
    }

    /// The desired `LiveKit` environment file: the node IP lines are set, all
    /// other lines stay. An address that is currently unknown is never
    /// removed.
    fn livekit_desired(&self, file: &Path) -> String {
        let text = fs::read_to_string(file).unwrap_or_default();
        let (mut v4_done, mut ext_done, mut v6_done) = (false, false, false);
        let mut output = String::new();
        for line in text.lines() {
            let key = line.split('=').next().unwrap_or(line);
            let replacement = match key {
                "LIVEKIT_RTC_USE_EXTERNAL_IP" => {
                    if std::mem::replace(&mut ext_done, true) {
                        continue;
                    }
                    "LIVEKIT_RTC_USE_EXTERNAL_IP=false".to_owned()
                }
                "LIVEKIT_RTC_NODE_IP" => {
                    if std::mem::replace(&mut v4_done, true) {
                        continue;
                    }
                    if self.ipv4.is_empty() {
                        line.to_owned()
                    } else {
                        format!("LIVEKIT_RTC_NODE_IP={}", self.ipv4)
                    }
                }
                "LIVEKIT_RTC_NODE_IP_V6" => {
                    if std::mem::replace(&mut v6_done, true) {
                        continue;
                    }
                    if self.ipv6.is_empty() {
                        line.to_owned()
                    } else {
                        format!("LIVEKIT_RTC_NODE_IP_V6={}", self.ipv6)
                    }
                }
                _ => line.to_owned(),
            };
            output.push_str(&replacement);
            output.push('\n');
        }
        if !ext_done {
            output.push_str("LIVEKIT_RTC_USE_EXTERNAL_IP=false\n");
        }
        if !v4_done && !self.ipv4.is_empty() {
            let _ = writeln!(output, "LIVEKIT_RTC_NODE_IP={}", self.ipv4);
        }
        if !v6_done && !self.ipv6.is_empty() {
            let _ = writeln!(output, "LIVEKIT_RTC_NODE_IP_V6={}", self.ipv6);
        }
        output.strip_suffix('\n').unwrap_or(&output).to_owned()
    }

    /// Atomic replacement keeping mode and owner of an existing file
    /// (0600 for a new one).
    fn replace_file(file: &Path, content: &str) -> bool {
        let existing = fs::metadata(file).ok();
        let mode = existing
            .as_ref()
            .map_or(0o600, |m| m.permissions().mode() & 0o7777);
        if fsutil::write_atomic(file, format!("{content}\n").as_bytes(), mode).is_err() {
            return false;
        }
        if let Some(meta) = existing {
            let _ = std::os::unix::fs::chown(file, Some(meta.uid()), Some(meta.gid()));
        }
        true
    }

    fn livekit_running(&self, compose: &str) -> bool {
        for _ in 0..6 {
            let command = Command::new(
                "docker",
                &[
                    "compose", "-f", compose, "ps", "--status", "running", "-q", "livekit",
                ],
                Duration::from_secs(30),
            );
            let running = run_logged(
                self.env.runner,
                self.env.logger,
                &command,
                LogOptions::default(),
            )
            .is_ok_and(|o| o.success() && !o.stdout.is_empty());
            if running {
                return true;
            }
            (self.sleep)(Duration::from_secs(5));
        }
        false
    }

    pub(super) fn action_livekit(&mut self) {
        let (env_name, compose) = (
            self.settings.livekit_env.clone(),
            self.settings.livekit_compose.clone(),
        );
        if env_name.is_empty() && compose.is_empty() {
            return;
        }
        if env_name.is_empty() || compose.is_empty() {
            self.fail(
                "livekit",
                "LIVEKIT_ENV_FILE and LIVEKIT_COMPOSE_FILE must be configured together",
            );
            return;
        }
        let file = Path::new(&env_name);
        let compose_ok = fs::metadata(&compose).is_ok_and(|m| m.is_file());
        if !usable(file) || !compose_ok {
            self.fail(
                "livekit",
                "the LiveKit environment or Compose file is not usable",
            );
            return;
        }
        // An unreadable file is never rewritten from nothing: all the other
        // LiveKit settings in it would be lost.
        if fs::symlink_metadata(file).is_ok() && fs::read_to_string(file).is_err() {
            self.fail(
                "livekit",
                "the LiveKit environment file cannot be read; it is left as it is",
            );
            return;
        }
        let desired = self.livekit_desired(file);
        let existed = fs::symlink_metadata(file).is_ok();
        let current = current_text(file);
        if current == desired {
            self.ok("livekit");
            return;
        }
        self.env
            .logger
            .info("The LiveKit node address differs from the confirmed address; updating it.");
        if !Self::replace_file(file, &desired) {
            self.fail("livekit", "cannot write the LiveKit environment file");
            return;
        }
        let recreated = self.docker(
            Duration::from_mins(4),
            &[
                "compose",
                "-f",
                &compose,
                "up",
                "-d",
                "--force-recreate",
                "--no-deps",
                "livekit",
            ],
        );
        if recreated && self.livekit_running(&compose) {
            self.env
                .logger
                .info("LiveKit was recreated with the new node address.");
            self.ok("livekit");
            return;
        }
        // The old file comes back, so the next run still sees the
        // difference and tries again.
        if existed {
            if !Self::replace_file(file, &current) {
                self.env
                    .logger
                    .warn("Cannot restore the previous LiveKit environment file.");
            }
        } else if fs::remove_file(file).is_err() {
            self.env
                .logger
                .warn("Cannot remove the new LiveKit environment file.");
        }
        self.fail(
            "livekit",
            "LiveKit did not start with the new node address; the previous environment file was restored",
        );
    }
}
