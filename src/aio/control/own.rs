//! What AXIOM needs from AIO to back it up itself (V-411): which volumes hold
//! its data, whether they were left in a state worth saving, and the update
//! and start after the snapshot.
//!
//! The lists follow `containers.json`, `borg_excludes` and `backupscript.sh`
//! of AIO; `scripts/aio-layout.py` compares them with upstream every week.

use super::{
    ATTEMPTS, BACKUP_LIMIT, BACKUP_TIME, BORG, Control, IDLE_ATTEMPTS, MASTER, PATIENT_ATTEMPTS,
    PATIENT_DELAY, SHORT, STARTING_STOPPED_ALLOWED, UPDATE_LINE, WATCHTOWER, WATCHTOWER_LINE,
    output_has_error, progress_signature,
};
use crate::exec::{Command, LogOptions, run_or_stop, tail_lines};
use crate::lock::MaintenanceLock;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

/// The volumes of AIO's archive, without the data directory (which may be a
/// directory of the host instead of a volume).
pub const VOLUMES: [&str; 6] = [
    "nextcloud_aio_apache",
    "nextcloud_aio_database",
    "nextcloud_aio_database_dump",
    "nextcloud_aio_elasticsearch",
    "nextcloud_aio_mastercontainer",
    "nextcloud_aio_nextcloud",
];
/// The one of [`VOLUMES`] that an AIO without full-text search leaves empty.
const SEARCH: &str = "nextcloud_aio_elasticsearch";
/// The name AIO's archive gives the data directory.
pub const DATA: &str = "nextcloud_aio_nextcloud_data";
/// The folder in the archive that holds all of them.
pub const ROOT: &str = "nextcloud_aio_volumes";
/// What AIO leaves out, as Borg patterns below [`ROOT`].
pub const EXCLUDES: [&str; 10] = [
    "nextcloud_aio_volumes/nextcloud_aio_apache/caddy/",
    "nextcloud_aio_volumes/nextcloud_aio_mastercontainer/caddy/",
    "nextcloud_aio_volumes/nextcloud_aio_nextcloud/data/nextcloud.log*",
    "nextcloud_aio_volumes/nextcloud_aio_nextcloud/data/audit.log",
    "nextcloud_aio_volumes/nextcloud_aio_mastercontainer/certs/",
    "nextcloud_aio_volumes/nextcloud_aio_mastercontainer/data/daily_backup_running",
    "nextcloud_aio_volumes/nextcloud_aio_mastercontainer/data/session_date_file",
    "nextcloud_aio_volumes/nextcloud_aio_mastercontainer/session/",
    "nextcloud_aio_volumes/nextcloud_aio_mastercontainer/data/id_borg*",
    "nextcloud_aio_volumes/nextcloud_aio_nextcloud_data/lost+found",
];
const DATABASE: &str = "nextcloud-aio-database";
const NEXTCLOUD: &str = "nextcloud-aio-nextcloud";
const ADDITIONAL: &str = "/mnt/docker-aio-config/data/additional_backup_directories";
const PULL_LIMIT: Duration = Duration::from_hours(1);
const FINISHED_LINE: &str = "Daily backup script has finished";

/// The excludes of one archive: [`EXCLUDES`] and, as AIO does it, the data
/// directory or its previews where a `.noaiobackup` says so.
#[must_use]
pub fn excludes(data: &Path) -> Vec<String> {
    let mut all: Vec<String> = EXCLUDES.iter().map(|e| (*e).to_owned()).collect();
    let marked = |dir: &Path| dir.join(".noaiobackup").is_file();
    if marked(data) {
        // The marker file itself stays, so that a restore knows it.
        all.push(format!("sh:{ROOT}/{DATA}/?*/**"));
    } else if fs::read_dir(data).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            e.file_name().to_string_lossy().starts_with("appdata_")
                && marked(&e.path().join("preview"))
        })
    }) {
        all.push(format!("sh:{ROOT}/{DATA}/appdata_*/preview/?*/**"));
    }
    all
}

