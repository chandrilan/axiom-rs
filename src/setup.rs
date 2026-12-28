//! `axiom setup`, `axiom config sync` and `axiom check`.

use crate::config::{CONFIG_VERSION, Config, Kind, SCHEMA, Type};
use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::fsutil::{self, OwnerCheck};
use crate::lists::{self, List};
use crate::lock::Locks;
use crate::log::Logger;
use crate::paths::Paths;
use crate::roles::{Role, Roles};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

/// The udev rule for USB disks under `dm-multipath` (V-413).
const USB_RULE: &str = include_str!("../assets/udev/59-axiom-multipath-usb.rules");
const USB_RULE_FILE: &str = "etc/udev/rules.d/59-axiom-multipath-usb.rules";
/// Names a USB disk by its own serial number (V-453); it sorts after
/// [`USB_RULE_FILE`], so that `ata_id` has the last word.
const SERIAL_RULE: &str = include_str!("../assets/udev/59-axiom-usb-serial.rules");
const SERIAL_RULE_FILE: &str = "etc/udev/rules.d/59-axiom-usb-serial.rules";
const ATA_ID: &str = "/usr/lib/udev/ata_id";

/// Compares the superblocks of a mirror before its mount (V-466).
const SUPERBLOCK_RULE: &str = include_str!("../assets/udev/65-axiom-btrfs-superblocks.rules");
const SUPERBLOCK_RULE_FILE: &str = "etc/udev/rules.d/65-axiom-btrfs-superblocks.rules";

#[must_use]
pub fn superblock_rule_missing(paths: &Paths) -> bool {
    !fs::read_to_string(paths.root().join(SUPERBLOCK_RULE_FILE))
        .is_ok_and(|text| text == SUPERBLOCK_RULE)
}

/// Writes it where it is missing; `true` if udev has to read its rules again.
///
/// # Errors
/// The file cannot be written.
pub fn write_superblock_rule(paths: &Paths, logger: &Logger) -> Result<bool> {
    if !superblock_rule_missing(paths) {
        return Ok(false);
    }
    let why = "a mirror whose disks disagree is noticed before the mount";
    write_rule(paths, logger, SUPERBLOCK_RULE_FILE, SUPERBLOCK_RULE, why)?;
    Ok(true)
}

/// The kernel command line has no `panic=`, so a panic, in the initramfs too,
/// stops the machine until someone switches it off (V-465).
#[must_use]
pub fn stays_after_panic(paths: &Paths) -> bool {
    fs::read_to_string(paths.root().join("proc/cmdline")).is_ok_and(|line| {
        !line
            .split_whitespace()
            .any(|w| w.strip_prefix("panic=").is_some_and(|v| v != "0"))
    })
}

fn multipath_conf(paths: &Paths) -> String {
    fs::read_to_string(paths.root().join("etc/multipath.conf")).unwrap_or_default()
}

fn allows_usb(conf: &str) -> bool {
    conf.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("allow_usb_devices")
            && words.next().is_some_and(|w| w.trim_matches('"') == "yes")
    })
}

/// `/etc/multipath.conf` lets USB disks in, and the rule that goes with it
/// is not there.
#[must_use]
pub fn usb_rule_missing(paths: &Paths) -> bool {
    allows_usb(&multipath_conf(paths)) && !paths.root().join(USB_RULE_FILE).exists()
}

/// The disk names `/etc/multipath.conf` lists, without patterns.
fn listed_names(conf: &str) -> impl Iterator<Item = &str> {
    conf.lines().filter_map(|line| {
        let name = line.trim().strip_prefix("wwid")?.trim().trim_matches('"');
        (!name.is_empty() && !name.contains('*')).then_some(name)
    })
}

