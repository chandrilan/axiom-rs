//! `axiom github-mirror run` and `status` (V-144): a bare mirror of every
//! GitHub repository the account owns, as a backup against an outage or a
//! block of the account. Nothing is edited there.
//!
//! * The repository list comes from the GitHub API (`affiliation=owner`),
//!   the token from a file outside the repository; git reads it through a
//!   credential helper, so it is neither in the process list nor in a remote.
//! * Nothing runs unless the mount of the mirror directory is mounted: the
//!   mirror must not fill the system disk.
//! * A repository that fails does not stop the others. An alert goes out when
//!   a run fails after a good one; a success is silent.
//! * Repositories that vanished from GitHub stay as they are.

use crate::error::Result;
use crate::exec::{Command, LogOptions, run_logged};
use crate::fsutil;
use crate::job::Env;
use crate::notify::{Level, Why};
use crate::selfupdate::Fetch;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_MOUNT: &str = "/mnt/data-raid";
const DEFAULT_TOKEN: &str = "/etc/axiom/github-token";
const API: &str = "https://api.github.com/user/repos?affiliation=owner&per_page=100";
const PAGE_LIMIT: u32 = 30;
const GIT_LIMIT: Duration = Duration::from_hours(1);

/// The settings of the mirror.
#[derive(Clone, Debug)]
pub struct Settings {
    pub dir: PathBuf,
    /// Must be a mount point for a run to start.
    pub mount: PathBuf,
    pub token_file: PathBuf,
}

/// The mirror folder as a backup target (V-144): it goes into the Borg
/// backup once it exists, unless a target already covers it.
#[must_use]
pub fn extra_backup_target(config: &crate::config::Config, targets: &[String]) -> Option<String> {
    let dir = Settings::from_config(config).dir;
    let text = dir.to_str()?.trim_end_matches('/').to_owned();
    let covered = targets
        .iter()
        .any(|t| text == *t || text.starts_with(&format!("{}/", t.trim_end_matches('/'))));
    (dir.is_dir() && !covered).then_some(text)
}

impl Settings {
    #[must_use]
    pub fn from_config(config: &crate::config::Config) -> Self {
        let path = |key: &str, default: &str| {
            PathBuf::from(
                config
                    .text(key)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(default),
            )
        };
        // On the data disk unless told otherwise (V-303).
        let data = config
            .text("DATA_MOUNT")
            .filter(|v| !v.is_empty() && *v != "off")
            .unwrap_or(DEFAULT_MOUNT);
        Self {
            dir: path("GITHUB_MIRROR_DIR", &format!("{data}/github-mirror")),
            mount: path("GITHUB_MIRROR_MOUNT", data),
            token_file: path("GITHUB_TOKEN_FILE", DEFAULT_TOKEN),
        }
    }
}

fn state_file(env: &Env<'_>) -> PathBuf {
    env.paths.state_dir().join("github-mirror-state")
}

fn stored(env: &Env<'_>, key: &str) -> Option<String> {
    crate::kv::value(&state_file(env), key)
}

/// `owner/name` of a repository, only characters GitHub allows.
fn full_name_ok(name: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    name.split_once('/')
        .is_some_and(|(owner, repo)| part(owner) && part(repo))
}

/// The token from its file: a regular file only the owner can read.
fn read_token(file: &Path) -> std::result::Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(file).map_err(|e| {
        format!(
            "The GitHub token file {} cannot be read: {e}.",
            file.display()
        )
    })?;
    if !meta.file_type().is_file() {
        return Err(format!("{} is not a regular file.", file.display()));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "{} must not be readable by group or others (chmod 600).",
            file.display()
        ));
    }
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let token = text.trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(format!("{} holds no usable token.", file.display()));
    }
    Ok(token.to_owned())
}

/// All repositories of the account, page by page.
fn list_repositories(fetch: &dyn Fetch) -> std::result::Result<Vec<String>, String> {
    let mut names = Vec::new();
    for page in 1..=PAGE_LIMIT {
        let body = fetch
            .get(
                &format!("{API}&page={page}"),
                "application/vnd.github+json",
                8 << 20,
            )
            .map_err(|e| format!("The repository list could not be fetched: {e}"))?;
        let items: Vec<serde_json::Value> = serde_json::from_slice(&body)
            .map_err(|_| "The repository list is not a JSON array.".to_owned())?;
        if items.is_empty() {
            return Ok(names);
        }
        names.extend(
            items
                .iter()
                .filter_map(|i| i.get("full_name")?.as_str())
                .filter(|n| full_name_ok(n))
                .map(str::to_owned),
        );
    }
    Err(format!(
        "The repository list has more than {PAGE_LIMIT} pages."
    ))
}

/// One run.
pub struct Mirror<'a> {
    env: &'a Env<'a>,
    settings: &'a Settings,
    fetch: &'a dyn Fetch,
}

impl<'a> Mirror<'a> {
    #[must_use]
    pub fn new(env: &'a Env<'a>, settings: &'a Settings, fetch: &'a dyn Fetch) -> Self {
        Self {
            env,
            settings,
            fetch,
        }
    }

