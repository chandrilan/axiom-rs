//! The update rollback: before the image stages every container's image is
//! recorded and held under a tag; afterwards the old image of each changed
//! container stays tagged `axiom-rollback/<container>:previous`, and
//! `axiom updates rollback` shows the commands that put it back. This is a
//! safety net and never fails an update. The image can go back, the data
//! cannot.

use crate::error::Result;
use crate::exec::{Command, LogOptions, run_logged};
use crate::fsutil;
use crate::job::Env;
use jiff::Timestamp;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::time::Duration;

const REPOSITORY: &str = "axiom-rollback";
const PS_LIMIT: Duration = Duration::from_secs(15);
const INSPECT_LIMIT: Duration = Duration::from_secs(30);
const TAG_LIMIT: Duration = Duration::from_secs(15);

/// A container as recorded before the image stages.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    reference: String,
    id: String,
    files: String,
    service: String,
    project: String,
}

fn valid_container(name: &str) -> bool {
    name.len() <= 101
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn valid_image_id(id: &str) -> bool {
    id.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The rollback repository of a container (Docker wants lower case).
fn repository(name: &str) -> String {
    format!("{REPOSITORY}/{}", name.to_lowercase())
}

/// Records the images before the image stages and keeps what changed after.
pub struct Rollback<'a> {
    env: &'a Env<'a>,
    before: BTreeMap<String, Seen>,
    active: bool,
}

impl<'a> Rollback<'a> {
    #[must_use]
    pub fn new(env: &'a Env<'a>) -> Self {
        Self {
            env,
            before: BTreeMap::new(),
            active: false,
        }
    }

    fn run(&self, limit: Duration, args: &[&str]) -> Option<crate::exec::Output> {
        let command = Command::new("docker", args, limit);
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .ok()
        .filter(crate::exec::Output::success)
    }

    /// One entry per running container that AXIOM does not leave to someone
    /// else (AIO manages its own containers; Watchtower itself is skipped).
    fn inspect(&self) -> Option<Vec<(String, Seen)>> {
        let names = self.run(PS_LIMIT, &["ps", "--format", "{{.Names}}"])?;
        let names = names.combined();
        let names: Vec<&str> = names
            .lines()
            .filter(|n| valid_container(n))
            .filter(|n| !n.starts_with("nextcloud-aio-") && *n != "watchtower")
            .collect();
        if names.is_empty() {
            return None;
        }
        let mut args = vec![
            "inspect",
            "--format",
            "{{.Name}}|{{.Config.Image}}|{{.Image}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}",
        ];
        args.extend(names);
        let out = self.run(INSPECT_LIMIT, &args)?;
        Some(
            out.combined()
                .lines()
                .filter_map(|line| {
                    let mut fields = line.splitn(6, '|');
                    let name = fields.next()?.trim_start_matches('/').to_owned();
                    let seen = Seen {
                        reference: fields.next()?.to_owned(),
                        id: fields.next()?.to_owned(),
                        files: fields.next().unwrap_or_default().to_owned(),
                        service: fields.next().unwrap_or_default().to_owned(),
                        project: fields.next().unwrap_or_default().to_owned(),
                    };
                    (!name.is_empty()).then_some((name, seen))
                })
                .collect(),
        )
    }

    /// Before the image stages: remembers every container's image and holds
    /// it under the tag `candidate`. Never fails.
    pub fn snapshot(&mut self) {
        self.before.clear();
        self.active = false;
        let Some(found) = self.inspect() else {
            self.env.logger.warn(
                "Update rollback: the containers could not be recorded; no rollback tags this night.",
            );
            return;
        };
        for (name, seen) in found {
            if !valid_image_id(&seen.id) {
                continue;
            }
            let tag = format!("{}:candidate", repository(&name));
            if self.run(TAG_LIMIT, &["tag", &seen.id, &tag]).is_none() {
                self.env.logger.warn(&format!(
                    "Update rollback: could not tag the image of {name}."
                ));
            }
            self.before.insert(name, seen);
        }
        self.active = true;
    }

    fn read_lines(&self) -> BTreeMap<String, String> {
        let file = self.env.paths.image_rollback_file();
        let regular = fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        let mut lines = BTreeMap::new();
        if regular && let Ok(text) = fs::read_to_string(&file) {
            for line in text.lines() {
                let name = line.split('\t').next().unwrap_or_default();
                if valid_container(name) {
                    lines.insert(name.to_owned(), line.to_owned());
                }
            }
        }
        lines
    }

    /// After the image stages: every container whose image changed keeps its
    /// old image under `previous` and gets a line in the state file; the
    /// `candidate` tags go. Never fails.
    pub fn finish(&mut self, now: i64) {
        if !self.active {
            return;
        }
        self.active = false;
        let after: BTreeMap<String, String> = if let Some(found) = self.inspect() {
            found.into_iter().map(|(n, s)| (n, s.id)).collect()
        } else {
            self.env
                .logger
                .warn("Update rollback: the containers could not be inspected after the update.");
            BTreeMap::new()
        };
        // Lines of earlier nights stay for the containers this night did not change.
        let mut lines = self.read_lines();
        let today = Timestamp::from_second(now)
            .unwrap_or(Timestamp::UNIX_EPOCH)
            .to_zoned_datetime(self.env.zone.clone())
            .strftime("%Y-%m-%d")
            .to_string();
        for (name, seen) in &self.before {
            let repo = repository(name);
            // The candidate tag is the only reference to the old image until
            // `previous` is set: it goes only when the image is known to be
            // unchanged or `previous` holds it (else a prune would delete it).
            let mut candidate_done = after.get(name).is_some_and(|id| *id == seen.id);
            if let Some(new_id) = after.get(name)
                && *new_id != seen.id
            {
                let tag = format!("{repo}:previous");
                if self.run(TAG_LIMIT, &["tag", &seen.id, &tag]).is_some() {
                    candidate_done = true;
                    let short = |id: &str| id.get(7..19).unwrap_or(id).to_owned();
                    lines.insert(
                        name.clone(),
                        [
                            name.as_str(),
                            &seen.reference,
                            &short(&seen.id),
                            &short(new_id),
                            &today,
                            &seen.files,
                            &seen.service,
                            &seen.project,
                        ]
                        .join("\t"),
                    );
                } else {
                    self.env.logger.warn(&format!(
                        "Update rollback: could not keep the old image of {name}."
                    ));
                }
            }
            if candidate_done {
                let _ = self.run(TAG_LIMIT, &["rmi", &format!("{repo}:candidate")]);
            } else {
                self.env.logger.warn(&format!(
                    "Update rollback: the tag {repo}:candidate stays (the state of {name} after the update is unknown)."
                ));
            }
        }
        let data: String =
            lines
                .values()
                .filter(|l| !l.is_empty())
                .fold(String::new(), |mut acc, l| {
                    acc.push_str(l);
                    acc.push('\n');
                    acc
                });
        let file = self.env.paths.image_rollback_file();
        if !data.is_empty()
            && let Err(e) = fsutil::write_atomic(&file, data.as_bytes(), 0o600)
        {
            self.env.logger.warn(&format!(
                "The rollback record {} could not be written ({e}); the old images stay, but the way back is not recorded.",
                file.display()
            ));
        }
    }
}

/// The containers whose old image is recorded but gone (`docker image
/// inspect` of the `previous` tag fails). Empty if nothing is recorded.
#[must_use]
pub fn missing_old_images(env: &Env<'_>) -> Vec<String> {
    let file = env.paths.image_rollback_file();
    let text = fs::symlink_metadata(&file)
        .ok()
        .filter(|m| m.file_type().is_file())
        .and_then(|_| fs::read_to_string(&file).ok())
        .unwrap_or_default();
    text.lines()
        .filter_map(|line| line.split('\t').next())
        .filter(|name| valid_container(name))
        .filter(|name| {
            !env.runner
                .run(&Command::new(
                    "docker",
                    &[
                        "image",
                        "inspect",
                        &format!("{}:previous", repository(name)),
                    ],
                    Duration::from_secs(30),
                ))
                .is_ok_and(|o| o.success())
        })
        .map(str::to_owned)
        .collect()
}

/// `axiom updates rollback`: the containers with a kept old image and the
/// commands that put it back. Changes nothing.
///
/// # Errors
/// Only if writing the output fails.
pub fn show(env: &Env<'_>, out: &mut dyn Write) -> Result<()> {
    let file = env.paths.image_rollback_file();
    let text = fs::symlink_metadata(&file)
        .ok()
        .filter(|m| m.file_type().is_file())
        .and_then(|_| fs::read_to_string(&file).ok())
        .unwrap_or_default();
    if text.is_empty() {
        let _ = writeln!(
            out,
            "No old image is kept: no container has been updated since the rollback tags exist."
        );
        return Ok(());
    }
    let _ = writeln!(
        out,
        "Old images kept by the last updates (the image can go back; data changed by a migration cannot):"
    );
    let mut shown = 0;
    for line in text.lines() {
        let mut fields = line.splitn(8, '\t');
        let name = fields.next().unwrap_or_default();
        if !valid_container(name) {
            continue;
        }
        let reference = fields.next().unwrap_or_default();
        let old = fields.next().unwrap_or_default();
        let new = fields.next().unwrap_or_default();
        let day = fields.next().unwrap_or_default();
        let files = fields.next().unwrap_or_default();
        let service = fields.next().unwrap_or_default();
        let project = fields.next().unwrap_or_default();
        let repo = repository(name);
        let present = env
            .runner
            .run(&Command::new(
                "docker",
                &["image", "inspect", &format!("{repo}:previous")],
                Duration::from_secs(30),
            ))
            .is_ok_and(|o| o.success());
        shown += 1;
        let gone = if present {
            ""
        } else {
            " - the old image is gone"
        };
        let _ = writeln!(out, "\n{name}: image {old} -> {new} ({day}){gone}");
        if !present {
            continue;
        }
        let _ = writeln!(out, "  docker tag {repo}:previous {reference}");
        if !files.is_empty() && !service.is_empty() && files != "<no value>" {
            let valid_project = project
                .starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && project.chars().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-')
                });
            let project_option = if valid_project {
                format!("-p {project} ")
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "  docker compose {project_option}-f {} up -d --no-deps --force-recreate --pull never {service}",
                files.replace(',', " -f ")
            );
        } else {
            let _ = writeln!(
                out,
                "  (no Compose file recorded: recreate the container by hand with the image {reference})"
            );
        }
    }
    if shown == 0 {
        let _ = writeln!(out, "No old image is kept.");
    }
    let _ = writeln!(
        out,
        "\nNotes: Watchtower fetches the newest image again at its next run; pin the tag in the Compose file or pause the updates until the problem is solved."
    );
    let _ = writeln!(
        out,
        "A database that has already migrated its data may not start with the old image: restore it from the backup instead."
    );
    Ok(())
}