/// Every connected `sdX` disk with the name udev gives it.
fn disk_names(paths: &Paths, runner: &dyn Runner) -> Vec<(String, String)> {
    fs::read_dir(paths.root().join("sys/block"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("sd"))
        .filter_map(|disk| {
            let device = format!("/dev/{disk}");
            let args = ["info", "-q", "property", "--property=ID_SERIAL", "--value"];
            let mut args = args.to_vec();
            args.push(&device);
            let command = Command::new("udevadm", &args, Duration::from_mins(1));
            let out = runner
                .run(&command)
                .ok()
                .filter(crate::exec::Output::success)?;
            Some((device, out.stdout.trim().to_owned()))
        })
        .collect()
}

/// The disk names `/etc/multipath.conf` lists for USB disks that no connected
/// disk has (V-452): such a disk gets no mapping. The name is asked of udev,
/// so it is the one the rules of this machine give.
#[must_use]
pub fn unknown_multipath_names(paths: &Paths, runner: &dyn Runner) -> Vec<String> {
    let conf = multipath_conf(paths);
    if !allows_usb(&conf) {
        return Vec::new();
    }
    let found = disk_names(paths, runner);
    // Without any answer nothing can be said.
    if found.is_empty() {
        return Vec::new();
    }
    listed_names(&conf)
        .filter(|name| !found.iter().any(|(_, n)| n == name))
        .map(str::to_owned)
        .collect()
}

/// Why the rule with `ata_id` would change a name in `/etc/multipath.conf`,
/// or cannot be said not to (V-453).
fn renamed_by_ata_id(paths: &Paths, runner: &dyn Runner) -> Option<String> {
    let conf = multipath_conf(paths);
    let disks = disk_names(paths, runner);
    for listed in listed_names(&conf) {
        let mut held = disks.iter().filter(|(_, name)| name == listed).peekable();
        if held.peek().is_none() {
            return Some(format!("no connected disk has the name \"{listed}\""));
        }
        for (device, _) in held {
            let args = ["--export", device.as_str()];
            let command = Command::new(ATA_ID, &args, Duration::from_mins(1));
            let Ok(out) = runner.run(&command) else {
                return Some(format!("{ATA_ID} cannot be run"));
            };
            // It fails where no ATA command comes through: the name stays.
            let own = out
                .stdout
                .lines()
                .find_map(|line| line.strip_prefix("ID_SERIAL="))
                .filter(|_| out.success());
            if let Some(own) = own
                && own != listed
            {
                return Some(format!("\"{listed}\" would become \"{own}\""));
            }
        }
    }
    None
}

fn write_rule(paths: &Paths, logger: &Logger, file: &str, rule: &str, why: &str) -> Result<()> {
    let file = paths.root().join(file);
    let written = file
        .parent()
        .is_some_and(|dir| fs::create_dir_all(dir).is_ok())
        && fsutil::write_atomic(&file, rule.as_bytes(), 0o644).is_ok();
    if !written {
        return Err(Error::failure(format!("Cannot write {}.", file.display())));
    }
    logger.info(&format!("Wrote {}: {why}.", file.display()));
    Ok(())
}

/// Writes the rules for USB disks where they are missing; `true` if one was
/// written, so that udev and the initramfs have to take it up. The one with
/// `ata_id` only where no name in `/etc/multipath.conf` changes by it.
///
/// # Errors
/// A file cannot be written.
pub fn write_usb_rules(paths: &Paths, runner: &dyn Runner, logger: &Logger) -> Result<bool> {
    if !allows_usb(&multipath_conf(paths)) {
        return Ok(false);
    }
    let mut written = false;
    if usb_rule_missing(paths) {
        let why = "udev now knows USB disks before multipath asks";
        write_rule(paths, logger, USB_RULE_FILE, USB_RULE, why)?;
        written = true;
    }
    if !paths.root().join(SERIAL_RULE_FILE).exists() {
        if let Some(reason) = renamed_by_ata_id(paths, runner) {
            logger.info(&format!(
                "USB disks keep their names, the rule with ata_id is not written: {reason}."
            ));
        } else {
            let why =
                "USB disks are named by their own serial number where the enclosure allows it";
            write_rule(paths, logger, SERIAL_RULE_FILE, SERIAL_RULE, why)?;
            written = true;
        }
    }
    Ok(written)
}

/// What the first lines of a new `config.toml` show about the lists.
const LISTS_TEMPLATE: &str = r#"
# The lists (see the README). Uncomment and fill in.
#
# [backup]
# targets = ["/opt/docker", "/home"]
#
# [healthcheck]
# urls = ["https://matrix.example.org/_matrix/client/versions"]
#
# [[compose]]                # managed Compose projects, in start order
# file = "/opt/docker/mariadb/compose.yml"
#
# [updates]
# exclude = ["/opt/docker/example/compose.yml"]   # managed projects the container updates leave alone
#
# [monitor]
# containers = ["extra-container"]
# services = ["crowdsec"]
# ignore_container = "^nextcloud-aio-memories$"
#
# Endpoints of [healthcheck] urls are watched already; an entry here is only
# needed for other codes or a pattern.
# [[monitor.http]]
# name = "Matrix"
# url = "https://matrix.example.org/_matrix/client/versions"
# codes = [200]
# pattern = ""
"#;

fn header(kind: Kind) -> &'static str {
    match kind {
        Kind::Local => "# AXIOM configuration. Empty value = not set.\n",
        Kind::Secret => "# AXIOM secrets. Keep this file private (root, mode 0600).\n",
    }
}