/// Whether the stopped AIO left something worth saving, the conditions of
/// AIO's own backup script. `stopped_at` is when AXIOM asked for the stop:
/// the database dump must be from that stop.
///
/// # Errors
/// What is missing.
pub fn clean_stop(sources: &[(&str, PathBuf)], stopped_at: i64) -> Result<(), String> {
    let of = |name: &str| {
        sources
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, path)| path.as_path())
            .ok_or_else(|| format!("the volume {name} is unknown"))
    };
    for (name, path) in sources {
        let empty = fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none());
        if !path.is_dir() || (empty && *name != SEARCH) {
            return Err(format!("the volume {name} is missing or empty"));
        }
    }
    let config = of("nextcloud_aio_mastercontainer")?.join("data/configuration.json");
    let config = fs::read_to_string(config).unwrap_or_default();
    if !(config.contains("\"domain\"") && config.contains("\"wasStartButtonClicked\"")) {
        return Err("AIO's configuration.json is missing or incomplete".to_owned());
    }
    if !of("nextcloud_aio_nextcloud")?
        .join("config/config.php")
        .is_file()
    {
        return Err("config.php of Nextcloud is missing".to_owned());
    }
    let data = of(DATA)?;
    if !(data.join(".ncdata").is_file() || data.join(".ocdata").is_file()) {
        return Err("the data directory has neither .ncdata nor .ocdata".to_owned());
    }
    let dumps = of("nextcloud_aio_database_dump")?;
    if dumps.join("export.failed").exists() {
        return Err("the database export failed (export.failed)".to_owned());
    }
    let written = fs::metadata(dumps.join("database-dump.sql"))
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .and_then(|age| i64::try_from(age.as_secs()).ok())
        .ok_or("there is no database dump")?;
    // A minute of slack for file systems with coarse times.
    if written < stopped_at - 60 {
        return Err("the database dump is older than this stop".to_owned());
    }
    Ok(())
}

