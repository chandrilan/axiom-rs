//! The settings schema: which key lives in which file and what type it has.
//!
//! The ranges of the numbers stand here as well ([`RANGES`], V-260): the
//! modules that use a setting read them from here, so that `config validate`
//! says by day what would otherwise stop the backup at night.

/// The file a setting belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `config.toml`
    Local,
    /// `secrets.toml`
    Secret,
}

/// The type a value must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Hostname,
    Email,
    Path,
    /// A mount point: absolute, normalized, not `/`.
    Mount,
    /// A mount point or the word `off`.
    MountOrOff,
    MatrixRoom,
    Url,
    /// An address that gets credentials: https only.
    HttpsUrl,
    Username,
    /// A non-negative TOML integer.
    Integer,
    /// A TOML boolean.
    YesNo,
    /// A single-line string.
    String,
    /// A single-line string that is never logged.
    Secret,
    /// A TOML array of role names (`service-node`, `storage-node`).
    Roles,
}

/// One entry of the schema.
#[derive(Clone, Copy, Debug)]
pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    pub required: bool,
    /// The roles a machine needs the setting for (V-078, V-081): `config
    /// sync` writes it, and a required one must have a value, only there.
    pub scope: Scope,
    pub ty: Type,
}

/// Which machines a setting belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every machine.
    Both,
    /// Only a machine with the `service-node` role.
    Service,
    /// Only a machine with the `storage-node` role.
    Storage,
}

impl Setting {
    /// True if the setting has a meaning on a machine with `roles`.
    #[must_use]
    pub fn belongs_to(&self, roles: crate::roles::Roles) -> bool {
        match self.scope {
            Scope::Both => true,
            Scope::Service => roles.has(crate::roles::Role::Service),
            Scope::Storage => roles.has(crate::roles::Role::Storage),
        }
    }

    /// True if the setting must have a value on a machine with `roles`.
    #[must_use]
    pub fn needed_for(&self, roles: crate::roles::Roles) -> bool {
        self.required && self.belongs_to(roles)
    }

    /// True for a setting only the service-node role has.
    #[must_use]
    pub fn service_only(&self) -> bool {
        self.scope == Scope::Service
    }
}

const fn setting(key: &'static str, kind: Kind, required: bool, scope: Scope, ty: Type) -> Setting {
    Setting {
        key,
        kind,
        required,
        scope,
        ty,
    }
}

/// A setting of every machine.
const fn local(key: &'static str, required: bool, ty: Type) -> Setting {
    setting(key, Kind::Local, required, Scope::Both, ty)
}

/// A required setting only the service-node role needs.
const fn service(key: &'static str, ty: Type) -> Setting {
    setting(key, Kind::Local, true, Scope::Service, ty)
}

/// An optional setting only the service-node role has.
const fn service_opt(key: &'static str, ty: Type) -> Setting {
    setting(key, Kind::Local, false, Scope::Service, ty)
}

/// A required setting only the storage-node role needs.
const fn storage(key: &'static str, ty: Type) -> Setting {
    setting(key, Kind::Local, true, Scope::Storage, ty)
}

/// An optional setting only the storage-node role has.
const fn storage_opt(key: &'static str, ty: Type) -> Setting {
    setting(key, Kind::Local, false, Scope::Storage, ty)
}

const fn secret(key: &'static str, required: bool) -> Setting {
    setting(key, Kind::Secret, required, Scope::Both, Type::Secret)
}

/// A required secret only the service-node role needs.
const fn service_secret(key: &'static str) -> Setting {
    setting(key, Kind::Secret, true, Scope::Service, Type::Secret)
}

/// The only supported value of `CONFIG_VERSION`.
pub const CONFIG_VERSION: i64 = 1;