fn file_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Local => "config.toml",
        Kind::Secret => "secrets.toml",
    }
}

fn default_line(key: &str) -> String {
    if key == "CONFIG_VERSION" {
        format!("{key} = {CONFIG_VERSION}")
    } else if key == "ROLES" {
        // No default: the operator must say what this machine is.
        format!("{key} = []   # [\"service-node\"], [\"storage-node\"] or both")
    } else if key == "SNAPSHOT_PATHS" {
        format!("{key} = []")
    } else if let Some(default) = yes_no_default(key) {
        // V-492: commented out, so that nobody fills quotes with a word.
        format!("# {key} = {default}")
    } else {
        format!("{key} = \"\"")
    }
}

/// What a yes/no setting means while it is not set; `None` for any other key.
fn yes_no_default(key: &str) -> Option<bool> {
    SCHEMA
        .iter()
        .any(|s| s.key == key && s.ty == Type::YesNo)
        .then_some(matches!(
            key,
            "AIO_ENABLED" | "BORG_RESTORE_SAMPLE" | "TICK_SYSTEMD_SCOPE"
        ))
}

/// Whether `text` already has the commented line of a yes/no setting.
fn has_commented(text: &str, key: &str) -> bool {
    yes_no_default(key).is_some()
        && text.lines().any(|line| {
            line.trim_start()
                .strip_prefix('#')
                .and_then(|rest| rest.trim_start().strip_prefix(key))
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        })
}

/// The text of `kind` with the missing settings added. Existing text stays
/// byte for byte here (`config sync` then orders `config.toml`); the new lines go before the first table so that they stay
/// top-level keys. Returns the new text and the added keys.
///
/// # Errors
/// Configuration error if the existing text is not valid TOML.
pub fn synced(kind: Kind, existing: Option<&str>) -> Result<(String, Vec<String>)> {
    synced_for(kind, existing, Roles::ALL)
}

