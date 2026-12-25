//! The place in the cockpit a message is about (V-347).

use crate::monitor::causes::Causes;
use crate::paths::Paths;

/// Subject of a message → address in the cockpit; none without a cockpit
/// that has a host name. The Pi has none.
#[must_use]
pub fn into(paths: &Paths) -> Option<impl Fn(&str) -> String + Send + Sync + use<>> {
    let settings = super::settings_of(paths).ok().filter(|s| s.enabled)?;
    let host = settings.host?;
    let causes = Causes::of(paths);
    Some(move |subject: &str| format!("https://{host}/#{}", place(&causes, subject)))
}

/// The part of the page: `live/immich`, `backup`, `storage`, …
fn place(causes: &Causes, subject: &str) -> String {
    if let Some(keys) = subject.strip_prefix("Monitoring: ") {
        // Over again: where it stands with its duration.
        let first = keys.split(", ").next().unwrap_or(keys);
        if first.starts_with("recovered") {
            return "events".to_owned();
        }
        // The keys stand there with a space in place of the first colon.
        return of_check(causes, &first.replacen(' ', ":", 1));
    }
    if subject.starts_with("Versions: ") {
        return "system".to_owned();
    }
    let subject = subject.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| subject.contains(w));
    let view = if has(&["nightly"]) {
        "backup"
    } else if has(&["axiom job", "test message"]) {
        "system"
    } else if has(&["update", "apps", "apt ", "images"]) {
        "events"
    } else if has(&["crowdsec"]) {
        "security"
    } else if has(&["reboot", "restarting", "boot recovery"]) {
        "system"
    } else if has(&["service", "container", "docker", "endpoint"]) {
        "live"
    } else if has(&["backup", "borg", "timeshift", "offsite", "restore", "pull"]) {
        "backup"
    } else if has(&["storage", "disk", "health", "smart"]) {
        "storage"
    } else {
        "system"
    };
    view.to_owned()
}

fn of_check(causes: &Causes, key: &str) -> String {
    if let Some(project) = causes.project(key) {
        return format!("live/{project}");
    }
    let view = match key.split(':').next().unwrap_or_default() {
        "container" | "stack" | "http" | "tls" | "docker" | "log" => "live",
        "disk" | "inodes" | "mount" | "raid" | "health" => "storage",
        "backup" | "borgcheck" | "run" | "offsite" | "pi" => "backup",
        "res" => "resources",
        "restarts" | "oom" => "services",
        "ports" => "security",
        "systemd" | "service" | "job" | "tick" | "script" | "monitor" | "notify" | "hang" => {
            "system"
        }
        _ => "events",
    };
    view.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn a_message_leads_to_the_part_of_the_page_it_is_about() {
        let b = Bench::new();
        assert!(into(&b.paths).is_none(), "no cockpit, no link");
        b.write(
            "etc/axiom/config.toml",
            "[web]\nenabled = true\nhost = \"axiom.example.org\"\n",
        );
        b.write(
            "etc/axiom/services.toml",
            "[[service]]\nname = \"photos\"\ncompose = \"/opt/docker/immich/compose.yml\"\npaths = [\"/opt/docker/immich\"]\n",
        );
        let link = into(&b.paths).unwrap();
        for (subject, place) in [
            (
                "Monitoring: container immich_server, http cloud",
                "live/immich",
            ),
            ("Monitoring: http unknown", "live"),
            ("Monitoring: disk /", "storage"),
            ("Monitoring: run missed", "backup"),
            ("Monitoring: recovered - container immich_server", "events"),
            ("Versions: synapse:update", "system"),
            ("AXIOM backup failed", "backup"),
            ("AXIOM nightly run · updates installed", "backup"),
            ("AXIOM updates deferred", "events"),
            ("AXIOM could not restore managed services", "live"),
            ("AXIOM test message", "system"),
        ] {
            assert_eq!(link(subject), format!("https://axiom.example.org/#{place}"));
        }
    }
}
