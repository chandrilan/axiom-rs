//! AXIOM 2 library: all behaviour lives here, the binary is a thin CLI.
//!
//! The crate is a skeleton (phase B of `docs/planung/rust-neubau.md`);
//! nothing in here is productive yet.

/// Returns the crate version, shown by `axiom --version`.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_is_semver_shaped() {
        let parts: Vec<&str> = version().split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
    }
}