/// [`synced`] for a machine with `roles` (V-081): only the settings that
/// belong to one of its roles are added; lines that are there stay.
///
/// # Errors
/// Configuration error if the existing text is not valid TOML.
pub fn synced_for(
    kind: Kind,
    existing: Option<&str>,
    roles: Roles,
) -> Result<(String, Vec<String>)> {
    let table = match existing {
        Some(text) => crate::config::parse::table(text)
            .map_err(|e| Error::config(format!("{}: {e}", file_name(kind))))?,
        None => toml::Table::new(),
    };
    let missing: Vec<&str> = SCHEMA
        .iter()
        .filter(|s| s.kind == kind && s.belongs_to(roles) && !table.contains_key(s.key))
        .filter(|s| !existing.is_some_and(|text| has_commented(text, s.key)))
        .map(|s| s.key)
        .collect();
    let mut block = String::new();
    for key in &missing {
        let _ = writeln!(block, "{}", default_line(key));
    }
    let added: Vec<String> = missing.iter().map(|k| (*k).to_owned()).collect();
    let Some(text) = existing else {
        let mut text = String::from(header(kind));
        text.push_str(&block);
        if kind == Kind::Local && roles.has(Role::Service) {
            text.push_str(LISTS_TEMPLATE);
        }
        return Ok((text, added));
    };
    if missing.is_empty() {
        return Ok((text.to_owned(), added));
    }
    // Candidates: before each line that starts with `[`, then the end. A `[`
    // line inside a multi-line value gives a different table or none at all,
    // so the first candidate that keeps every old value and puts every new
    // key at the top level wins.
    let mut candidates = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with('[') {
            candidates.push(offset);
        }
        offset += line.len();
    }
    candidates.push(text.len());
    for at in candidates {
        let mut out = String::from(&text[..at]);
        if !out.is_empty() {
            ensure_blank_line(&mut out);
        }
        // V-493: several such lines then say which update brought what.
        // `config.toml` has headings by topic instead (V-511).
        if kind == Kind::Secret {
            let _ = writeln!(
                out,
                "# added by AXIOM {} (config sync)",
                env!("CARGO_PKG_VERSION")
            );
        }
        out.push_str(&block);
        if at < text.len() {
            out.push('\n');
            out.push_str(&text[at..]);
        }
        // The place must hold for an uncommented line, too: a comment inside
        // a multi-line value would parse, the setting later would not count.
        let mut probe = out.clone();
        for key in &missing {
            if yes_no_default(key).is_some() {
                probe = probe.replacen(&format!("\n# {key} = "), &format!("\n{key} = "), 1);
            }
        }
        let Ok(check) = probe.parse::<toml::Table>() else {
            continue;
        };
        let kept = table
            .iter()
            .all(|(key, value)| check.get(key) == Some(value));
        if kept && missing.iter().all(|k| check.contains_key(*k)) {
            return Ok((out, added));
        }
    }
    Err(Error::failure(format!(
        "{}: the new settings could not be placed at the top level.",
        file_name(kind)
    )))
}

fn ensure_blank_line(text: &mut String) {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.ends_with("\n\n") {
        text.push('\n');
    }
}

/// Settings that are required (for `roles`) and still empty or missing.
fn required_open(kind: Kind, text: &str, roles: Roles) -> Vec<&'static str> {
    let table = text.parse::<toml::Table>().unwrap_or_default();
    SCHEMA
        .iter()
        .filter(|s| s.kind == kind && s.needed_for(roles))
        .filter(|s| match table.get(s.key) {
            None => true,
            Some(toml::Value::String(v)) => v.is_empty(),
            Some(toml::Value::Array(v)) => v.is_empty(),
            Some(_) => false,
        })
        .map(|s| s.key)
        .collect()
}

/// The roles named in the text of `config.toml`; all of them while none is
/// named yet (every required setting is then listed as open).
fn roles_in(text: &str) -> Roles {
    let named = roles_named(text);
    if named.is_empty() { Roles::ALL } else { named }
}

/// `axiom config sync`.
///
/// # Errors
/// Failure if another maintenance run is active, a file is not valid TOML
/// or cannot be written; configuration error for unsafe files.
pub fn config_sync(paths: &Paths, logger: &Logger, locks: &Locks, owner: OwnerCheck) -> Result<()> {
    sync_with_role(paths, logger, locks, owner, None)
}

/// Settings of `config.toml` that a version dropped (V-472): whoever removes
/// one adds it here.
const DROPPED: [&str; 10] = [
    "updates.ignore_units",
    "BACKUP_SNAPSHOT",
    "TIMESHIFT_CREATE_LIMIT_MINUTES",
    "TIMESHIFT_ENABLED",
    "TIMESHIFT_KEEP_DAILY",
    "TIMESHIFT_KEEP_WEEKLY",
    "TIMESHIFT_MIN_FREE_GIB",
    "TIMESHIFT_MODE",
    "TIMESHIFT_RETRY_PAUSES",
    "TIMESHIFT_SNAPSHOT_DIR",
];
/// The file as it was before [`DROPPED`] settings left it.
const BEFORE_DROPPED: &str = "config.toml.before-dropped-settings";

