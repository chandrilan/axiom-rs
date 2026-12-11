//! Removal of secrets from every text that is logged, sent or stored.

use std::sync::{Arc, RwLock};

/// Secrets shorter than this are not registered (too many false hits).
pub const MIN_SECRET_LEN: usize = 6;

/// Replacement text for a removed secret.
pub const REDACTED: &str = "[REDACTED]";

/// A shared, cheaply clonable set of known secret values.
#[derive(Clone, Debug, Default)]
pub struct Redactor {
    secrets: Arc<RwLock<Vec<String>>>,
}

impl Redactor {
    /// Creates an empty redactor.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a secret value; values shorter than six characters and
    /// multi-line values are ignored.
    pub fn register(&self, secret: &str) {
        if secret.chars().count() < MIN_SECRET_LEN || secret.contains('\n') {
            return;
        }
        // A poisoned lock still holds a valid list: keep using it.
        let mut secrets = self
            .secrets
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !secrets.iter().any(|known| known == secret) {
            secrets.push(secret.to_owned());
            // Longest first, so a secret that contains another one is
            // replaced as a whole.
            secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        }
    }

    /// Returns `text` with every registered secret replaced.
    #[must_use]
    pub fn apply(&self, text: &str) -> String {
        // Fail closed: a poisoned lock must never return the text as it is.
        let secrets = self
            .secrets
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = text.to_owned();
        for secret in secrets.iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), REDACTED);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_secrets_are_replaced_everywhere() {
        let redactor = Redactor::new();
        redactor.register("hunter2hunter2");
        assert_eq!(
            redactor.apply("pw=hunter2hunter2 and again hunter2hunter2"),
            "pw=[REDACTED] and again [REDACTED]"
        );
    }

    #[test]
    fn a_poisoned_lock_does_not_let_secrets_through() {
        let redactor = Redactor::new();
        redactor.register("hunter2hunter2");
        let clone = redactor.clone();
        let _ = std::thread::spawn(move || {
            let _guard = clone.secrets.write().unwrap();
            panic!("poison the lock");
        })
        .join();
        assert_eq!(redactor.apply("pw hunter2hunter2"), "pw [REDACTED]");
        redactor.register("another-secret");
        assert_eq!(redactor.apply("another-secret"), "[REDACTED]");
    }

    #[test]
    fn short_secrets_are_not_registered() {
        let redactor = Redactor::new();
        redactor.register("abc12");
        assert_eq!(redactor.apply("abc12"), "abc12");
    }

    #[test]
    fn the_longest_secret_wins_when_one_contains_another() {
        let redactor = Redactor::new();
        redactor.register("secret");
        redactor.register("secret-extended");
        assert_eq!(redactor.apply("x secret-extended y"), "x [REDACTED] y");
    }

    #[test]
    fn clones_share_the_same_secrets() {
        let redactor = Redactor::new();
        let other = redactor.clone();
        redactor.register("shared-secret");
        assert_eq!(other.apply("shared-secret"), "[REDACTED]");
    }
}
