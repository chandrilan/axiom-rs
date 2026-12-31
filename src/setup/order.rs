//! `config.toml` in one order, by topic (V-511): every setting stands below
//! the heading of its group, with the comments above it. The tables stay as
//! they are.

/// Headings and their settings, in the order of the file.
pub(super) const GROUPS: [(&str, &[&str]); 10] = [
    (
        "This machine",
        &["CONFIG_VERSION", "ROLES", "HOSTNAME", "ADMIN_USER"],
    ),
    (
        "Messages",
        &[
            "EMAIL_ADDRESS",
            "NTFY_URL",
            "MATRIX_URL",
            "MATRIX_ROOM_INFO",
            "MATRIX_ROOM_ALERT",
            "MATRIX_ROOM_VERSIONS",
            "HEARTBEAT_URL",
        ],
    ),
    (
        "Disks and snapshots",
        &[
            "BACKUP_MOUNT",
            "DATA_MOUNT",
            "BTRFS_MOUNTS",
            "DEFRAG_FOLDERS",
            "BTRFS_REJOIN",
            "BTRFS_DEGRADED_AFTER_SECONDS",
            "SNAPSHOT_PATHS",
            "SNAPSHOT_KEEP_NIGHTS",
        ],
    ),
    (
        "Backup",
        &[
            "BORG_REPO",
            "BACKUP_KEEP_DAILY",
            "BACKUP_KEEP_MONTHLY",
            "BACKUP_CREATE_LIMIT_HOURS",
            "BACKUP_PRUNE_LIMIT_HOURS",
            "BACKUP_COMPACT_LIMIT_HOURS",
            "BORG_RESTORE_SAMPLE",
            "RECOVERY_KIT_CHECKED",
        ],
    ),
    (
        "Copy to the other machine",
        &[
            "OFFSITE_WAIT_SECONDS",
            "OFFSITE_MAX_AGE_SECONDS",
            "OFFSITE_PULL_OVERDUE_SECONDS",
            "OFFSITE_MAX_SESSION_SECONDS",
        ],
    ),
    (
        "Fetching the copy",
        &[
            "STORAGE_MOUNT",
            "OFFSITE_TARGET",
            "OFFSITE_PORT",
            "OFFSITE_KEY",
            "PULL_LIMIT_HOURS",
            "PULL_IDLE_MINUTES",
            "PULL_KEEP_DAILY",
            "PULL_KEEP_WEEKLY",
            "PULL_KEEP_MONTHLY",
            "PULL_KEEP_STALE",
        ],
    ),
    (
        "Nightly run",
        &[
            "NIGHTLY_LATEST_START",
            "NIGHTLY_LATEST_RESTART",
            "NIGHTLY_SKIP",
            "NIGHTLY_WARN_AT",
            "NIGHTLY_RUNTIME_WARN_FACTOR",
            "NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES",
            "MISSED_RUN_HOURS",
        ],
    ),
    (
        "Monitoring",
        &[
            "MONITOR_THRESHOLD",
            "MONITOR_REMIND_HOURS",
            "MONITOR_MAINT_GRACE_MINUTES",
            "MONITOR_STOPPED_MINUTES",
            "MONITOR_BACKUP_MAX_HOURS",
            "MONITOR_TLS_MIN_DAYS",
            "MONITOR_MEMORY_MIN_MB",
            "MONITOR_INODE_PERCENT",
            "LOAD_MINUTES",
            "CPU_BUSY_MINUTES",
            "TEMP_CPU_WARN",
            "TEMP_DISK_WARN",
        ],
    ),
    (
        "Nextcloud AIO",
        &[
            "AIO_ENABLED",
            "AIO_OWN_BACKUP",
            "NEXTCLOUD_APP_UPDATE_WEEKDAY",
        ],
    ),
    (
        "AXIOM itself",
        &[
            "SELF_UPDATE_BUILD_USER",
            "SELF_UPDATE_REPO",
            "TICK_SYSTEMD_SCOPE",
        ],
    ),
];

/// The heading of what AXIOM does not know.
const OTHER: &str = "Other";

fn heading(title: &str) -> String {
    format!("# --- {title} ---")
}

/// A heading AXIOM wrote itself: it is written anew where it belongs.
fn is_own_heading(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("# added by AXIOM ") && line.ends_with("(config sync)")
        || GROUPS
            .iter()
            .map(|(title, _)| *title)
            .chain([OTHER])
            .any(|title| line == heading(title))
}

/// Where a key stands: group and place in it.
fn place(key: &str) -> (usize, usize) {
    GROUPS
        .iter()
        .enumerate()
        .find_map(|(group, (_, keys))| Some((group, keys.iter().position(|k| *k == key)?)))
        .unwrap_or((GROUPS.len(), 0))
}

/// The key of a commented setting AXIOM knows, such as `# AIO_ENABLED = true`.
fn commented_key(line: &str) -> Option<&str> {
    let (key, value) = line.trim().strip_prefix('#')?.split_once('=')?;
    let key = key.trim();
    (place(key).0 < GROUPS.len()
        && format!("v = {}", value.trim())
            .parse::<toml::Table>()
            .is_ok())
    .then_some(key)
}

/// A setting with the comments above it.
struct Entry {
    place: (usize, usize),
    text: String,
}

