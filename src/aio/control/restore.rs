//! AIO restores itself, started by AXIOM (V-411): its own restore container,
//! as the button "restore" of its interface starts it.
//!
//! That is an inside of AIO which an update may change; `scripts/aio-test.sh`
//! runs it against the real program, and the restore in the interface stays
//! the documented way back.

use super::{Control, Held, MASTER, SHORT};
use crate::aio::kept;
use crate::exec::{Command, Output, tail_lines};
use crate::snapshot;
use std::time::Duration;

const CONFIG: &str = "/mnt/docker-aio-config/data/configuration.json";
const NETWORK: &str = "nextcloud-aio";
const RESTORE_CONTAINER: &str = "nextcloud-aio-borgbackup";
const PULL_LIMIT: Duration = Duration::from_hours(1);
const RESTORE_LIMIT: Duration = Duration::from_hours(12);
/// What the button of the interface does; it has no other way in.
const START_RESTORE: &str = r"<?php
require '/var/www/docker-aio/php/vendor/autoload.php';
$controller = \AIO\DependencyInjection::GetContainer()->get(\AIO\Controller\DockerController::class);
$start = new ReflectionMethod($controller, 'PerformRecursiveContainerStart');
$start->invoke($controller, 'nextcloud-aio-borgbackup', true);
";

/// AIO's configuration with what its interface sets before a restore.
fn prepared(
    config: &str,
    location: &str,
    passphrase: &str,
    archive: &str,
) -> Result<String, String> {
    let mut json: serde_json::Value = serde_json::from_str(config)
        .map_err(|_| "AIO's configuration cannot be read.".to_owned())?;
    let fields = json
        .as_object_mut()
        .ok_or_else(|| "AIO's configuration cannot be read.".to_owned())?;
    for (key, value) in [
        ("borg_backup_host_location", location),
        ("borg_remote_repo", ""),
        ("borg_restore_password", passphrase),
        ("backup-mode", "restore"),
        ("selected_restore_time", archive),
    ] {
        fields.insert(key.to_owned(), value.into());
    }
    Ok(json.to_string())
}

impl Control<'_> {
    /// One call of the restore. Not through the log: AIO's configuration holds
    /// its passwords.
    fn call(&self, command: &Command) -> Result<Output, String> {
        let output = self
            .env
            .runner
            .run(command)
            .map_err(|e| format!("docker could not be started: {e}"))?;
        if output.success() {
            Ok(output)
        } else {
            Err(format!(
                "\"{}\" failed with exit status {}: {}",
                command.display(),
                output.status_number(),
                tail_lines(&output.combined(), 5)
            ))
        }
    }

    /// A snapshot of the volumes and the data directory as they are (V-497),
    /// kept like the one of a failed backup.
    fn keep_present_state(&self) -> Result<(), String> {
        let sources = self.own_sources()?;
        let layout = snapshot::Layout::read(self.env.runner, self.env.paths.root())?;
        let mut parts = snapshot::Parts::default();
        for (_, path) in &sources {
            parts.pieces.extend(layout.parts(path)?.pieces);
        }
        snapshot::sort(&mut parts.pieces);
        let now = (self.clock)();
        let name = format!("restore-{now}");
        let view = snapshot::View::take_in(&layout, &parts.pieces, &name, snapshot::KEPT)?;
        if view.taken().is_empty() {
            return Err("nothing of it lies on Btrfs".to_owned());
        }
        kept::keep_before_restore(self.env, &view, now);
        Ok(())
    }

    /// Stops AIO, lets it restore `archive` out of the Borg repository in
    /// `location`/borg and starts it again.
    ///
    /// # Errors
    /// The step that failed. What was restored by then stays.
    pub fn restore_from(
        &self,
        held: Held<'_>,
        location: &str,
        passphrase: &str,
        archive: &str,
    ) -> Result<String, String> {
        let say = |text: &str| self.env.logger.info(text);
        // A new AIO whose interface was never opened has no network yet; both
        // fail where there is nothing to do.
        for args in [
            &["network", "create", NETWORK][..],
            &["network", "connect", NETWORK, MASTER][..],
        ] {
            let _ = self.env.runner.run(&Command::new("docker", args, SHORT));
        }
        if !self.services_stopped() {
            say("Stopping Nextcloud AIO.");
            self.stop(held)?;
        }
        // Before the configuration is changed: it is part of the state.
        let kept = match self.keep_present_state() {
            Ok(()) => {
                " The state before is kept as a snapshot ('axiom status', docs/operations.md)."
            }
            Err(reason) => {
                self.env.logger.warn(&format!(
                    "The state before the restore is not kept: {reason}."
                ));
                ""
            }
        };
        let read = format!("cat {CONFIG} 2>/dev/null || echo '{{}}'");
        let config = self.call(&Command::new(
            "docker",
            &["exec", "-u", "www-data", MASTER, "sh", "-c", &read],
            SHORT,
        ))?;
        let config = prepared(&config.stdout, location, passphrase, archive)?;
        let write = format!("cat > {CONFIG}");
        self.call(
            &Command::new(
                "docker",
                &["exec", "-i", "-u", "www-data", MASTER, "sh", "-c", &write],
                SHORT,
            )
            .stdin(config),
        )?;
        say(&format!(
            "AIO restores {archive}; this can take hours. Follow it with: docker logs -f {RESTORE_CONTAINER}"
        ));
        self.call(
            &Command::new(
                "docker",
                &["exec", "-i", "-u", "www-data", MASTER, "php"],
                PULL_LIMIT,
            )
            .stdin(START_RESTORE),
        )?;
        let ended = self.call(&Command::new(
            "docker",
            &["wait", RESTORE_CONTAINER],
            RESTORE_LIMIT,
        ))?;
        if ended.stdout.trim() != "0" {
            let log = self.call(&Command::new(
                "docker",
                &["logs", "--tail", "20", RESTORE_CONTAINER],
                SHORT,
            ))?;
            return Err(format!(
                "AIO's restore failed:\n{}",
                tail_lines(&log.combined(), 20)
            ));
        }
        say("Restored. Fetching the images that belong to this state.");
        self.call(&Command::new(
            "docker",
            &[
                "exec",
                "-u",
                "www-data",
                MASTER,
                "php",
                "/var/www/docker-aio/php/src/Cron/PullContainerImages.php",
            ],
            PULL_LIMIT,
        ))?;
        say("Starting Nextcloud AIO.");
        Ok(format!("{}{kept}", self.start(held.maintenance())?))
    }
}

#[cfg(test)]
mod tests {
    use super::prepared;

    #[test]
    fn the_configuration_keeps_what_it_has_and_names_the_archive() {
        let new = prepared(
            r#"{"domain":"cloud.example.org","borg_remote_repo":"ssh://x"}"#,
            "/mnt/backup/aio",
            "secret",
            "20261228_040000-nextcloud-aio",
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_str(&new).unwrap();
        assert_eq!(json["domain"], "cloud.example.org");
        assert_eq!(json["borg_remote_repo"], "");
        assert_eq!(json["borg_backup_host_location"], "/mnt/backup/aio");
        assert_eq!(json["backup-mode"], "restore");
        assert_eq!(
            json["selected_restore_time"],
            "20261228_040000-nextcloud-aio"
        );
        assert!(prepared("not json", "/a", "b", "c").is_err());
    }
}
