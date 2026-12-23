//! An invalid configuration that lasts (V-317). Without a valid file the
//! monitor cannot start and knows no message channel, so nobody would hear of
//! it. Every good run therefore keeps the channel it used; a run that cannot
//! read the configuration sends one alert through it after [`ALERT_AFTER`].

use crate::fsutil::write_atomic;
use crate::notify::{Channel, Level, Notify, Settings, Why};
use crate::paths::Paths;
use std::fs;

/// Seconds an invalid file is taken for one that is being edited.
const ALERT_AFTER: i64 = 1800;
/// The last valid channel: as secret as `secrets.toml` (0600).
const CHANNEL: &str = "last-channel";
/// Since when the configuration is invalid, and when that was told.
const INVALID: &str = "config-invalid";

/// The keys of the kept channel and where they belong.
fn fields(settings: &mut Settings) -> [(&'static str, &mut String); 9] {
    [
        ("hostname", &mut settings.hostname),
        ("email", &mut settings.email),
        ("matrix_url", &mut settings.matrix_url),
        ("room_info", &mut settings.room_info),
        ("room_alert", &mut settings.room_alert),
        ("room_versions", &mut settings.room_versions),
        ("matrix_token", &mut settings.matrix_token),
        ("ntfy_url", &mut settings.ntfy_url),
        ("ntfy_token", &mut settings.ntfy_token),
    ]
}

/// Keeps the channel of a valid configuration; writes only a change.
///
/// # Errors
/// The file cannot be written.
pub fn keep(paths: &Paths, settings: &Settings) -> crate::error::Result<()> {
    let mut settings = settings.clone();
    let table: toml::Table = fields(&mut settings)
        .into_iter()
        .map(|(key, value)| (key.to_owned(), toml::Value::String(value.clone())))
        .collect();
    let text = table.to_string();
    let file = paths.state_dir().join(CHANNEL);
    if crate::kv::read(&file).is_some_and(|kept| kept == text) {
        return Ok(());
    }
    write_atomic(&file, text.as_bytes(), 0o600)
}

/// The kept channel, if there is one.
#[must_use]
pub fn kept(paths: &Paths) -> Option<Settings> {
    let text = crate::kv::read(&paths.state_dir().join(CHANNEL))?;
    let table: toml::Table = text.parse().ok()?;
    let mut settings = Settings::default();
    for (key, value) in fields(&mut settings) {
        table.get(key)?.as_str()?.clone_into(value);
    }
    Some(settings)
}

/// The configuration is invalid now: notes since when and says whether the
/// alert is due (once, and not while the operator holds the monitor).
#[must_use]
pub fn due(paths: &Paths, now: i64) -> bool {
    let file = paths.state_dir().join(INVALID);
    let Some(since) = crate::kv::epoch(&file, "since").filter(|since| *since <= now) else {
        let _ = write_atomic(&file, format!("since={now}\n").as_bytes(), 0o600);
        return false;
    };
    let held = crate::kv::epoch(&paths.state_dir().join("monitor-hold"), "until")
        .is_some_and(|until| until > now);
    now - since >= ALERT_AFTER && !held && crate::kv::epoch(&file, "told").is_none()
}

/// Sends the alert; one that nobody accepted is tried again by the next run.
pub fn tell(paths: &Paths, now: i64, hostname: &str, reason: &str, notify: &dyn Notify) {
    let file = paths.state_dir().join(INVALID);
    let since = crate::kv::epoch(&file, "since").unwrap_or(now);
    let text = format!(
        "Host: {hostname}\n{reason}\nInvalid for {}. Until it is repaired nothing runs here: no job, no backup, no monitoring.",
        crate::timefmt::duration(now - since)
    );
    let channel = notify.send_again(
        Level::Alert(Why::ActionNeeded("axiom check")),
        "AXIOM: the configuration is invalid",
        &text,
    );
    if channel != Channel::None {
        let _ = write_atomic(
            &file,
            format!("since={since}\ntold={now}\n").as_bytes(),
            0o600,
        );
    }
}

/// The configuration is valid (again): the all-clear, if there was an alert.
pub fn over(paths: &Paths, now: i64, hostname: &str, notify: &dyn Notify) {
    let file = paths.state_dir().join(INVALID);
    if fs::symlink_metadata(&file).is_err() {
        return;
    }
    if crate::kv::epoch(&file, "told").is_some() {
        let since = crate::kv::epoch(&file, "since").unwrap_or(now);
        notify.notify(
            Level::Info,
            "AXIOM: the configuration is valid again",
            &format!(
                "Host: {hostname}\nIt was invalid for {}.",
                crate::timefmt::duration(now - since)
            ),
            None,
        );
    }
    let _ = fs::remove_file(&file);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_channel_comes_back_as_it_was_and_only_root_may_read_it() {
        let b = Bench::new();
        fs::create_dir_all(b.paths.state_dir()).unwrap();
        assert!(kept(&b.paths).is_none());
        let settings = Settings {
            hostname: "srv".to_owned(),
            matrix_token: "to\"ken=1".to_owned(),
            ..Settings::default()
        };
        keep(&b.paths, &settings).unwrap();
        let back = kept(&b.paths).unwrap();
        assert_eq!(back.hostname, "srv");
        assert_eq!(back.matrix_token, "to\"ken=1");
        let mode = fs::metadata(b.paths.state_dir().join(CHANNEL))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_lasting_invalid_configuration_is_told_once_and_so_is_its_end() {
        let b = Bench::new();
        fs::create_dir_all(b.paths.state_dir()).unwrap();
        // Edited for a few minutes: nobody hears of it.
        assert!(!due(&b.paths, 1000));
        assert!(!due(&b.paths, 1600));
        over(&b.paths, 1700, "srv", &b.notify);
        assert!(!due(&b.paths, 3000), "counted anew");
        // It lasts.
        b.write("var/lib/axiom/monitor-hold", "until=5000\n");
        assert!(!due(&b.paths, 4900), "on hold");
        assert!(due(&b.paths, 5100));
        assert!(b.notify.sent().is_empty());
        tell(&b.paths, 5100, "srv", "duplicate key X", &b.notify);
        assert!(!due(&b.paths, 9000), "told once");
        over(&b.paths, 9600, "srv", &b.notify);
        over(&b.paths, 9700, "srv", &b.notify);
        let sent = b.notify.sent();
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent[0].2.contains("duplicate key X"));
        assert_eq!(sent[1].0, Level::Info);
    }
}