impl Control<'_> {
    /// Everything that must hold before AXIOM stops AIO for its own backup.
    ///
    /// # Errors
    /// Why AXIOM leaves AIO alone.
    pub fn own_preflight(&self) -> Result<(), String> {
        match self.master_file(BACKUP_TIME) {
            Some(false) => {}
            Some(true) => {
                return Err(
                    "AIO's own daily backup is switched on; switch it off in the AIO interface"
                        .to_owned(),
                );
            }
            None => return Err("the AIO mastercontainer cannot be inspected".to_owned()),
        }
        let extra = self.docker(
            SHORT,
            &[
                "exec",
                MASTER,
                "sh",
                "-c",
                r#"if grep -qs '[^[:space:]]' "$1"; then echo present; else echo absent; fi"#,
                "aio-file-test",
                ADDITIONAL,
            ],
        );
        match extra.combined().trim() {
            "absent" if extra.success() => {}
            "present" => {
                return Err(
                    "AIO is set to back up additional directories, which AXIOM does not do"
                        .to_owned(),
                );
            }
            _ => return Err("the AIO mastercontainer cannot be inspected".to_owned()),
        }
        if !self.wait_until_idle(IDLE_ATTEMPTS, PATIENT_DELAY, 0).ready {
            return Err("AIO did not reach idle".to_owned());
        }
        Ok(())
    }

    /// Where the data of the archive lies on the host, by its name there.
    ///
    /// # Errors
    /// Docker does not say.
    pub fn own_sources(&self) -> Result<Vec<(&'static str, PathBuf)>, String> {
        let mut sources = Vec::new();
        for name in VOLUMES {
            let inspect = ["volume", "inspect", "--format", "{{.Mountpoint}}", name];
            let mut out = self.docker(SHORT, &inspect);
            // Without full-text search AIO has no such volume until its own
            // backup container makes it. It is made here as AIO does: its
            // restore expects the folder and fails on an archive without it.
            if name == SEARCH && !out.success() && out.combined().contains("no such volume") {
                out = self.docker(SHORT, &["volume", "create", SEARCH]);
                if out.success() {
                    out = self.docker(SHORT, &inspect);
                }
            }
            let path = PathBuf::from(out.stdout.trim());
            if !out.success() || !path.is_absolute() {
                return Err(format!("the volume {name} could not be inspected"));
            }
            sources.push((name, path));
        }
        let out = self.docker(
            SHORT,
            &[
                "inspect",
                "--format",
                "{{range .Mounts}}{{.Destination}}\t{{.Source}}\n{{end}}",
                NEXTCLOUD,
            ],
        );
        let data = out
            .stdout
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(at, _)| *at == "/mnt/ncdata")
            .map(|(_, source)| PathBuf::from(source))
            .filter(|path| out.success() && path.is_absolute())
            .ok_or("the data directory of Nextcloud could not be determined")?;
        sources.push((DATA, data));
        Ok(sources)
    }

    /// The database container ended without an error.
    #[must_use]
    pub fn database_ended_cleanly(&self) -> bool {
        self.finished(DATABASE)
            .is_some_and(|(running, code, _)| !running && code == 0)
    }

    /// Fetches the newer images of the running AIO containers while they
    /// still run, so that the download is no part of the downtime. Best
    /// effort: AIO pulls again itself. The database is left to AIO, which
    /// keeps its image back after an unclean stop.
    pub fn pull_running_images(&self) {
        let out = self.docker(SHORT, &["ps", "--format", "{{.Names}}\t{{.Image}}"]);
        if !out.success() {
            return;
        }
        for (name, image) in out.stdout.lines().filter_map(|l| l.split_once('\t')) {
            if !name.starts_with("nextcloud-aio-")
                || [MASTER, WATCHTOWER, BORG, DATABASE].contains(&name)
                || image.starts_with("sha256:")
            {
                continue;
            }
            if !self
                .docker(PULL_LIMIT, &["pull", "--quiet", image])
                .success()
            {
                self.env.logger.warn(&format!(
                    "The image of {name} could not be fetched ahead; AIO fetches it during its update."
                ));
            }
        }
    }

    /// `AUTOMATIC_UPDATES=1` without a backup: AIO updates its
    /// mastercontainer, pulls, stops what runs and starts the new
    /// containers. A replaced mastercontainer ends the call; it is made
    /// again then, as AIO asks.
    ///
    /// # Errors
    /// The reason why AIO is not confirmed updated and running.
    pub fn update_and_start(&self, _proof: &MaintenanceLock) -> Result<(), String> {
        for attempt in 1..=ATTEMPTS {
            let before = self
                .master_id()
                .ok_or("the AIO mastercontainer ID could not be read")?;
            let started = (self.clock)();
            let args = [
                "exec",
                "--env",
                "AUTOMATIC_UPDATES=1",
                MASTER,
                "/daily-backup.sh",
            ];
            let command = Command::new("docker", &args, BACKUP_LIMIT);
            let runner = self.env.runner;
            let extra = move || progress_signature(runner);
            let spec = crate::progress::Spec {
                name: "aio-update",
                interval: crate::progress::INTERVAL,
                stall_after: crate::progress::STALL_AFTER,
                extra: &extra,
                shown: Some("borg create (Nextcloud)"),
            };
            let out = crate::progress::watch(self.env, &spec, || {
                run_or_stop(
                    self.env.runner,
                    self.env.logger,
                    &command,
                    LogOptions::default(),
                )
            });
            let status = out.status_number();
            let text = out.combined();
            if status != 0 && status != 124 && text.contains(UPDATE_LINE) && attempt < ATTEMPTS {
                self.env.logger.info(
                    "AIO replaces its mastercontainer; waiting for the new one to call the script again.",
                );
                if !self.wait_for_master_replacement(&before, 60, Duration::from_secs(10), true) {
                    return Err("the new AIO mastercontainer did not answer".to_owned());
                }
                continue;
            }
            if status != 0 || !text.contains(FINISHED_LINE) {
                return Err(format!(
                    "the AIO script did not finish (status {status}): {}",
                    tail_lines(&text, 3)
                ));
            }
            let watchtower_ok = self.watchtower_finished_cleanly(started);
            let judged: Vec<&str> = text
                .lines()
                .filter(|l| !(watchtower_ok && *l == WATCHTOWER_LINE))
                .collect();
            if output_has_error(&judged.join("\n")) {
                return Err("the AIO script output contains an error indication".to_owned());
            }
            if !self
                .wait_until_settled(
                    PATIENT_ATTEMPTS,
                    PATIENT_DELAY,
                    STARTING_STOPPED_ALLOWED,
                    true,
                )
                .ready
            {
                return Err("AIO did not reach a healthy idle state".to_owned());
            }
            return Ok(());
        }
        Err("the AIO update was not run".to_owned())
    }
}