/// All known settings (the Bash schema plus the two signup settings).
pub const SCHEMA: &[Setting] = &[
    local("CONFIG_VERSION", true, Type::Integer),
    local("ROLES", true, Type::Roles),
    local("HOSTNAME", true, Type::Hostname),
    // At least one message channel must be set up: `missing_channel` (V-302).
    local("EMAIL_ADDRESS", false, Type::Email),
    service_opt("ADMIN_USER", Type::Username),
    service_opt("CADDY_EXTRA_CONF", Type::Path),
    local("MATRIX_URL", false, Type::Url),
    local("MATRIX_ROOM_INFO", false, Type::MatrixRoom),
    local("MATRIX_ROOM_ALERT", false, Type::MatrixRoom),
    service_opt("MATRIX_ROOM_VERSIONS", Type::MatrixRoom),
    local("NTFY_URL", false, Type::Url),
    local("HEARTBEAT_URL", false, Type::Url),
    service_opt("RECOVERY_KIT_CHECKED", Type::String),
    service_opt("BACKUP_KEEP_DAILY", Type::Integer),
    service_opt("BACKUP_KEEP_MONTHLY", Type::Integer),
    service_opt("BACKUP_CREATE_LIMIT_HOURS", Type::Integer),
    service_opt("BACKUP_PRUNE_LIMIT_HOURS", Type::Integer),
    service_opt("BACKUP_COMPACT_LIMIT_HOURS", Type::Integer),
    service_opt("OFFSITE_WAIT_SECONDS", Type::Integer),
    service_opt("OFFSITE_MAX_AGE_SECONDS", Type::Integer),
    service_opt("OFFSITE_PULL_OVERDUE_SECONDS", Type::Integer),
    service_opt("NIGHTLY_RUNTIME_WARN_FACTOR", Type::Integer),
    service_opt("NIGHTLY_LATEST_START", Type::String),
    service_opt("NIGHTLY_SKIP", Type::String),
    service_opt("NIGHTLY_WARN_AT", Type::String),
    service_opt("NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES", Type::Integer),
    service_opt("OFFSITE_MAX_SESSION_SECONDS", Type::Integer),
    service_opt("BACKUP_MOUNT", Type::Mount),
    service_opt("DATA_MOUNT", Type::MountOrOff),
    service("BORG_REPO", Type::Path),
    service_secret("BORG_PASSPHRASE"),
    secret("MATRIX_TOKEN", false),
    secret("NTFY_TOKEN", false),
    service_opt("LIVEKIT_ENV_FILE", Type::Path),
    service_opt("LIVEKIT_COMPOSE_FILE", Type::Path),
    local("MONITOR_THRESHOLD", false, Type::Integer),
    local("MONITOR_REMIND_HOURS", false, Type::Integer),
    local("MONITOR_MAINT_GRACE_MINUTES", false, Type::Integer),
    service_opt("AIO_ENABLED", Type::YesNo),
    service_opt("NEXTCLOUD_APP_UPDATE_WEEKDAY", Type::Integer),
    local("MISSED_RUN_HOURS", false, Type::Integer),
    local("MONITOR_BACKUP_MAX_HOURS", false, Type::Integer),
    local("MONITOR_TLS_MIN_DAYS", false, Type::Integer),
    local("MONITOR_MEMORY_MIN_MB", false, Type::Integer),
    local("MONITOR_INODE_PERCENT", false, Type::Integer),
    local("LOAD_MINUTES", false, Type::Integer),
    service_opt("BORG_RESTORE_SAMPLE", Type::YesNo),
    service_opt("TIMESHIFT_ENABLED", Type::YesNo),
    service_opt("TIMESHIFT_SNAPSHOT_DIR", Type::Path),
    service_opt("TIMESHIFT_MIN_FREE_GIB", Type::Integer),
    service_opt("TIMESHIFT_KEEP_DAILY", Type::Integer),
    service_opt("TIMESHIFT_RETRY_PAUSES", Type::String),
    service_opt("TIMESHIFT_CREATE_LIMIT_MINUTES", Type::Integer),
    service_opt("TIMESHIFT_KEEP_WEEKLY", Type::Integer),
    service_opt("DYNDNS_UPDATE_URL", Type::HttpsUrl),
    service_opt("DYNDNS_ROUTER", Type::Hostname),
    service_opt("GITHUB_MIRROR_DIR", Type::Path),
    service_opt("GITHUB_MIRROR_MOUNT", Type::Path),
    service_opt("GITHUB_TOKEN_FILE", Type::Path),
    local("SELF_UPDATE_BUILD_USER", false, Type::Username),
    local("SELF_UPDATE_REPO", false, Type::Path),
    local("TICK_SYSTEMD_SCOPE", false, Type::YesNo),
    storage_opt("STORAGE_MOUNT", Type::Path),
    storage("OFFSITE_TARGET", Type::String),
    storage_opt("OFFSITE_PORT", Type::String),
    storage_opt("OFFSITE_KEY", Type::Path),
    storage_opt("PULL_LIMIT_HOURS", Type::Integer),
    storage_opt("PULL_IDLE_MINUTES", Type::Integer),
    storage_opt("PULL_KEEP_DAILY", Type::Integer),
    storage_opt("PULL_KEEP_WEEKLY", Type::Integer),
    storage_opt("PULL_KEEP_MONTHLY", Type::Integer),
    storage_opt("PULL_KEEP_STALE", Type::Integer),
    secret("GITHUB_TOKEN", false),
];

