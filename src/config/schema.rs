//! The settings schema: which key lives in which file and what type it has.
//!
//! Ranges (min/max) are not part of the schema; the modules that use a
//! setting check them (as in the Bash version).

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
    Uuid,
    MatrixRoom,
    Url,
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
    /// Required only on a machine with the `service-node` role (V-078); a
    /// pure `storage-node` may leave it out.
    pub service_only: bool,
    pub ty: Type,
}

impl Setting {
    /// True if the setting must have a value on a machine with `roles`.
    #[must_use]
    pub fn needed_for(&self, roles: crate::roles::Roles) -> bool {
        self.required && (!self.service_only || roles.has(crate::roles::Role::Service))
    }
}

const fn local(key: &'static str, required: bool, ty: Type) -> Setting {
    Setting {
        key,
        kind: Kind::Local,
        required,
        service_only: false,
        ty,
    }
}

/// A setting only the service-node role needs.
const fn service(key: &'static str, ty: Type) -> Setting {
    Setting {
        key,
        kind: Kind::Local,
        required: true,
        service_only: true,
        ty,
    }
}

const fn secret(key: &'static str, required: bool) -> Setting {
    Setting {
        key,
        kind: Kind::Secret,
        required,
        service_only: false,
        ty: Type::Secret,
    }
}

/// A secret only the service-node role needs.
const fn service_secret(key: &'static str) -> Setting {
    Setting {
        key,
        kind: Kind::Secret,
        required: true,
        service_only: true,
        ty: Type::Secret,
    }
}

/// The only supported value of `CONFIG_VERSION`.
pub const CONFIG_VERSION: i64 = 1;

/// All known settings (the Bash schema plus the two signup settings).
pub const SCHEMA: &[Setting] = &[
    local("CONFIG_VERSION", true, Type::Integer),
    local("ROLES", true, Type::Roles),
    local("HOSTNAME", true, Type::Hostname),
    service("EMAIL_ADDRESS", Type::Email),
    local("ADMIN_USER", false, Type::Username),
    local("CADDY_EXTRA_CONF", false, Type::Path),
    local("USER_HOME", false, Type::String),
    local("HOSTNAME_HOME", false, Type::Hostname),
    local("USER_BETA", false, Type::String),
    local("HOSTNAME_BETA", false, Type::Hostname),
    local("MATRIX_URL", true, Type::Url),
    local("MATRIX_ROOM_INFO", true, Type::MatrixRoom),
    local("MATRIX_ROOM_ALERT", true, Type::MatrixRoom),
    local("OFFSITE_WAIT_SECONDS", false, Type::Integer),
    local("OFFSITE_MAX_AGE_SECONDS", false, Type::Integer),
    local("OFFSITE_PULL_OVERDUE_SECONDS", false, Type::Integer),
    local("NIGHTLY_RUNTIME_WARN_FACTOR", false, Type::Integer),
    local("NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES", false, Type::Integer),
    local("OFFSITE_MAX_SESSION_SECONDS", false, Type::Integer),
    service("BORG_REPO", Type::Path),
    service_secret("BORG_PASSPHRASE"),
    secret("MATRIX_TOKEN", true),
    secret("PASSWORD_HOME", false),
    secret("PASSWORD_BETA", false),
    local("AIO_BORG_REPO", false, Type::Path),
    local("LIVEKIT_ENV_FILE", false, Type::Path),
    local("LIVEKIT_COMPOSE_FILE", false, Type::Path),
    local("MONITOR_THRESHOLD", false, Type::Integer),
    local("MONITOR_REMIND_HOURS", false, Type::Integer),
    local("MONITOR_MAINT_GRACE_MINUTES", false, Type::Integer),
    local("NEXTCLOUD_APP_UPDATE_WEEKDAY", false, Type::Integer),
    local("MISSED_RUN_HOURS", false, Type::Integer),
    secret("AIO_BORG_PASSPHRASE", false),
    local("BORG_RESTORE_SAMPLE", false, Type::YesNo),
    local("TIMESHIFT_ENABLED", false, Type::YesNo),
    local("TIMESHIFT_SNAPSHOT_DIR", false, Type::Path),
    local("TIMESHIFT_MIN_FREE_GIB", false, Type::Integer),
    local("TIMESHIFT_KEEP_DAILY", false, Type::Integer),
    local("TIMESHIFT_KEEP_WEEKLY", false, Type::Integer),
    local("SIGNUPS_COMPOSE_FILE", false, Type::Path),
    local("SIGNUPS_NOTIFY_DIR", false, Type::Path),
    local("SELF_UPDATE_BUILD_USER", false, Type::Username),
    local("SELF_UPDATE_REPO", false, Type::Path),
    local("TICK_SYSTEMD_SCOPE", false, Type::YesNo),
    local("STORAGE_MOUNT", false, Type::Path),
    secret("GITHUB_TOKEN", false),
];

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
                "EMAIL_ADDRESS",
                "MATRIX_URL",
                "MATRIX_ROOM_INFO",
                "MATRIX_ROOM_ALERT",
                "BORG_REPO",
                "BORG_PASSPHRASE",
                "MATRIX_TOKEN",
            ]
        );
        let service_only: Vec<_> = SCHEMA
            .iter()
            .filter(|s| s.service_only)
            .map(|s| s.key)
            .collect();
        assert_eq!(
            service_only,
            ["EMAIL_ADDRESS", "BORG_REPO", "BORG_PASSPHRASE"]
        );
    }
}
