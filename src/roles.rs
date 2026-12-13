//! The roles of a machine (V-078): `service-node` runs the services, the
//! maintenance and the backup of this machine, `storage-node` holds the
//! second copy and checks its disks. A machine can have both. The roles
//! decide which settings are required, which jobs run by default and which
//! timers exist; they never change how a job works.

use crate::paths::Paths;
use std::fmt;

/// One role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// Applications and services, system maintenance, monitoring, backup.
    Service,
    /// Data storage, receiving the backup, integrity checks, disk watch.
    Storage,
}

impl Role {
    /// All roles, in the order they are shown.
    pub const ALL: [Role; 2] = [Role::Service, Role::Storage];

    /// The name in `config.toml` and in messages.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Service => "service-node",
            Self::Storage => "storage-node",
        }
    }

    /// The role of a name; `None` for an unknown one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.name() == text)
    }

    const fn bit(self) -> u8 {
        match self {
            Self::Service => 1,
            Self::Storage => 2,
        }
    }
}

/// A set of roles.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Roles(u8);

impl fmt::Debug for Roles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Roles({})", self.names().join(", "))
    }
}

impl Roles {
    /// Both roles (what tests and the fallback of a broken file use).
    pub const ALL: Self = Self(1 | 2);

    /// The roles in `list`.
    #[must_use]
    pub fn of(list: &[Role]) -> Self {
        Self(list.iter().fold(0, |bits, role| bits | role.bit()))
    }

    /// True if `role` is in the set.
    #[must_use]
    pub const fn has(self, role: Role) -> bool {
        self.0 & role.bit() != 0
    }

    /// True if the set holds none.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// True if at least one of `list` is in the set.
    #[must_use]
    pub fn any_of(self, list: &[Role]) -> bool {
        list.iter().any(|role| self.has(*role))
    }

    /// The names, in the fixed order.
    #[must_use]
    pub fn names(self) -> Vec<&'static str> {
        Role::ALL
            .into_iter()
            .filter(|role| self.has(*role))
            .map(Role::name)
            .collect()
    }

    /// The roles written in `config.toml`, read without any check and
    /// without the owner rules: the tick must still know what to do when
    /// the configuration is broken. A missing or unreadable file or a
    /// list that names no known role gives [`Roles::ALL`], because doing too
    /// much for one night is better than doing nothing.
    #[must_use]
    pub fn read(paths: &Paths) -> Self {
        let text = std::fs::read_to_string(paths.config_dir().join("config.toml")).ok();
        let table = text.and_then(|text| text.parse::<toml::Table>().ok());
        let list = table
            .as_ref()
            .and_then(|table| table.get("ROLES"))
            .and_then(toml::Value::as_array);
        let roles = list.map_or(Self::default(), |list| {
            Self::of(
                &list
                    .iter()
                    .filter_map(toml::Value::as_str)
                    .filter_map(Role::parse)
                    .collect::<Vec<_>>(),
            )
        });
        if roles.is_empty() { Self::ALL } else { roles }
    }
}

impl fmt::Display for Roles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.names().join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for role in Role::ALL {
            assert_eq!(Role::parse(role.name()), Some(role));
        }
        assert_eq!(Role::parse("pi"), None);
    }

    #[test]
    fn sets_know_their_members() {
        let storage = Roles::of(&[Role::Storage]);
        assert!(storage.has(Role::Storage) && !storage.has(Role::Service));
        assert!(storage.any_of(&[Role::Service, Role::Storage]));
        assert!(!storage.any_of(&[Role::Service]));
        assert!(Roles::default().is_empty());
        assert_eq!(Roles::ALL.to_string(), "service-node, storage-node");
    }
}
