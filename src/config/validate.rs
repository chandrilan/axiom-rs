//! Type checks for setting values.

use super::schema::Type;

/// Checks a string value against a string-like type. Returns a short reason
/// on failure; the value itself is never part of the reason.
///
/// # Errors
/// Returns the reason why the value is invalid.
pub fn check_text(ty: Type, value: &str) -> Result<(), &'static str> {
    if value.contains(['\n', '\r']) {
        return Err("must be a single line");
    }
    let ok = match ty {
        Type::Hostname => is_hostname(value),
        Type::Email => is_email(value),
        Type::Path => value.starts_with('/') && !value.chars().any(char::is_control),
        Type::Mount => is_mount_point(value),
        Type::MountOrOff => value == "off" || is_mount_point(value),
        Type::MatrixRoom => {
            value.starts_with('!') && !value.chars().any(|c| c.is_whitespace() || c.is_control())
        }
        Type::Url => is_http_url(value),
        // Goes into a curl configuration, and "?hostname=…" is appended.
        Type::HttpsUrl => {
            value.starts_with("https://")
                && is_http_url(value)
                && !value.contains(['"', '\\', '?', '#', '@'])
        }
        Type::Username => is_username(value),
        Type::String | Type::Secret => true,
        Type::Integer | Type::YesNo | Type::Roles => return Err("has the wrong TOML type"),
    };
    if ok {
        Ok(())
    } else {
        Err("has an invalid format")
    }
}

/// An absolute, normalized path without whitespace; not `/` itself, which is
/// always mounted and so would prove nothing.
fn is_mount_point(value: &str) -> bool {
    value.strip_prefix('/').is_some_and(|rest| {
        rest.split('/').all(|part| !matches!(part, "" | "." | ".."))
            && !rest.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

fn is_hostname(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

fn is_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !local.chars().any(|c| c.is_whitespace() || c == '@')
        && is_hostname(domain)
}

fn is_http_url(value: &str) -> bool {
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with('/')
            && !value.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

fn is_username(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostnames() {
        assert!(check_text(Type::Hostname, "server.example.org").is_ok());
        assert!(check_text(Type::Hostname, "-bad.example.org").is_err());
        assert!(check_text(Type::Hostname, "a..b").is_err());
        assert!(check_text(Type::Hostname, "under_score.example").is_err());
    }

    #[test]
    fn emails() {
        assert!(check_text(Type::Email, "me@example.org").is_ok());
        assert!(check_text(Type::Email, "me@").is_err());
        assert!(check_text(Type::Email, "me example@example.org").is_err());
    }

    #[test]
    fn paths_must_be_absolute() {
        assert!(check_text(Type::Path, "/mnt/data").is_ok());
        assert!(check_text(Type::Path, "mnt/data").is_err());
    }

    #[test]
    fn mount_points_are_normalized_and_only_the_data_disk_can_be_off() {
        assert!(check_text(Type::Mount, "/mnt/data-backup").is_ok());
        for bad in ["/", "/mnt/", "/mnt//x", "/mnt/../x", "/a b", "mnt", "off"] {
            assert!(check_text(Type::Mount, bad).is_err(), "{bad}");
        }
        assert!(check_text(Type::MountOrOff, "off").is_ok());
        assert!(check_text(Type::MountOrOff, "/srv/data").is_ok());
        assert!(check_text(Type::MountOrOff, "/").is_err());
    }

    #[test]
    fn matrix_rooms_start_with_a_bang_and_have_no_whitespace() {
        assert!(check_text(Type::MatrixRoom, "!abc:example.org").is_ok());
        assert!(check_text(Type::MatrixRoom, "abc:example.org").is_err());
        assert!(check_text(Type::MatrixRoom, "!abc :example.org").is_err());
    }

    #[test]
    fn urls_need_a_scheme_and_a_host() {
        assert!(check_text(Type::Url, "https://matrix.example.org").is_ok());
        assert!(check_text(Type::Url, "http://localhost:8008").is_ok());
        assert!(check_text(Type::Url, "ftp://example.org").is_err());
        assert!(check_text(Type::Url, "https://").is_err());
        assert!(check_text(Type::Url, "https:///path").is_err());
        assert!(check_text(Type::HttpsUrl, "https://dyn.example.org/nic/update").is_ok());
        assert!(check_text(Type::HttpsUrl, "http://dyn.example.org/nic/update").is_err());
        assert!(check_text(Type::HttpsUrl, "https://dyn.example.org/up?a=b").is_err());
        assert!(check_text(Type::HttpsUrl, "https://dyn.example.org/\"x").is_err());
    }

    #[test]
    fn usernames() {
        assert!(check_text(Type::Username, "admin_1").is_ok());
        assert!(check_text(Type::Username, "Admin").is_err());
        assert!(check_text(Type::Username, "1admin").is_err());
    }

    #[test]
    fn multi_line_values_are_rejected() {
        assert!(check_text(Type::String, "a\nb").is_err());
    }
}