/// `text` without the lines of [`DROPPED`] settings (`table.key` in a table),
/// and their names; `None` if there is none, or the rest would not say the
/// same.
fn without_dropped(text: &str) -> Option<(String, Vec<&'static str>)> {
    let mut table = text.parse::<toml::Table>().ok()?;
    let mut out = String::new();
    let (mut gone, mut section) = (Vec::new(), String::new());
    // Inside the array of a dropped setting that runs over several lines.
    let mut open = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if open {
            open = !trimmed.starts_with(']');
            continue;
        }
        if trimmed.starts_with('[') {
            trimmed.trim_matches(['[', ']']).clone_into(&mut section);
        }
        let found = line.split_once('=').and_then(|(key, value)| {
            let name = match section.as_str() {
                "" => key.trim().to_owned(),
                table => format!("{table}.{}", key.trim()),
            };
            let dropped = DROPPED.iter().find(|d| **d == name)?;
            open = value.trim_start().starts_with('[') && !value.contains(']');
            Some(*dropped)
        });
        match found {
            Some(name) => gone.push(name),
            None => out.push_str(line),
        }
    }
    for name in &gone {
        match name.split_once('.') {
            Some((of, key)) => {
                if let Some(of) = table.get_mut(of).and_then(toml::Value::as_table_mut) {
                    of.remove(key);
                }
            }
            None => {
                table.remove(*name);
            }
        }
    }
    // A value that ends otherwise would leave its rest behind.
    (!gone.is_empty() && out.parse::<toml::Table>().ok() == Some(table)).then_some((out, gone))
}

/// Takes the [`DROPPED`] settings out of `config.toml`, after a copy of it;
/// the text it then has.
fn remove_dropped(file: &Path, old: String, logger: &Logger) -> Result<String> {
    let Some((text, gone)) = without_dropped(&old) else {
        return Ok(old);
    };
    let copy = file.with_file_name(BEFORE_DROPPED);
    // The first copy is the one worth having.
    if fs::symlink_metadata(&copy).is_err() {
        fsutil::write_atomic(&copy, old.as_bytes(), 0o600)?;
    }
    fsutil::write_atomic(file, text.as_bytes(), 0o600)?;
    logger.info(&format!(
        "{}: removed settings that no longer exist: {} (the file before: {}).",
        file.display(),
        gone.join(", "),
        copy.display()
    ));
    Ok(text)
}

/// `config sync`, and with `role` (`setup --role`) also writes `ROLES`.
/// The file as it was before its settings were first put in order.
const BEFORE_ORDER: &str = "config.toml.before-order";

/// `text` by topic (V-511); a copy of the file that was there stays.
fn in_order(file: &Path, old: Option<&str>, text: String, logger: &Logger) -> Result<String> {
    let Some(new) = order::ordered(&text).filter(|new| *new != text) else {
        return Ok(text);
    };
    let copy = file.with_file_name(BEFORE_ORDER);
    if let Some(old) = old
        && fs::symlink_metadata(&copy).is_err()
    {
        fsutil::write_atomic(&copy, old.as_bytes(), 0o600)?;
        logger.info(&format!(
            "{}: settings put in order by topic (the file before: {}).",
            file.display(),
            copy.display()
        ));
    }
    Ok(new)
}

