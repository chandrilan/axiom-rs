//! `axiom self-update` (V-018, V-030): replaces the installed binary
//! `/usr/local/bin/axiom` by the newest release (or by a build from the
//! source), keeping the old one as `axiom.prev`.
//!
//! Nothing is replaced before the new file passed four gates: the SHA-256
//! of the release, the Ed25519 signature of the release (V-193: the checksum
//! comes from the same place as the file and proves nothing about who made
//! it), a self-test (`--version`, `check --config`) and a clean
//! swap by hard link and rename, so the target never vanishes. The command
//! runs by hand only: the caller holds the maintenance lock and refuses
//! while a nightly run is active.

use crate::error::{Error, Result};
use crate::exec::{Command, LogOptions, Runner, run_logged};
use crate::log::Logger;
use crate::paths::Paths;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The system installation, below the root of the paths.
const TARGET: &str = "usr/local/bin/axiom";
const PREVIOUS: &str = "usr/local/bin/axiom.prev";
/// The GitHub repository (`owner/name`). A fork changes this line and
/// `release-key.pub`, nothing else.
macro_rules! repository {
    () => {
        "chandrilan/axiom-rs"
    };
}
/// GitHub repository of the releases.
pub const REPOSITORY: &str = repository!();
/// Where everybody can read the source: linked by the cockpit (AGPL, section
/// 13, V-381).
pub const SOURCE_URL: &str = concat!("https://github.com/", repository!());
/// Clone address of the source for `--build` (the deploy key of the host).
pub const CLONE_URL: &str = concat!("git@github.com:", repository!(), ".git");
/// Where the build as the unprivileged user happens (root-owned parent).
const BUILD_DIR: &str = "var/cache/axiom-build";
/// Larger downloads are refused.
const MAX_BINARY: u64 = 64 * 1024 * 1024;
const MAX_TEXT: u64 = 1024 * 1024;
const TOOL_LIMIT: Duration = Duration::from_mins(1);
const BUILD_LIMIT: Duration = Duration::from_mins(30);
const HEALTH_LIMIT: Duration = Duration::from_mins(5);
/// `setup` may rebuild the initramfs.
const SETUP_LIMIT: Duration = Duration::from_mins(20);

/// A version `MAJOR.MINOR.PATCH` (a leading `v` is accepted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// Parses `1.2.3` or `v1.2.3`; anything else (pre-release, build
    /// metadata, a missing part) is not a release version.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.');
        let mut next = || {
            let part = parts.next()?;
            (!part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse::<u64>().ok())
                .flatten()
        };
        let version = Self(next()?, next()?, next()?);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// One downloadable file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

/// The newest release for this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub binary: Asset,
    pub checksum: Asset,
    /// The raw Ed25519 signature (64 bytes) over the binary.
    pub signature: Asset,
}

/// The public key of the releases: the first line of `release-key.pub` that
/// is no comment, 64 hex digits. `None` while no key is built in.
#[must_use]
pub fn release_key() -> Option<[u8; 32]> {
    parse_release_key(include_str!("../release-key.pub"))
}

fn parse_release_key(text: &str) -> Option<[u8; 32]> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    if line.len() != 64 || !line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0_u8; 32];
    for (byte, pair) in key.iter_mut().zip(line.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(key)
}

/// Whether `signature` is the signature of `data` under `key`.
fn signature_matches(key: &[u8; 32], data: &[u8], signature: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(data, signature)
        .is_ok()
}

/// The file name of the binary of a release for `arch` (`x86_64`, `aarch64`).
#[must_use]
pub fn asset_name(arch: &str) -> String {
    format!("axiom-{arch}")
}

/// Release assets are only fetched from here (the bearer token is sent along).
const API_PREFIX: &str = "https://api.github.com/";

/// Reads the answer of `releases/latest` of the GitHub API.
///
/// # Errors
/// If the answer is no release, has no valid version or lacks the binary or
/// the checksum for `arch`.
pub fn parse_release(json: &str, arch: &str) -> Result<Release> {
    let bad = |what: &str| Error::failure(format!("The release information is unusable: {what}."));
    let value: serde_json::Value = serde_json::from_str(json).map_err(|_| bad("it is not JSON"))?;
    let tag = value
        .get("tag_name")
        .and_then(|t| t.as_str())
        .ok_or_else(|| bad("no tag"))?;
    let version = Version::parse(tag).ok_or_else(|| bad("the tag is not a version"))?;
    let name = asset_name(arch);
    let wanted = [
        name.clone(),
        format!("{name}.sha256"),
        format!("{name}.sig"),
    ];
    let assets = value
        .get("assets")
        .and_then(|a| a.as_array())
        .ok_or_else(|| bad("no assets"))?;
    let find = |wanted: &str| {
        assets.iter().find_map(|asset| {
            let found = asset.get("name")?.as_str()?;
            let url = asset.get("url")?.as_str()?;
            // The token goes along with this URL: only GitHub's API host.
            (found == wanted && url.starts_with(API_PREFIX)).then(|| Asset {
                name: found.to_owned(),
                url: url.to_owned(),
            })
        })
    };
    Ok(Release {
        version,
        binary: find(&wanted[0]).ok_or_else(|| {
            Error::failure(format!(
                "Release {version} has no file {} for this machine.",
                wanted[0]
            ))
        })?,
        checksum: find(&wanted[1]).ok_or_else(|| {
            Error::failure(format!(
                "Release {version} has no checksum file {}.",
                wanted[1]
            ))
        })?,
        signature: find(&wanted[2]).ok_or_else(|| {
            Error::failure(format!(
                "Release {version} has no signature file {}; it is not installed.",
                wanted[2]
            ))
        })?,
    })
}

/// The first token of a `sha256sum` line, if it is a SHA-256.
fn expected_hash(text: &str) -> Option<String> {
    let token = text.split_whitespace().next()?.to_ascii_lowercase();
    (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token)
}

/// The SHA-256 of `data` in lower-case hex.
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(data) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Downloads from GitHub.
pub trait Fetch {
    /// The body of `url` (at most `max_bytes`).
    ///
    /// # Errors
    /// A readable reason (status, network, size).
    fn get(&self, url: &str, accept: &str, max_bytes: u64) -> std::result::Result<Vec<u8>, String>;
}