    /// Mirrors every repository; `Ok(false)` if any failed.
    ///
    /// # Errors
    /// Never; failures are recorded and alerted.
    pub fn run(&self) -> Result<bool> {
        let logger = self.env.logger;
        if let Err(reason) =
            crate::storage::require_mountpoint(self.env.runner, &self.settings.mount)
        {
            // A missing disk is a state, not a failure of the mirror.
            logger.warn(&format!("GitHub mirror skipped: {reason}"));
            return Ok(true);
        }
        let outcome = read_token(&self.settings.token_file).and_then(|token| {
            let names = list_repositories(self.fetch)?;
            Ok((token, names))
        });
        let (_, names) = match outcome {
            Ok(found) => found,
            Err(reason) => return Ok(self.finish(&[], &reason)),
        };
        let mut failed = Vec::new();
        let mut lost = Vec::new();
        for name in &names {
            if let Err(reason) = self.mirror(name, &mut lost) {
                logger.warn(&format!("GitHub mirror of {name} failed: {reason}"));
                failed.push(name.clone());
            }
        }
        logger.info(&format!(
            "GitHub mirror: {} repositories, {} failed.",
            names.len(),
            failed.len()
        ));
        self.tell_lost(&lost);
        let total = names.len();
        let reason = if failed.is_empty() {
            String::new()
        } else {
            format!(
                "{} of {total} repositories failed: {}",
                failed.len(),
                failed.join(", ")
            )
        };
        Ok(self.finish(&names, &reason))
    }

    /// V-265: says which history was rewritten or removed on GitHub.
    fn tell_lost(&self, lost: &[String]) {
        if lost.is_empty() {
            return;
        }
        self.env.notify.notify(
            Level::Info,
            "AXIOM GitHub mirror kept rewritten refs",
            &format!(
                "Rewritten or deleted on GitHub: {}. The old state stays under refs/axiom/previous/ in the mirror.",
                crate::ui::name_list(lost, 10)
            ),
            None,
        );
    }

    /// Clones or updates one mirror; `lost` collects refs that were kept.
    fn mirror(&self, name: &str, lost: &mut Vec<String>) -> std::result::Result<(), String> {
        let path = self.settings.dir.join(format!("{name}.git"));
        let helper = format!(
            "!f() {{ echo username=x-access-token; echo password=$(cat '{}'); }}; f",
            self.settings.token_file.display()
        );
        let helper_arg = format!("credential.helper={helper}");
        let shown = path.display().to_string();
        let url = format!("https://github.com/{name}.git");
        let base = ["-c", "credential.helper=", "-c", helper_arg.as_str()];
        let existing = path.is_dir();
        // No automatic gc: it must not drop old objects before they are kept.
        let tail: Vec<&str> = if existing {
            previous::remember(self.env.runner, &path)?;
            vec![
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "-C",
                &shown,
                "remote",
                "update",
                "--prune",
            ]
        } else {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            vec!["clone", "--mirror", "--quiet", &url, &shown]
        };
        let mut args: Vec<&str> = base.to_vec();
        args.extend(tail);
        let command = Command::new("git", &args, GIT_LIMIT).env("GIT_TERMINAL_PROMPT", "0");
        let output = run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .map_err(|e| e.message().to_owned())?;
        if existing {
            // Also after a failed update: it may have changed some refs.
            let stamp =
                crate::timefmt::format_epoch(self.env.now, &self.env.zone, "%Y-%m-%dT%H%M%S");
            let kept = previous::keep_lost(self.env.runner, &path, &stamp)?;
            lost.extend(kept.into_iter().map(|r| format!("{name} {r}")));
            let gc = Command::new("git", &["-C", &shown, "gc", "--auto", "--quiet"], GIT_LIMIT);
            if let Err(e) = self.env.runner.run(&gc) {
                self.env.logger.warn(e.message());
            }
        }
        if output.success() {
            Ok(())
        } else {
            Err(format!("git exited with status {}", output.status_number()))
        }
    }

    /// Records the result; alerts when a good run turns bad.
    fn finish(&self, names: &[String], reason: &str) -> bool {
        let now = self.env.now;
        let ok = reason.is_empty();
        let last_success = if ok {
            now.to_string()
        } else {
            stored(self.env, "last_success").unwrap_or_default()
        };
        let mut body = String::new();
        let _ = write!(
            body,
            "format=1\nfinished_at={now}\nstatus={}\nlast_success={last_success}\nrepositories={}\nreason={}\n",
            if ok { "ok" } else { "failed" },
            names.len(),
            reason.replace('\n', " ")
        );
        let _ = fsutil::write_atomic(&state_file(self.env), body.as_bytes(), 0o600);
        if ok {
            crate::streak::clear(self.env.paths, "github-mirror");
        } else {
            // V-230: GitHub is reachable again tomorrow; the third day alerts.
            let (level, text) = crate::streak::level(
                self.env.paths,
                "github-mirror",
                now,
                reason,
                Why::DataAtRisk,
            );
            if level.is_alert() {
                self.env
                    .notify
                    .notify(level, "AXIOM GitHub mirror failed", &text, None);
            } else {
                crate::notify::note_known_failure();
            }
        }
        if !ok {
            self.env
                .logger
                .error(&format!("GitHub mirror failed: {reason}"));
        }
        ok
    }
}

/// `axiom github-mirror status`.
pub fn status(paths: &crate::paths::Paths, now: i64, out: &mut dyn std::io::Write) {
    use crate::kv::value;
    let file = paths.state_dir().join("github-mirror-state");
    let Some(state) = value(&file, "status") else {
        let _ = writeln!(out, "No GitHub mirror run is recorded.");
        return;
    };
    let age = |key: &str| {
        value(&file, key)
            .and_then(|v| v.parse::<i64>().ok())
            .map_or_else(
                || "never".to_owned(),
                |t| format!("{} min ago", (now - t).max(0) / 60),
            )
    };
    let _ = writeln!(out, "Last run: {state}, {}", age("finished_at"));
    let _ = writeln!(out, "Last success: {}", age("last_success"));
    let _ = writeln!(
        out,
        "Repositories: {}",
        value(&file, "repositories").unwrap_or_default()
    );
    if let Some(reason) = value(&file, "reason").filter(|r| !r.is_empty()) {
        let _ = writeln!(out, "Problem: {reason}");
    }
}

mod previous;
#[cfg(test)]
mod tests;