fn sync_with_role(
    paths: &Paths,
    logger: &Logger,
    locks: &Locks,
    owner: OwnerCheck,
    role: Option<Roles>,
) -> Result<()> {
    let Some(_maintenance) = locks.maintenance()? else {
        return Err(Error::failure(
            "Another maintenance run is active; try again later.",
        ));
    };
    let dir = paths.config_dir();
    fs::create_dir_all(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(Error::config(format!(
            "{} must be a real directory.",
            dir.display()
        )));
    }
    // A new directory is 0755; an existing one only loses write access
    // for group and others.
    let mode = meta.permissions().mode() & 0o7777;
    let wanted = if mode == 0 { 0o755 } else { mode & !0o022 };
    if mode != wanted {
        fs::set_permissions(&dir, fs::Permissions::from_mode(wanted))?;
    }
    fsutil::check_not_writable_by_others(&dir, owner)?;
    let mut open = Vec::new();
    let mut filled = Vec::new();
    let mut roles = Roles::ALL;
    for kind in [Kind::Local, Kind::Secret] {
        let file = dir.join(file_name(kind));
        let existing = match fs::symlink_metadata(&file) {
            Err(_) => None,
            Ok(m) if m.file_type().is_file() => {
                fsutil::check_private(&file, owner)?;
                Some(fs::read_to_string(&file)?)
            }
            Ok(_) => {
                return Err(Error::config(format!(
                    "{} must be a regular file.",
                    file.display()
                )));
            }
        };
        let existing = match existing {
            Some(text) if kind == Kind::Local => Some(remove_dropped(&file, text, logger)?),
            other => other,
        };
        // The roles decide which settings are added (V-081): the chosen one,
        // else the one in the file, else (none named yet) all.
        let wanted = match (kind, role) {
            (Kind::Local, Some(chosen)) => chosen,
            (Kind::Local, None) => existing.as_deref().map_or(Roles::ALL, roles_in),
            (Kind::Secret, _) => roles,
        };
        let (mut text, added) = synced_for(kind, existing.as_deref(), wanted)?;
        if let (Kind::Local, Some(chosen)) = (kind, role) {
            text = with_roles(&text, chosen)?;
        }
        if kind == Kind::Local {
            text = in_order(&file, existing.as_deref(), text, logger)?;
        }
        if existing.as_deref() != Some(text.as_str()) {
            fsutil::write_atomic(&file, text.as_bytes(), 0o600)?;
            if existing.is_none() {
                logger.info(&format!("{}: created.", file.display()));
            }
        }
        if !added.is_empty() && existing.is_some() {
            logger.info(&format!(
                "{}: added settings: {}",
                file.display(),
                added.join(", ")
            ));
        }
        if kind == Kind::Local {
            roles = roles_in(&text);
        }
        open.extend(required_open(kind, &text, roles));
        filled.extend(
            text.parse::<toml::Table>()
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, value)| value.as_str() != Some(""))
                .map(|(key, _)| key),
        );
    }
    if roles.has(Role::Service) {
        // V-093: the examples of the version watcher; local files win.
        for line in crate::versions::install_examples(paths)? {
            logger.info(&line);
        }
    }
    logger.info("Configuration files synchronized. Existing content was preserved.");
    if !open.is_empty() {
        logger.warn(&format!(
            "Required settings that still need a value: {}",
            open.join(", ")
        ));
    }
    // V-302: which channel is the operator's choice, but one there must be.
    for problem in crate::config::missing_channel(|key| filled.iter().any(|k| k == key)) {
        logger.warn(&format!("Messages: {problem}"));
    }
    Ok(())
}