/// The token of a logged-in `gh` (V-072), for a private repository without a
/// configured token. Under `sudo` the call runs as the user behind it, since
/// root is not logged in. The token is never logged.
#[must_use]
pub fn gh_token(runner: &dyn Runner, sudo_user: Option<&str>) -> Option<String> {
    let timeout = Duration::from_secs(15);
    let command = match sudo_user.filter(|u| !u.is_empty() && *u != "root") {
        Some(user) => {
            let safe = user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
            if !safe {
                return None;
            }
            Command::new(
                "sudo",
                &["-n", "-u", user, "-H", "gh", "auth", "token"],
                timeout,
            )
        }
        None => Command::new("gh", &["auth", "token"], timeout),
    };
    let out = runner
        .run(&command)
        .ok()
        .filter(crate::exec::Output::success)?;
    let token = out.stdout.trim();
    (!token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic())).then(|| token.to_owned())
}

/// The real client; `token` is an optional read-only GitHub token (a
/// private repository needs one).
pub struct GithubFetch {
    agent: ureq::Agent,
    token: Option<String>,
}

impl GithubFetch {
    #[must_use]
    pub fn new(token: Option<String>) -> Self {
        Self {
            agent: crate::notify::agent(Duration::from_mins(5)),
            token,
        }
    }
}

impl Fetch for GithubFetch {
    fn get(&self, url: &str, accept: &str, max_bytes: u64) -> std::result::Result<Vec<u8>, String> {
        let mut request = crate::notify::stay_encrypted(self.agent.get(url), url)
            .header("Accept", accept)
            .header("User-Agent", "axiom-self-update")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = &self.token {
            request = request.header("Authorization", &format!("Bearer {token}"));
        }
        let mut response = request.call().map_err(crate::notify::reason)?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(format!("HTTP status {status}"));
        }
        response
            .body_mut()
            .with_config()
            .limit(max_bytes)
            .read_to_vec()
            .map_err(|e| e.to_string())
    }
}

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Install the newest release if there is one.
    Update,
    /// Install exactly this release if it is newer (the Pi follows the server).
    To(Version),
    /// Only say whether a newer release exists.
    Check,
    /// Build from the source and install the result.
    Build,
    /// Put `axiom.prev` back.
    Rollback,
}

/// One run of the command.
pub struct SelfUpdate<'a> {
    pub paths: &'a Paths,
    pub runner: &'a dyn Runner,
    pub logger: &'a Logger,
    pub fetch: &'a dyn Fetch,
    /// The running version.
    pub current: Version,
    /// The file that is running.
    pub exe: PathBuf,
    /// `x86_64` or `aarch64`.
    pub arch: String,
    /// The unprivileged user that builds (`--build`).
    pub build_user: Option<String>,
    /// A local clone to build from (`SELF_UPDATE_REPO`, V-040): `--build`
    /// pulls it fast-forward only instead of cloning from GitHub.
    pub source_repo: Option<PathBuf>,
    /// The public key that releases must be signed with ([`release_key`]);
    /// without one no release is installed.
    pub release_key: Option<[u8; 32]>,
    /// Makes the names of the temporary files unique (process and time).
    pub unique: String,
    /// Tells the operator that a new version was taken back, or should be
    /// (V-409): subject and text.
    pub alert: &'a dyn Fn(&str, &str),
    /// Another binary stands in place since this run started.
    pub replaced_binary: Cell<bool>,
}

/// The first error `text` names, with the indented lines listed below it, as
/// one line without the full stop.
fn first_error(text: &str) -> String {
    let mut lines = text.lines().skip_while(|line| !line.contains("ERROR: "));
    let Some(first) = lines.next() else {
        return "it failed without saying why".to_owned();
    };
    let mut said = first
        .split_once("ERROR: ")
        .map_or(first, |(_, rest)| rest)
        .to_owned();
    for more in lines.take_while(|line| line.starts_with("  ")) {
        said.push_str(if said.ends_with(':') { " " } else { "; " });
        said.push_str(more.trim());
    }
    said.trim_end_matches('.').to_owned()
}