/// The smallest and the largest value of every number (key, low, high).
pub const RANGES: &[(&str, u64, u64)] = &[
    ("BACKUP_KEEP_DAILY", 1, 365),
    ("BACKUP_KEEP_MONTHLY", 0, 120),
    ("BACKUP_CREATE_LIMIT_HOURS", 1, 72),
    ("BACKUP_PRUNE_LIMIT_HOURS", 1, 24),
    ("BACKUP_COMPACT_LIMIT_HOURS", 1, 24),
    // The limits stay inside what the Pi accepts (idle timeout 7200 s,
    // transfer limit 72000 s): a larger value could only end in a timeout.
    ("OFFSITE_WAIT_SECONDS", 0, 7_000),
    ("OFFSITE_MAX_AGE_SECONDS", 3_600, 604_800),
    ("OFFSITE_MAX_SESSION_SECONDS", 600, 72_000),
    ("OFFSITE_PULL_OVERDUE_SECONDS", 43_200, 604_800),
    ("NIGHTLY_RUNTIME_WARN_FACTOR", 2, 10),
    ("NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES", 10, 720),
    ("NEXTCLOUD_APP_UPDATE_WEEKDAY", 0, 7),
    ("MONITOR_THRESHOLD", 1, 6),
    ("MONITOR_REMIND_HOURS", 0, 168),
    ("MONITOR_MAINT_GRACE_MINUTES", 0, 120),
    ("MISSED_RUN_HOURS", 25, 168),
    ("MONITOR_BACKUP_MAX_HOURS", 6, 720),
    ("MONITOR_TLS_MIN_DAYS", 1, 60),
    ("MONITOR_MEMORY_MIN_MB", 50, 8_192),
    ("MONITOR_INODE_PERCENT", 50, 99),
    ("LOAD_MINUTES", 10, 720),
    ("TIMESHIFT_MIN_FREE_GIB", 0, 999_999),
    ("TIMESHIFT_KEEP_DAILY", 1, 999),
    ("TIMESHIFT_KEEP_WEEKLY", 0, 999),
    ("TIMESHIFT_CREATE_LIMIT_MINUTES", 5, 360),
    ("PULL_LIMIT_HOURS", 1, 72),
    ("PULL_IDLE_MINUTES", 1, 60),
    ("PULL_KEEP_DAILY", 1, 365),
    ("PULL_KEEP_WEEKLY", 0, 104),
    ("PULL_KEEP_MONTHLY", 0, 120),
    ("PULL_KEEP_STALE", 1, 30),
];

/// The range of a number; everything for a key without one (a test keeps
/// the list complete).
#[must_use]
pub fn range(key: &str) -> (u64, u64) {
    RANGES
        .iter()
        .find(|(name, _, _)| *name == key)
        .map_or((0, u64::MAX), |(_, low, high)| (*low, *high))
}

/// The settings Matrix needs: all of them or none.
const MATRIX: [&str; 4] = [
    "MATRIX_URL",
    "MATRIX_ROOM_INFO",
    "MATRIX_ROOM_ALERT",
    "MATRIX_TOKEN",
];

/// What is missing for a message channel (V-302): Matrix, mail or ntfy must
/// be set up, and Matrix completely or not at all. `is_set` says whether a
/// setting has a value.
#[must_use]
pub fn missing_channel(is_set: impl Fn(&str) -> bool) -> Vec<String> {
    let open: Vec<&str> = MATRIX.into_iter().filter(|key| !is_set(key)).collect();
    if open.len() < MATRIX.len() {
        return open
            .iter()
            .map(|key| format!("{key}: is required as soon as another Matrix setting is set"))
            .collect();
    }
    if is_set("EMAIL_ADDRESS") || is_set("NTFY_URL") {
        return Vec::new();
    }
    vec![format!(
        "no message channel: set NTFY_URL, EMAIL_ADDRESS or Matrix ({})",
        MATRIX.join(", ")
    )]
}

/// Looks up a setting by key.
#[must_use]
pub fn find(key: &str) -> Option<&'static Setting> {
    SCHEMA.iter().find(|setting| setting.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn keys_are_unique_and_well_formed() {
        let mut seen = HashSet::new();
        for setting in SCHEMA {
            assert!(seen.insert(setting.key), "duplicate key {}", setting.key);
            assert!(
                setting.key.starts_with(|c: char| c.is_ascii_uppercase())
                    && setting
                        .key
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'),
                "bad key {}",
                setting.key
            );
        }
    }

    #[test]
    fn secrets_have_the_secret_type_and_only_they_do() {
        for setting in SCHEMA {
            assert_eq!(
                setting.kind == Kind::Secret,
                setting.ty == Type::Secret,
                "{}",
                setting.key
            );
        }
    }

    #[test]
    fn the_required_settings_are_the_common_ones_plus_the_service_ones() {
        let required: Vec<_> = SCHEMA
            .iter()
            .filter(|s| s.required)
            .map(|s| s.key)
            .collect();
        assert_eq!(
            required,
            [
                "CONFIG_VERSION",
                "ROLES",
                "HOSTNAME",
                "BORG_REPO",
                "BORG_PASSPHRASE",
                "OFFSITE_TARGET",
            ]
        );
        let service_only: Vec<_> = SCHEMA
            .iter()
            .filter(|s| s.service_only() && s.required)
            .map(|s| s.key)
            .collect();
        assert_eq!(service_only, ["BORG_REPO", "BORG_PASSPHRASE"]);
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;

    #[test]
    fn every_number_has_a_range_and_every_range_a_number() {
        for setting in SCHEMA {
            let number = setting.ty == Type::Integer && setting.key != "CONFIG_VERSION";
            assert_eq!(
                RANGES.iter().filter(|r| r.0 == setting.key).count(),
                usize::from(number),
                "{}",
                setting.key
            );
        }
        for (key, low, high) in RANGES {
            assert!(find(key).is_some() && low < high, "{key}");
        }
    }
}