/// The text of `config.toml` with `ROLES` set to `chosen` (V-100). An
/// existing, different choice is never overwritten.
///
/// # Errors
/// Configuration error if `ROLES` is set to something else, or if the text
/// has no `ROLES` line.
pub fn with_roles(text: &str, chosen: Roles) -> Result<String> {
    let current = roles_named(text);
    if !current.is_empty() {
        return if current == chosen {
            Ok(text.to_owned())
        } else {
            Err(Error::config(format!(
                "ROLES is already set to [{current}]; change it in config.toml by hand (asked for [{chosen}])."
            )))
        };
    }
    let line = format!(
        "ROLES = [{}]",
        chosen
            .names()
            .iter()
            .map(|name| format!("\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut replaced = false;
    let lines: Vec<String> = text
        .lines()
        .map(|l| {
            if !replaced && l.starts_with("ROLES") && l[5..].trim_start().starts_with('=') {
                replaced = true;
                line.clone()
            } else {
                l.to_owned()
            }
        })
        .collect();
    if !replaced {
        return Err(Error::config("config.toml has no ROLES line to set."));
    }
    Ok(lines.join("\n") + "\n")
}

/// The roles named in `text`, none if there is no usable list.
fn roles_named(text: &str) -> Roles {
    let table = text.parse::<toml::Table>().unwrap_or_default();
    Roles::of(
        &table
            .get("ROLES")
            .and_then(toml::Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.as_str().and_then(Role::parse))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default(),
    )
}

/// `axiom setup`: private directories, then `config sync`. Without a role
/// (`ROLES` or `role`) nothing is installed that runs jobs (V-100).
///
/// # Errors
/// See [`config_sync`]; also a failure to create a directory, and a
/// configuration error if the machine has no role.
pub fn setup(
    paths: &Paths,
    logger: &Logger,
    locks: &Locks,
    owner: OwnerCheck,
    role: Option<Roles>,
) -> Result<()> {
    for dir in [
        paths.state_dir(),
        paths.log_dir(),
        paths.run_dir(),
        paths.lock_dir(),
    ] {
        fsutil::create_private_dir(&dir)?;
        fsutil::check_private(&dir, owner)?;
    }
    sync_with_role(paths, logger, locks, owner, role)?;
    let roles = Roles::read(paths);
    if roles.is_empty() {
        return Err(Error::config(
            "This machine has no role yet: nothing was installed that runs jobs. Run 'axiom setup --role service-node' or '--role storage-node' (both words together for both), or set ROLES in config.toml.",
        ));
    }
    write_default_kept(paths, logger)?;
    crate::units::write(paths, logger, roles, crate::web::enabled(paths))?;
    logger.info("Setup finished. Fill in the required settings, then run 'axiom check'.");
    Ok(())
}

/// The paths a way back keeps besides data and state: what has a life of its
/// own is not turned back.
pub(crate) const DEFAULT_KEPT: &str = "\
# Paths that 'axiom snapshot rollback' does not turn back, besides data and
# state. Setup creates this file once and never overwrites it.
/var/log/**
/opt/docker/**
/var/lib/axiom/**
/srv/axiom-offsite-export/**
/var/lib/containerd/**
/var/lib/crowdsec/data/**
/var/lib/smartmontools/**
/var/lib/apt/lists/**
";

/// Creates the list with the defaults when it is absent; a list of the time of
/// Timeshift is taken over under its new name (V-389).
fn write_default_kept(paths: &Paths, logger: &Logger) -> Result<()> {
    let file = paths.config_dir().join(crate::systemsnap::KEEP_LIST);
    if fs::symlink_metadata(&file).is_ok() {
        return Ok(());
    }
    let old = paths.config_dir().join("timeshift-excludes.list");
    if fs::symlink_metadata(&old).is_ok() {
        fs::rename(&old, &file)?;
        logger.info(&format!(
            "{}: renamed from {}.",
            file.display(),
            old.display()
        ));
        return Ok(());
    }
    fsutil::write_atomic(&file, DEFAULT_KEPT.as_bytes(), 0o640)?;
    logger.info(&format!("{}: created.", file.display()));
    Ok(())
}

/// The result of `axiom check`.
#[derive(Debug, Default)]
pub struct Report {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Tools a role needs, and tools that are only warned about (V-078: a
/// missing tool of another role is no news).
const SERVICE_TOOLS: [&str; 3] = ["borg", "docker", "mail"];
const STORAGE_TOOLS: [&str; 5] = ["btrfs", "rsync", "mountpoint", "findmnt", "smartctl"];
const SERVICE_USEFUL: [&str; 2] = ["smartctl", "needrestart"];

/// The way back after a total loss of the server hangs on a few things that
/// must lie elsewhere (V-240): the operator confirms with a date that they do,
/// and is reminded after a year. `None`: confirmed.
#[must_use]
pub fn recovery_kit_warning(confirmed: Option<&str>, today: jiff::civil::Date) -> Option<String> {
    const HOW: &str = "see 'Total loss of the server' in docs/operations.md, then set RECOVERY_KIT_CHECKED = \"YYYY-MM-DD\" in config.toml";
    let Some(text) = confirmed.filter(|t| !t.is_empty()) else {
        return Some(format!(
            "Nobody has confirmed that the Borg passphrase and the access to the Pi are kept outside this server; {HOW}."
        ));
    };
    match text.parse::<jiff::civil::Date>() {
        Ok(date) if date > today => {
            Some(format!("RECOVERY_KIT_CHECKED lies in the future; {HOW}."))
        }
        Ok(date) if (today - date).get_days() > 365 => Some(format!(
            "What a total loss of the server needs was last checked on {date}; {HOW}."
        )),
        Ok(_) => None,
        Err(_) => Some(format!("RECOVERY_KIT_CHECKED is no date; {HOW}.")),
    }
}

/// `axiom check`: everything that must be in place before the first run;
/// changes nothing. `tool_missing` answers whether a program is absent.
#[must_use]
pub fn check(paths: &Paths, config: &Config, tool_missing: &dyn Fn(&str) -> bool) -> Report {
    let mut report = Report::default();
    for dir in [paths.state_dir(), paths.log_dir(), paths.run_dir()] {
        if !dir.is_dir() {
            report
                .errors
                .push(format!("{} is missing; run 'axiom setup'.", dir.display()));
        }
    }
    let (strange, leftovers) = crate::registry::unknown_in_state_dir(paths);
    if !strange.is_empty() {
        report.warnings.push(format!(
            "unknown files in {}: {} (not in the registry of kept files).",
            paths.state_dir().display(),
            strange.join(", ")
        ));
    }
    if !leftovers.is_empty() {
        let files: Vec<String> = leftovers
            .iter()
            .map(|name| paths.state_dir().join(name).display().to_string())
            .collect();
        report.warnings.push(format!(
            "files of removed features are left over; remove them: sudo rm {}",
            files.join(" ")
        ));
    }
    let units = crate::units::missing(paths, config.roles(), crate::web::enabled(paths));
    if !units.is_empty() {
        report.warnings.push(format!(
            "systemd units not in place: {}; run 'axiom setup'.",
            units.join(", ")
        ));
    }
    let roles = config.roles();
    let mut needed: Vec<&str> = Vec::new();
    if roles.has(Role::Service) {
        needed.extend(SERVICE_TOOLS);
    }
    if roles.has(Role::Storage) {
        needed.extend(STORAGE_TOOLS);
    }
    needed.dedup();
    for tool in needed {
        if tool_missing(tool) {
            report.errors.push(format!("{tool} is not installed."));
        }
    }
    if crate::tick::scope_enabled(paths) && tool_missing("systemd-run") {
        report.errors.push(
            "systemd-run is not installed, but the tick starts every job in a systemd scope; no job would start. Install systemd or set TICK_SYSTEMD_SCOPE = false."
                .to_owned(),
        );
    }
    for tool in SERVICE_USEFUL
        .into_iter()
        .filter(|_| roles.has(Role::Service))
        .filter(|tool| !(roles.has(Role::Storage) && STORAGE_TOOLS.contains(tool)))
    {
        if tool_missing(tool) {
            report.warnings.push(format!("{tool} is not installed."));
        }
    }
    if roles.has(Role::Service) {
        for list in List::ALL {
            if let Err(error) = lists::entries_quiet(paths, list, true) {
                report.errors.push(error.message().to_owned());
            }
        }
    }
    report.errors.extend(config.out_of_range());
    let schedule = crate::tick::conf::Config::load(paths);
    if let Some(error) = schedule.job_error {
        report.errors.push(error);
    }
    let gone = schedule.missing.iter();
    report.warnings.extend(
        (schedule.problems.iter().map(|p| p.text.clone()))
            .chain(gone.map(|name| crate::tick::command::gone_text(name)))
            .map(|text| format!("{text}.")),
    );
    if let Some(error) = schedule.error {
        report.errors.push(format!(
            "{}: {error}",
            crate::tick::conf::Config::file(paths).display()
        ));
    }
    report
}

mod order;
#[cfg(test)]
mod tests;