/// `text` with its top-level settings in the order of [`GROUPS`]. `None` if
/// the result would not say the same: the file then stays.
pub(super) fn ordered(text: &str) -> Option<String> {
    let before = text.parse::<toml::Table>().ok()?;
    let lines: Vec<&str> = text.lines().collect();
    // The comments at the very top that a blank line ends describe the file.
    let preamble = lines
        .iter()
        .position(|l| !l.trim_start().starts_with('#') || is_own_heading(l))
        .filter(|at| lines[*at].trim().is_empty())
        .unwrap_or(0);
    let mut entries: Vec<Entry> = Vec::new();
    let mut comments: Vec<&str> = Vec::new();
    let mut at = preamble;
    while at < lines.len() {
        let line = lines[at];
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            break;
        }
        at += 1;
        if trimmed.is_empty() {
            // Blank lines inside a block of own comments stay.
            if !comments.is_empty() {
                comments.push("");
            }
        } else if is_own_heading(line) {
        } else if let Some(key) = commented_key(line) {
            entries.push(entry(place(key), &mut comments, line));
        } else if trimmed.starts_with('#') {
            comments.push(line);
        } else {
            // A value may run over several lines.
            let mut value = line.to_owned();
            while value.parse::<toml::Table>().is_err() && at < lines.len() {
                value.push('\n');
                value.push_str(lines[at]);
                at += 1;
            }
            let table = value.parse::<toml::Table>().ok()?;
            let key = table.keys().next()?;
            entries.push(entry(place(key), &mut comments, &value));
        }
    }
    // Comments right above the first table belong to it; those a blank line
    // parts from it stay at the end of the settings.
    let mut rest_from = comments.len();
    if at < lines.len() {
        while rest_from > 0 && !comments[rest_from - 1].is_empty() {
            rest_from -= 1;
        }
    }
    let above_table = comments.split_off(rest_from);
    while comments.last().is_some_and(|l| l.is_empty()) {
        comments.pop();
    }

    let mut out: Vec<String> = lines[..preamble].iter().map(|l| (*l).to_owned()).collect();
    entries.sort_by_key(|e| e.place);
    let mut group = None;
    for entry in entries {
        if group != Some(entry.place.0) {
            group = Some(entry.place.0);
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(heading(GROUPS.get(entry.place.0).map_or(OTHER, |g| g.0)));
        }
        out.push(entry.text);
    }
    for part in [comments, {
        let mut tables = above_table;
        tables.extend_from_slice(&lines[at..]);
        tables
    }] {
        if !part.is_empty() {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.extend(part.into_iter().map(str::to_owned));
        }
    }
    let mut result = out.join("\n");
    result.push('\n');
    (result.parse::<toml::Table>().ok() == Some(before)).then_some(result)
}

fn entry(place: (usize, usize), comments: &mut Vec<&str>, line: &str) -> Entry {
    let mut text = String::new();
    for comment in comments.drain(..) {
        text.push_str(comment);
        text.push('\n');
    }
    text.push_str(line);
    Entry { place, text }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Kind, SCHEMA};

    #[test]
    fn every_setting_of_the_file_has_exactly_one_group() {
        let grouped: Vec<&str> = GROUPS.iter().flat_map(|g| g.1.iter().copied()).collect();
        for setting in SCHEMA.iter().filter(|s| s.kind == Kind::Local) {
            assert_eq!(
                grouped.iter().filter(|k| **k == setting.key).count(),
                1,
                "{}",
                setting.key
            );
        }
    }

    #[test]
    fn settings_move_to_their_group_with_their_comments_and_tables_stay() {
        let old = "# AXIOM configuration. Empty value = not set.\n\n\
            CONFIG_VERSION = 1\n\
            MONITOR_THRESHOLD = 3\n\
            MY_OWN = 1\n\n\
            # added by AXIOM 0.30.0 (config sync)\n\n\
            # added by AXIOM 0.31.0 (config sync)\n\
            # the big disk\n\
            BACKUP_MOUNT = \"/mnt/backup\"\n\
            SNAPSHOT_PATHS = [\n  \"/home\",\n]\n\
            # AIO_ENABLED = false\n\
            HOSTNAME = \"box\" # mine\n\n\
            # my lists\n\
            [backup]\n\
            targets = [\"/home\"]\n";
        let new = ordered(old).unwrap();
        assert_eq!(
            new,
            "# AXIOM configuration. Empty value = not set.\n\n\
            # --- This machine ---\n\
            CONFIG_VERSION = 1\n\
            HOSTNAME = \"box\" # mine\n\n\
            # --- Disks and snapshots ---\n\
            # the big disk\n\
            BACKUP_MOUNT = \"/mnt/backup\"\n\
            SNAPSHOT_PATHS = [\n  \"/home\",\n]\n\n\
            # --- Monitoring ---\n\
            MONITOR_THRESHOLD = 3\n\n\
            # --- Nextcloud AIO ---\n\
            # AIO_ENABLED = false\n\n\
            # --- Other ---\n\
            MY_OWN = 1\n\n\
            # my lists\n\
            [backup]\n\
            targets = [\"/home\"]\n"
        );
        // A second time nothing moves.
        assert_eq!(ordered(&new).unwrap(), new);
    }
}