impl SelfUpdate<'_> {
    fn target(&self) -> PathBuf {
        self.paths.root().join(TARGET)
    }

    fn previous(&self) -> PathBuf {
        self.paths.root().join(PREVIOUS)
    }

    fn temporary(&self, kind: &str) -> PathBuf {
        self.paths
            .root()
            .join(format!("usr/local/bin/.axiom-{kind}-{}", self.unique))
    }

    /// Executes `mode`.
    ///
    /// # Errors
    /// Anything that stops the replacement; the installed binary is then
    /// untouched.
    pub fn run(&self, mode: Mode, out: &mut dyn Write) -> Result<()> {
        match mode {
            Mode::Rollback => self.rollback(out),
            Mode::Check => self.check(out),
            Mode::Build => {
                let candidate = self.build()?;
                self.install_candidate(&candidate, None, out)
            }
            Mode::Update | Mode::To(_) => {
                if !self.is_installed_binary() {
                    return self.install_self(out);
                }
                let found = match mode {
                    Mode::To(version) => self.tagged(version)?,
                    _ => self.newer()?,
                };
                match found {
                    None => {
                        let _ = writeln!(out, "axiom {} is up to date.", self.current);
                        Ok(())
                    }
                    Some(release) => {
                        let candidate = self.download(&release)?;
                        self.install_candidate(&candidate, Some(release.version), out)
                    }
                }
            }
        }
    }

    /// V-483: the program now in place sets up what it brings (units, udev
    /// rules, Tab completion, dropped settings). To be called without the
    /// maintenance lock, which `setup` may take itself. Nothing on a machine
    /// that is not set up yet.
    ///
    /// # Errors
    /// `setup` failed; the program stays installed.
    pub fn set_up(&self, out: &mut dyn Write) -> Result<()> {
        if !self.replaced_binary.get() || crate::roles::Roles::read(self.paths).is_empty() {
            return Ok(());
        }
        let _ = writeln!(out, "Running 'axiom setup' of the version now in place.");
        let _ = out.flush();
        let target = self.target().display().to_string();
        let mut command = Command::new(&target, &["setup"], SETUP_LIMIT);
        command.inherit_stdio = true;
        match self.runner.run(&command) {
            Ok(done) if done.success() => {
                self.check_health_soon(&target);
                Ok(())
            }
            _ => Err(Error::failure(
                "The program is installed, but 'axiom setup' failed: run 'sudo axiom setup' and see what it says.",
            )),
        }
    }

    /// Findings made by the rules of the old version would stay until the
    /// next night: one health check in two minutes, on its own (V-541).
    fn check_health_soon(&self, target: &str) {
        let command = Command::new(
            "systemd-run",
            &[
                "--collect",
                "--quiet",
                "--on-active=2min",
                target,
                "--quiet",
                "health",
                "run",
            ],
            std::time::Duration::from_secs(30),
        );
        // Without it the next night does it.
        let _ = self.runner.run(&command);
    }

    /// The running file is the system installation.
    fn is_installed_binary(&self) -> bool {
        match (fs::canonicalize(&self.exe), fs::canonicalize(self.target())) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    fn latest(&self) -> Result<Release> {
        self.release(&format!(
            "https://api.github.com/repos/{REPOSITORY}/releases/latest"
        ))
    }

    fn release(&self, url: &str) -> Result<Release> {
        let body = self
            .fetch
            .get(url, "application/vnd.github+json", MAX_TEXT)
            .map_err(|e| Error::failure(format!("Cannot read the release information: {e}.")))?;
        parse_release(&String::from_utf8_lossy(&body), &self.arch)
    }

    /// The release of exactly `version`; `None` if it is not newer.
    fn tagged(&self, version: Version) -> Result<Option<Release>> {
        if version <= self.current {
            return Ok(None);
        }
        let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/tags/v{version}");
        let release = self.release(&url)?;
        if release.version != version {
            return Err(Error::failure(format!(
                "Asked for release {version}, got {}.",
                release.version
            )));
        }
        Ok(Some(release))
    }

    fn newer(&self) -> Result<Option<Release>> {
        let release = self.latest()?;
        Ok((release.version > self.current).then_some(release))
    }

    fn check(&self, out: &mut dyn Write) -> Result<()> {
        match self.newer()? {
            None => {
                let _ = writeln!(out, "axiom {} is up to date.", self.current);
            }
            Some(release) => {
                let _ = writeln!(
                    out,
                    "axiom {} is installed; {} is available (run 'axiom self-update').",
                    self.current, release.version
                );
            }
        }
        Ok(())
    }

    /// Writes `data` to a new file next to the target (exclusive, 0755).
    fn write_candidate(&self, kind: &str, data: &[u8]) -> Result<PathBuf> {
        let path = self.temporary(kind);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .map_err(|e| Error::failure(format!("Cannot create {}: {e}.", dir.display())))?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(&path)
            .map_err(|e| Error::failure(format!("Cannot create {}: {e}.", path.display())))?;
        // The mode given at creation is cut by the umask (077 in this
        // program): set it on the open file, or only root could run it.
        let written = file
            .set_permissions(fs::Permissions::from_mode(0o755))
            .and_then(|()| file.write_all(data))
            .and_then(|()| file.sync_all());
        if let Err(e) = written {
            let _ = fs::remove_file(&path);
            return Err(Error::failure(format!(
                "Cannot write {}: {e}.",
                path.display()
            )));
        }
        Ok(path)
    }

    fn download(&self, release: &Release) -> Result<PathBuf> {
        let get = |asset: &Asset, accept, max| {
            self.fetch
                .get(&asset.url, accept, max)
                .map_err(|e| Error::failure(format!("Cannot download {}: {e}.", asset.name)))
        };
        let sum = get(&release.checksum, "application/octet-stream", MAX_TEXT)?;
        let expected = expected_hash(&String::from_utf8_lossy(&sum)).ok_or_else(|| {
            Error::failure(format!(
                "{} does not contain a SHA-256.",
                release.checksum.name
            ))
        })?;
        let Some(key) = self.release_key else {
            return Err(Error::failure(
                "No release key is built into this binary (release-key.pub), so no release can be verified; nothing was installed. Use 'axiom self-update --build' or set the key (docs/operations.md, 'Setting up the release key').",
            ));
        };
        let binary = get(&release.binary, "application/octet-stream", MAX_BINARY)?;
        let actual = sha256_hex(&binary);
        if actual != expected {
            return Err(Error::failure(format!(
                "The SHA-256 of {} does not match the release ({actual} instead of {expected}); nothing was installed.",
                release.binary.name
            )));
        }
        let signature = get(&release.signature, "application/octet-stream", MAX_TEXT)?;
        if !signature_matches(&key, &binary, &signature) {
            return Err(Error::failure(format!(
                "The signature {} does not match {} under the release key; nothing was installed.",
                release.signature.name, release.binary.name
            )));
        }
        self.logger.info(&format!(
            "Downloaded axiom {} (SHA-256 and signature verified).",
            release.version
        ));
        self.write_candidate("new", &binary)
    }

    /// Runs the new file: it must report the expected version and accept
    /// the configuration that exists on this machine.
    fn selftest(&self, file: &Path, expected: Option<Version>) -> Result<Version> {
        let shown = file.display().to_string();
        let run = |args: &[&str]| {
            run_logged(
                self.runner,
                self.logger,
                &Command::new(&shown, args, TOOL_LIMIT),
                LogOptions::default(),
            )
        };
        let answer = run(&["--version"])?;
        let found = answer
            .stdout
            .trim()
            .strip_prefix("axiom ")
            .and_then(Version::parse)
            .filter(|_| answer.success())
            .ok_or_else(|| {
                Error::failure(
                    "The new file does not answer '--version' like AXIOM; nothing was installed.",
                )
            })?;
        if let Some(expected) = expected
            && found != expected
        {
            return Err(Error::failure(format!(
                "The new file reports version {found}, the release is {expected}; nothing was installed."
            )));
        }
        if self.paths.config_dir().join("config.toml").exists() {
            let checked = run(&["check", "--config"])?;
            if !checked.success() {
                // One line: the Pi passes on the last one only (V-639).
                return Err(Error::failure(format!(
                    "The new file rejects the configuration of this machine ('check --config': {}); nothing was installed.",
                    first_error(&checked.combined())
                )));
            }
        }
        Ok(found)
    }

    /// The new file takes the place of the target by rename; only then the
    /// old target becomes `axiom.prev` (hard link made beforehand, then
    /// rename). So a failing step never costs the older `axiom.prev`
    /// (V-067), and the target exists at every moment.
    fn swap_in(&self, new_file: &Path) -> Result<()> {
        let target = self.target();
        let fail = |what: &str, e: std::io::Error| Error::failure(format!("{what}: {e}."));
        let spare = if fs::symlink_metadata(&target).is_ok() {
            let spare = self.temporary("prev");
            fs::hard_link(&target, &spare).map_err(|e| fail("Cannot keep the old binary", e))?;
            Some(spare)
        } else {
            None
        };
        if let Err(e) = fs::rename(new_file, &target) {
            if let Some(spare) = &spare {
                let _ = fs::remove_file(spare);
            }
            return Err(fail("Cannot put the new binary in place", e));
        }
        self.replaced_binary.set(true);
        if let Some(spare) = spare
            && let Err(e) = fs::rename(&spare, self.previous())
        {
            // The spare is the only copy of the old binary: it stays.
            return Err(fail(
                &format!(
                    "The new binary is in place, but the old one could not be kept as axiom.prev (it remains as {})",
                    spare.display()
                ),
                e,
            ));
        }
        Ok(())
    }

    fn install_candidate(
        &self,
        candidate: &Path,
        expected: Option<Version>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let result = self.selftest(candidate, expected).and_then(|version| {
            // A build has no expected version: it must not go back silently.
            if expected.is_none() && version < self.current {
                let _ = writeln!(
                    out,
                    "Warning: the built version {version} is OLDER than the running {}.",
                    self.current
                );
            }
            let before = self.replaced();
            let healthy_before = self.healthy();
            self.swap_in(candidate)?;
            if healthy_before && !self.healthy() {
                self.take_back(version, out)?;
            }
            Ok((version, before))
        });
        match result {
            Ok((version, before)) => {
                let kept = before.map_or_else(String::new, |before| {
                    format!(" (before: {before}, kept as {})", self.previous().display())
                });
                let _ = writeln!(
                    out,
                    "Installed axiom {version} as {}{kept}.",
                    self.target().display()
                );
                Ok(())
            }
            Err(error) => {
                let _ = fs::remove_file(candidate);
                Err(error)
            }
        }
    }

    /// V-409: whether the installed binary passes `check` and can plan a
    /// tick, the entry point of the unit that starts every job. Both only
    /// read. `false` on a machine without configuration or installation.
    fn healthy(&self) -> bool {
        let target = self.target();
        if !self.paths.config_dir().join("config.toml").exists()
            || fs::symlink_metadata(&target).is_err()
        {
            return false;
        }
        let shown = target.display().to_string();
        [&["check"][..], &["tick", "--dry-run"][..]]
            .iter()
            .all(|args| {
                run_logged(
                    self.runner,
                    self.logger,
                    &Command::new(&shown, args, HEALTH_LIMIT),
                    LogOptions::default(),
                )
                .is_ok_and(|o| o.success())
            })
    }

    /// The new `version` fails where the old one passed: the old binary
    /// comes back, unless it could no longer read the state.
    fn take_back(&self, version: Version, out: &mut dyn Write) -> Result<()> {
        const SUBJECT: &str = "AXIOM self-update failed";
        let failed = format!("axiom {version} fails a check that the version before passed");
        let back = if crate::stateformat::readable(self.paths) {
            self.rollback(out)
        } else {
            Err(Error::failure(
                "The state was already written in a newer format; the old version cannot read it.",
            ))
        };
        let text = match &back {
            Ok(()) => format!("{failed}; the old version is installed again. See 'axiom check'."),
            Err(error) => format!(
                "{failed} and stays installed: {} See 'axiom check'.",
                error.message()
            ),
        };
        (self.alert)(SUBJECT, &text);
        Err(Error::failure(text))
    }

    /// The version that a replacement takes the place of, for the message.
    /// `None` if nothing is installed yet.
    fn replaced(&self) -> Option<String> {
        if self.is_installed_binary() {
            return Some(self.current.to_string());
        }
        let target = self.target();
        fs::symlink_metadata(&target).ok()?;
        let shown = target.display().to_string();
        let answer = run_logged(
            self.runner,
            self.logger,
            &Command::new(&shown, &["--version"], TOOL_LIMIT),
            LogOptions::default(),
        )
        .ok()
        .filter(crate::exec::Output::success)
        .and_then(|o| Version::parse(o.stdout.trim().strip_prefix("axiom ")?));
        Some(answer.map_or_else(|| "unknown".to_owned(), |v| v.to_string()))
    }

    /// First call from another file: the running file installs itself.
    fn install_self(&self, out: &mut dyn Write) -> Result<()> {
        let data = fs::read(&self.exe)
            .map_err(|e| Error::failure(format!("Cannot read {}: {e}.", self.exe.display())))?;
        let candidate = self.write_candidate("new", &data)?;
        self.install_candidate(&candidate, Some(self.current), out)
    }

    fn rollback(&self, out: &mut dyn Write) -> Result<()> {
        let previous = self.previous();
        if fs::symlink_metadata(&previous).is_err() {
            return Err(Error::failure(format!(
                "There is no {}; nothing to go back to.",
                previous.display()
            )));
        }
        let version = self.selftest(&previous, None)?;
        // The current binary becomes the new `prev`, so the step can be undone.
        let spare = self.temporary("back");
        let target = self.target();
        let fail = |what: &str, e: std::io::Error| Error::failure(format!("{what}: {e}."));
        if fs::symlink_metadata(&target).is_ok() {
            fs::hard_link(&target, &spare)
                .map_err(|e| fail("Cannot keep the current binary", e))?;
        }
        fs::rename(&previous, &target).map_err(|e| fail("Cannot put the old binary back", e))?;
        self.replaced_binary.set(true);
        if fs::symlink_metadata(&spare).is_ok() {
            fs::rename(&spare, &previous)
                .map_err(|e| fail("Cannot keep the replaced binary", e))?;
        }
        let _ = writeln!(
            out,
            "Went back to axiom {version} (the replaced binary is kept as {}).",
            previous.display()
        );
        Ok(())
    }

    /// Builds the source as the unprivileged build user and returns a copy
    /// of the result next to the target.
    fn build(&self) -> Result<PathBuf> {
        let user = self.build_user.as_deref().ok_or_else(|| {
            Error::config(
                "SELF_UPDATE_BUILD_USER is not set: the build runs as that unprivileged user (the Rust toolchain must be installed for it with rustup).",
            )
        })?;
        let base = self.paths.root().join(BUILD_DIR);
        let base_text = base.display().to_string();
        let local = self.source_repo.as_ref().map(|p| p.display().to_string());
        let source = local.clone().unwrap_or_else(|| format!("{base_text}/src"));
        let target_dir = format!("{base_text}/target");
        let as_user = |program: &str, args: &[&str]| {
            let mut all = vec!["-u", user, "--", program];
            all.extend_from_slice(args);
            Command::new("runuser", &all, BUILD_LIMIT)
        };
        let step = |command: &Command, what: &str| -> Result<()> {
            let output = run_logged(self.runner, self.logger, command, LogOptions::default())?;
            if output.success() {
                Ok(())
            } else {
                Err(Error::failure(format!(
                    "{what} failed; nothing was installed."
                )))
            }
        };
        step(
            &Command::new(
                "install",
                &["-d", "-o", user, "-m", "0700", &base_text],
                TOOL_LIMIT,
            ),
            "Preparing the build directory",
        )?;
        if local.is_some() {
            step(
                &as_user("git", &["-C", &source, "pull", "--ff-only"]),
                "Updating the local source (git pull --ff-only)",
            )?;
        } else {
            step(&as_user("rm", &["-rf", &source]), "Clearing the old source")?;
            step(
                &as_user("git", &["clone", "--depth", "1", CLONE_URL, &source]),
                "Fetching the source",
            )?;
        }
        // A fixed script; the user, the directories and the paths are
        // positional arguments, never part of the script text.
        let script = "home=$(getent passwd \"$1\" | cut -d: -f6) || exit 1; \
                      export HOME=\"$home\" PATH=\"$home/.cargo/bin:/usr/local/bin:/usr/bin:/bin\" CARGO_TARGET_DIR=\"$3\"; \
                      cd \"$2\" && exec cargo build --release --locked";
        step(
            &as_user("sh", &["-c", script, "sh", user, &source, &target_dir]),
            "'cargo build --release --locked'",
        )?;
        let built = Path::new(&target_dir).join("release/axiom");
        let data = fs::read(&built).map_err(|e| {
            Error::failure(format!(
                "Cannot read the built file {}: {e}.",
                built.display()
            ))
        })?;
        self.write_candidate("new", &data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::Output;
    use crate::testing::Bench;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Canned(RefCell<HashMap<String, Vec<u8>>>);

    impl Canned {
        fn put(&self, url: &str, body: &[u8]) {
            self.0.borrow_mut().insert(url.to_owned(), body.to_vec());
        }
    }

    impl Fetch for Canned {
        fn get(&self, url: &str, _: &str, _: u64) -> std::result::Result<Vec<u8>, String> {
            self.0
                .borrow()
                .get(url)
                .cloned()
                .ok_or_else(|| "HTTP status 404".to_owned())
        }
    }

    const API: &str = "https://api.github.com/repos/chandrilan/axiom-rs/releases/latest";

    fn release_json(tag: &str) -> String {
        format!(
            r#"{{"tag_name":"{tag}","assets":[
              {{"name":"axiom-x86_64","url":"https://api.github.com/a/1"}},
              {{"name":"axiom-x86_64.sha256","url":"https://api.github.com/a/2"}},
              {{"name":"axiom-x86_64.sig","url":"https://api.github.com/a/4"}},
              {{"name":"axiom-aarch64","url":"https://api.github.com/a/3"}}]}}"#
        )
    }

    struct Setup {
        bench: Bench,
        fetch: Canned,
        key: ring::signature::Ed25519KeyPair,
    }

    fn new_key() -> ring::signature::Ed25519KeyPair {
        let pkcs8 =
            ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                .unwrap();
        ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
    }

    fn public(key: &ring::signature::Ed25519KeyPair) -> [u8; 32] {
        use ring::signature::KeyPair as _;
        key.public_key().as_ref().try_into().unwrap()
    }

    impl Setup {
        fn new() -> Self {
            let bench = Bench::new();
            bench.write("usr/local/bin/axiom", "old binary");
            Self {
                bench,
                fetch: Canned::default(),
                key: new_key(),
            }
        }

        fn publish(&self, tag: &str, binary: &[u8], hash: &str) {
            self.fetch.put(API, release_json(tag).as_bytes());
            self.fetch.put("https://api.github.com/a/1", binary);
            self.fetch.put(
                "https://api.github.com/a/2",
                format!("{hash}  axiom-x86_64\n").as_bytes(),
            );
            self.fetch
                .put("https://api.github.com/a/4", self.key.sign(binary).as_ref());
        }

        fn update(&self, exe: &str) -> SelfUpdate<'_> {
            SelfUpdate {
                paths: &self.bench.paths,
                runner: self.bench.runner.as_ref(),
                logger: &self.bench.logger,
                fetch: &self.fetch,
                current: Version(0, 1, 0),
                exe: self.bench.dir.path().join(exe),
                arch: "x86_64".to_owned(),
                build_user: None,
                source_repo: None,
                release_key: Some(public(&self.key)),
                unique: "t".to_owned(),
                alert: &|_, _| {},
                replaced_binary: Cell::new(false),
            }
        }

        fn candidate(&self) -> String {
            self.bench
                .dir
                .path()
                .join("usr/local/bin/.axiom-new-t")
                .display()
                .to_string()
        }

        fn selftest_ok(&self, version: &str) {
            self.bench.route(
                &format!("{} --version", self.candidate()),
                &format!("axiom {version}\n"),
            );
        }
    }

    fn reply(code: i32, text: &str) -> crate::exec::Output {
        crate::exec::Output {
            status: crate::exec::Status::Exited(code),
            stdout: text.to_owned(),
            stderr: String::new(),
            elapsed: Duration::ZERO,
        }
    }

    #[test]
    fn the_gh_token_is_asked_as_the_user_behind_sudo() {
        let runner = crate::exec::FakeRunner::new();
        runner.push(reply(0, "gho_abc123\n"));
        assert_eq!(
            gh_token(&runner, Some("operator")).as_deref(),
            Some("gho_abc123")
        );
        let call = &runner.calls()[0];
        assert_eq!(call.display(), "sudo -n -u operator -H gh auth token");
    }

    #[test]
    fn without_sudo_gh_runs_directly_and_failures_give_no_token() {
        let runner = crate::exec::FakeRunner::new();
        runner.push(reply(1, ""));
        assert_eq!(gh_token(&runner, None), None);
        assert_eq!(runner.calls()[0].display(), "gh auth token");
        assert_eq!(gh_token(&runner, Some("a b")), None);
        assert_eq!(runner.calls().len(), 1);
    }

    #[test]
    fn the_version_now_in_place_is_set_up_and_a_failure_is_said() {
        let setup = Setup::new();
        setup
            .bench
            .write("usr/local/bin/.axiom-new-t", "built binary");
        setup.selftest_ok("0.1.0");
        setup
            .bench
            .write("etc/axiom/config.toml", "ROLES = [\"service-node\"]\n");
        setup
            .bench
            .route(&format!("{} check --config", setup.candidate()), "");
        let line = format!("{} setup", setup.update("x").target().display());
        let calls = || {
            let all = setup.bench.runner.calls();
            all.iter().filter(|c| c.args == ["setup"]).count()
        };
        let update = setup.update("x");
        let mut out = Vec::new();
        update.set_up(&mut out).unwrap();
        assert_eq!(calls(), 0, "nothing was replaced");
        update
            .install_candidate(Path::new(&setup.candidate()), None, &mut out)
            .unwrap();
        setup.bench.route(&line, "");
        update.set_up(&mut out).unwrap();
        assert_eq!(calls(), 1);
        setup.bench.runner.route(&line, reply(1, ""));
        let error = update.set_up(&mut out).unwrap_err();
        assert!(
            error.message().contains("sudo axiom setup"),
            "{}",
            error.message()
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "built binary");
    }

    #[test]
    fn a_failed_replacement_keeps_the_older_previous_binary() {
        let setup = Setup::new();
        setup
            .bench
            .write("usr/local/bin/axiom.prev", "older binary");
        let update = setup.update("x");
        let missing = setup.bench.dir.path().join("usr/local/bin/.axiom-new-t");
        assert!(update.swap_in(&missing).is_err());
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "older binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
        assert!(
            !setup
                .bench
                .dir
                .path()
                .join("usr/local/bin/.axiom-prev-t")
                .exists()
        );
    }

    #[test]
    fn a_build_that_goes_back_in_version_says_so() {
        let setup = Setup::new();
        setup
            .bench
            .write("usr/local/bin/.axiom-new-t", "built binary");
        setup.selftest_ok("0.0.5");
        let mut out = Vec::new();
        setup
            .update("x")
            .install_candidate(Path::new(&setup.candidate()), None, &mut out)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("Warning: the built version 0.0.5 is OLDER than the running 0.1.0"),
            "{text}"
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "built binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "old binary");
    }

    #[test]
    fn versions_parse_and_compare_as_semver() {
        assert_eq!(Version::parse("v1.2.3"), Some(Version(1, 2, 3)));
        assert_eq!(Version::parse("0.10.0"), Some(Version(0, 10, 0)));
        assert!(Version(0, 10, 0) > Version(0, 9, 9));
        for bad in ["", "1.2", "1.2.3.4", "1.2.3-rc1", "v", "1.x.3", "1.2.3+b"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn assets_outside_the_github_api_are_refused() {
        let json = release_json("v0.2.0")
            .replace("https://api.github.com/a/1", "https://evil.example/a/1");
        assert!(parse_release(&json, "x86_64").is_err());
    }

    #[test]
    fn the_release_is_read_for_the_machines_architecture() {
        let release = parse_release(&release_json("v0.2.0"), "x86_64").unwrap();
        assert_eq!(release.version, Version(0, 2, 0));
        assert_eq!(release.binary.url, "https://api.github.com/a/1");
        assert_eq!(release.checksum.name, "axiom-x86_64.sha256");
        // aarch64 has a binary but no checksum: refused
        let error = parse_release(&release_json("v0.2.0"), "aarch64").unwrap_err();
        assert!(
            error.message().contains("no checksum file"),
            "{}",
            error.message()
        );
        for bad in [
            "nope",
            r#"{"tag_name":"latest","assets":[]}"#,
            r#"{"assets":[]}"#,
        ] {
            assert!(parse_release(bad, "x86_64").is_err(), "{bad}");
        }
    }

    #[test]
    fn a_newer_release_replaces_the_binary_and_keeps_the_old_one() {
        let setup = Setup::new();
        let binary = b"new binary";
        setup.publish("v0.2.0", binary, &sha256_hex(binary));
        setup.selftest_ok("0.2.0");
        let mut out = Vec::new();
        setup
            .update("usr/local/bin/axiom")
            .run(Mode::Update, &mut out)
            .unwrap();
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "new binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "old binary");
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("Installed axiom 0.2.0 as "), "{text}");
        // no temporary file is left behind
        let left: Vec<_> = fs::read_dir(setup.bench.dir.path().join("usr/local/bin"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
    }

    #[test]
    fn a_wrong_checksum_installs_nothing() {
        let setup = Setup::new();
        setup.publish("v0.2.0", b"new binary", &"0".repeat(64));
        let mut out = Vec::new();
        let error = setup
            .update("usr/local/bin/axiom")
            .run(Mode::Update, &mut out)
            .unwrap_err();
        assert!(
            error.message().contains("does not match the release"),
            "{}",
            error.message()
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "");
    }

    #[test]
    fn a_release_signed_with_another_key_installs_nothing() {
        // V-193: whoever controls the release can change the file and its
        // checksum, but not sign for our key.
        let setup = Setup::new();
        let binary = b"new binary";
        setup.publish("v0.2.0", binary, &sha256_hex(binary));
        setup.fetch.put(
            "https://api.github.com/a/4",
            new_key().sign(binary).as_ref(),
        );
        let mut out = Vec::new();
        let error = setup
            .update("usr/local/bin/axiom")
            .run(Mode::Update, &mut out)
            .unwrap_err();
        assert!(
            error
                .message()
                .contains("does not match axiom-x86_64 under the release key"),
            "{}",
            error.message()
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "");
    }

    #[test]
    fn a_changed_file_with_a_fitting_checksum_and_the_old_signature_installs_nothing() {
        let setup = Setup::new();
        setup.publish("v0.2.0", b"new binary", &sha256_hex(b"new binary"));
        setup
            .fetch
            .put("https://api.github.com/a/1", b"evil binary");
        setup.fetch.put(
            "https://api.github.com/a/2",
            format!("{}  axiom-x86_64\n", sha256_hex(b"evil binary")).as_bytes(),
        );
        let mut out = Vec::new();
        let error = setup
            .update("usr/local/bin/axiom")
            .run(Mode::Update, &mut out)
            .unwrap_err();
        assert!(
            error.message().contains("under the release key"),
            "{}",
            error.message()
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
    }

    #[test]
    fn without_a_built_in_key_no_release_is_installed() {
        let setup = Setup::new();
        let binary = b"new binary";
        setup.publish("v0.2.0", binary, &sha256_hex(binary));
        let mut out = Vec::new();
        let update = SelfUpdate {
            release_key: None,
            ..setup.update("usr/local/bin/axiom")
        };
        let error = update.run(Mode::Update, &mut out).unwrap_err();
        assert!(
            error.message().contains("No release key"),
            "{}",
            error.message()
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
    }

    /// A machine on which `check` passes with the binaries named in `good`.
    struct Machine {
        root: PathBuf,
        good: &'static [&'static str],
    }

    impl Runner for Machine {
        fn run(&self, command: &Command) -> Result<Output> {
            let installed = fs::read_to_string(self.root.join(TARGET)).unwrap_or_default();
            Ok(
                match command.display().split_once(' ').map(|(_, args)| args) {
                    Some("--version") => reply(0, "axiom 0.2.0\n"),
                    Some("check") if !self.good.contains(&installed.as_str()) => reply(1, ""),
                    _ => reply(0, ""),
                },
            )
        }
    }

    /// Updates "old binary" to "new binary" on a configured machine.
    fn update_on(good: &'static [&'static str]) -> (Setup, Result<()>, Vec<String>) {
        let setup = Setup::new();
        setup.bench.write("etc/axiom/config.toml", "");
        let binary = b"new binary";
        setup.publish("v0.2.0", binary, &sha256_hex(binary));
        let machine = Machine {
            root: setup.bench.dir.path().to_path_buf(),
            good,
        };
        let alerts = RefCell::new(Vec::new());
        let alert = |_: &str, text: &str| alerts.borrow_mut().push(text.to_owned());
        let result = SelfUpdate {
            runner: &machine,
            alert: &alert,
            ..setup.update("usr/local/bin/axiom")
        }
        .run(Mode::Update, &mut Vec::new());
        (setup, result, alerts.into_inner())
    }

    #[test]
    fn a_version_that_fails_where_the_old_one_passed_is_taken_back() {
        let (setup, result, alerts) = update_on(&["old binary"]);
        assert!(result.is_err());
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "new binary");
        assert_eq!(alerts.len(), 1);
        assert!(alerts[0].contains("installed again"), "{}", alerts[0]);
    }

    #[test]
    fn a_good_version_stays_and_so_does_one_on_an_already_failing_machine() {
        for good in [&["old binary", "new binary"][..], &[][..]] {
            let (setup, result, alerts) = update_on(good);
            result.unwrap();
            assert_eq!(setup.bench.read("usr/local/bin/axiom"), "new binary");
            assert!(alerts.is_empty());
        }
    }

    #[test]
    fn a_release_without_a_signature_file_is_refused() {
        let json = release_json("v0.2.0").replace("axiom-x86_64.sig", "other");
        let error = parse_release(&json, "x86_64").unwrap_err();
        assert!(
            error.message().contains("no signature file"),
            "{}",
            error.message()
        );
    }

    #[test]
    fn the_key_file_is_read_by_its_first_line_without_a_comment() {
        let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        assert_eq!(
            parse_release_key(&format!("# comment\n\n{hex}\n")).unwrap()[..3],
            [0x00, 0x11, 0x22]
        );
        assert_eq!(parse_release_key("# only a comment\n"), None);
        assert_eq!(parse_release_key("abcd"), None);
        assert_eq!(parse_release_key(&hex.replace('0', "g")), None);
    }

    #[test]
    fn a_new_file_that_fails_the_selftest_installs_nothing() {
        let setup = Setup::new();
        let binary = b"new binary";
        setup.publish("v0.2.0", binary, &sha256_hex(binary));
        // reports another version than the release
        setup.selftest_ok("0.9.9");
        let error = setup
            .update("usr/local/bin/axiom")
            .run(Mode::Update, &mut Vec::new())
            .unwrap_err();
        assert!(
            error.message().contains("reports version 0.9.9"),
            "{}",
            error.message()
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
        assert!(
            !setup
                .bench
                .dir
                .path()
                .join("usr/local/bin/.axiom-new-t")
                .exists()
        );
    }

    #[test]
    fn a_rejected_configuration_stops_the_installation() {
        let setup = Setup::new();
        setup
            .bench
            .write("etc/axiom/config.toml", "CONFIG_VERSION = 1\n");
        let binary = b"new binary";
        setup.publish("v0.2.0", binary, &sha256_hex(binary));
        setup.selftest_ok("0.2.0");
        setup.bench.route_exit(
            &format!("{} check --config", setup.candidate()),
            3,
            "axiom: ERROR: /etc/axiom/config.toml: backup.targets contains no entries.\n",
        );
        let error = setup
            .update("usr/local/bin/axiom")
            .run(Mode::Update, &mut Vec::new())
            .unwrap_err();
        assert!(
            error.message().contains(
                "('check --config': /etc/axiom/config.toml: backup.targets contains no entries);"
            ),
            "{}",
            error.message()
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
    }

    #[test]
    fn a_list_of_problems_is_one_line() {
        let text = "axiom: ERROR: Configuration is invalid (2 problem(s)):\n  HOSTNAME: is required but empty\n  OFFSITE_TARGET: is required but empty\nnoise\n";
        assert_eq!(
            first_error(text),
            "Configuration is invalid (2 problem(s)): HOSTNAME: is required but empty; OFFSITE_TARGET: is required but empty"
        );
    }

    #[test]
    fn check_and_an_equal_version_change_nothing() {
        let setup = Setup::new();
        setup.publish("v0.2.0", b"x", &sha256_hex(b"x"));
        let mut out = Vec::new();
        setup
            .update("usr/local/bin/axiom")
            .run(Mode::Check, &mut out)
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "axiom 0.1.0 is installed; 0.2.0 is available (run 'axiom self-update').\n"
        );
        setup.publish("v0.1.0", b"x", &sha256_hex(b"x"));
        let mut out = Vec::new();
        setup
            .update("usr/local/bin/axiom")
            .run(Mode::Update, &mut out)
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "axiom 0.1.0 is up to date.\n"
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
    }

    #[test]
    fn a_file_outside_the_installation_installs_itself() {
        let setup = Setup::new();
        setup.bench.write("home/build/axiom", "fresh build");
        setup.selftest_ok("0.1.0");
        let installed = setup.bench.dir.path().join("usr/local/bin/axiom");
        setup.bench.route(
            &format!("{} --version", installed.display()),
            "axiom 0.0.9\n",
        );
        let mut out = Vec::new();
        setup
            .update("home/build/axiom")
            .run(Mode::Update, &mut out)
            .unwrap();
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "fresh build");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "old binary");
        assert_eq!(setup.fetch.0.borrow().len(), 0, "nothing was downloaded");
        // The replaced version, not its own (V-386).
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("(before: 0.0.9, kept as "), "{text}");
    }

    #[test]
    fn the_first_installation_has_no_previous_binary() {
        let setup = Setup::new();
        fs::remove_file(setup.bench.dir.path().join("usr/local/bin/axiom")).unwrap();
        setup.bench.write("home/build/axiom", "fresh build");
        setup.selftest_ok("0.1.0");
        let mut out = Vec::new();
        setup
            .update("home/build/axiom")
            .run(Mode::Update, &mut out)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.ends_with("usr/local/bin/axiom.\n"), "{text}");
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "fresh build");
        assert!(
            !setup
                .bench
                .dir
                .path()
                .join("usr/local/bin/axiom.prev")
                .exists()
        );
    }

    #[test]
    fn rollback_swaps_the_two_binaries_after_a_selftest() {
        let setup = Setup::new();
        setup
            .bench
            .write("usr/local/bin/axiom.prev", "older binary");
        setup.bench.route(
            &format!(
                "{} --version",
                setup
                    .bench
                    .dir
                    .path()
                    .join("usr/local/bin/axiom.prev")
                    .display()
            ),
            "axiom 0.0.9\n",
        );
        let mut out = Vec::new();
        setup
            .update("usr/local/bin/axiom")
            .run(Mode::Rollback, &mut out)
            .unwrap();
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "older binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "old binary");
        assert!(
            String::from_utf8(out)
                .unwrap()
                .starts_with("Went back to axiom 0.0.9")
        );
        // without a previous binary there is nothing to do
        fs::remove_file(setup.bench.dir.path().join("usr/local/bin/axiom.prev")).unwrap();
        let error = setup
            .update("usr/local/bin/axiom")
            .run(Mode::Rollback, &mut Vec::new())
            .unwrap_err();
        assert!(error.message().contains("nothing to go back to"));
    }

    #[test]
    fn the_build_needs_an_unprivileged_user_and_builds_as_that_user() {
        let setup = Setup::new();
        let error = setup
            .update("usr/local/bin/axiom")
            .run(Mode::Build, &mut Vec::new())
            .unwrap_err();
        assert!(error.message().contains("SELF_UPDATE_BUILD_USER"));

        let base = setup.bench.dir.path().join("var/cache/axiom-build");
        let base_text = base.display().to_string();
        let source = format!("{base_text}/src");
        let target = format!("{base_text}/target");
        let ok = |line: &str| setup.bench.runner.route(line, Output::exited(0, "", ""));
        ok(&format!("install -d -o builder -m 0700 {base_text}"));
        ok(&format!("runuser -u builder -- rm -rf {source}"));
        ok(&format!(
            "runuser -u builder -- git clone --depth 1 {CLONE_URL} {source}"
        ));
        let script = "home=$(getent passwd \"$1\" | cut -d: -f6) || exit 1; \
                      export HOME=\"$home\" PATH=\"$home/.cargo/bin:/usr/local/bin:/usr/bin:/bin\" CARGO_TARGET_DIR=\"$3\"; \
                      cd \"$2\" && exec cargo build --release --locked";
        ok(&format!(
            "runuser -u builder -- sh -c {script} sh builder {source} {target}"
        ));
        setup
            .bench
            .write("var/cache/axiom-build/target/release/axiom", "built binary");
        setup.selftest_ok("0.3.0");
        let mut update = setup.update("usr/local/bin/axiom");
        update.build_user = Some("builder".to_owned());
        let mut out = Vec::new();
        update.run(Mode::Build, &mut out).unwrap();
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "built binary");
        assert_eq!(setup.bench.read("usr/local/bin/axiom.prev"), "old binary");
    }

    #[test]
    fn a_failed_build_step_installs_nothing() {
        let setup = Setup::new();
        let base = setup.bench.dir.path().join("var/cache/axiom-build");
        let base_text = base.display().to_string();
        setup.bench.runner.route(
            &format!("install -d -o builder -m 0700 {base_text}"),
            Output::exited(1, "", "no such user"),
        );
        let mut update = setup.update("usr/local/bin/axiom");
        update.build_user = Some("builder".to_owned());
        let error = update.run(Mode::Build, &mut Vec::new()).unwrap_err();
        assert!(
            error
                .message()
                .contains("Preparing the build directory failed")
        );
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
    }

    #[test]
    fn a_local_repository_is_pulled_and_built_without_a_clone() {
        let setup = Setup::new();
        let base = setup.bench.dir.path().join("var/cache/axiom-build");
        let base_text = base.display().to_string();
        let target = format!("{base_text}/target");
        let ok = |line: &str| setup.bench.runner.route(line, Output::exited(0, "", ""));
        ok(&format!("install -d -o builder -m 0700 {base_text}"));
        ok("runuser -u builder -- git -C /home/builder/axiom-rs pull --ff-only");
        let script = "home=$(getent passwd \"$1\" | cut -d: -f6) || exit 1; \
                      export HOME=\"$home\" PATH=\"$home/.cargo/bin:/usr/local/bin:/usr/bin:/bin\" CARGO_TARGET_DIR=\"$3\"; \
                      cd \"$2\" && exec cargo build --release --locked";
        ok(&format!(
            "runuser -u builder -- sh -c {script} sh builder /home/builder/axiom-rs {target}"
        ));
        setup
            .bench
            .write("var/cache/axiom-build/target/release/axiom", "built binary");
        setup.selftest_ok("0.3.0");
        let mut update = setup.update("usr/local/bin/axiom");
        update.build_user = Some("builder".to_owned());
        update.source_repo = Some(PathBuf::from("/home/builder/axiom-rs"));
        update.run(Mode::Build, &mut Vec::new()).unwrap();
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "built binary");
        let calls: Vec<String> = setup
            .bench
            .runner
            .calls()
            .iter()
            .map(crate::exec::Command::display)
            .collect();
        assert!(
            calls
                .iter()
                .all(|c| !c.contains("git clone") && !c.contains("rm -rf"))
        );
    }

    #[test]
    fn a_pull_that_is_not_a_fast_forward_installs_nothing() {
        let setup = Setup::new();
        let base = setup.bench.dir.path().join("var/cache/axiom-build");
        let base_text = base.display().to_string();
        setup.bench.runner.route(
            &format!("install -d -o builder -m 0700 {base_text}"),
            Output::exited(0, "", ""),
        );
        setup.bench.runner.route(
            "runuser -u builder -- git -C /home/builder/axiom-rs pull --ff-only",
            Output::exited(128, "", "Not possible to fast-forward"),
        );
        let mut update = setup.update("usr/local/bin/axiom");
        update.build_user = Some("builder".to_owned());
        update.source_repo = Some(PathBuf::from("/home/builder/axiom-rs"));
        let error = update.run(Mode::Build, &mut Vec::new()).unwrap_err();
        assert!(error.message().contains("Updating the local source"));
        assert_eq!(setup.bench.read("usr/local/bin/axiom"), "old binary");
    }

    /// The umask is process-wide, so the test starts itself and the child
    /// does the checking with the umask of the program (077).
    #[test]
    fn the_new_binary_stays_executable_for_everyone_under_the_programs_umask() {
        use std::os::unix::fs::PermissionsExt as _;
        const NAME: &str = "selfupdate::tests::the_new_binary_stays_executable_for_everyone_under_the_programs_umask";
        if std::env::var_os("AXIOM_UMASK_CHILD").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--test-threads=1"])
                .env("AXIOM_UMASK_CHILD", "1")
                .status()
                .unwrap();
            assert!(status.success(), "the child run failed");
            return;
        }
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
        let setup = Setup::new();
        let path = setup
            .update("usr/local/bin/axiom")
            .write_candidate("new", b"x")
            .unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
    }
}
