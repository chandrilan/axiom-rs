//! Database images pulled in the gap while the services stand still.

use super::Backup;
use crate::exec::{Command, LogOptions, Output, run_logged};
use std::fs;
use std::time::Duration;

const PS_LIMIT: Duration = Duration::from_secs(30);

impl Backup<'_> {
    fn compose(&self, limit: Duration, args: &[&str]) -> Output {
        let command = Command::new("docker", args, limit);
        run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .unwrap_or_else(|error| Output::exited(127, "", error.message()))
    }

    /// Pulls the database images before the services are stopped (V-060, no
    /// downtime for the pull): restoring then recreates exactly the
    /// containers whose image changed. A failure
    /// is a warning; the old image stays.
    pub(super) fn pull_database_images(&mut self) {
        self.phase("database-pull");
        let logger = self.env.logger;
        let files = self.lists.database.clone();
        for file in files {
            let real = self.env.paths.root().join(file.trim_start_matches('/'));
            let regular = fs::symlink_metadata(&real).is_ok_and(|m| m.file_type().is_file());
            if !regular {
                continue;
            }
            let project = file.rsplit('/').nth(1).unwrap_or_default().to_owned();
            let out = self.compose(
                Duration::from_mins(1),
                &["compose", "-f", &file, "config", "--images"],
            );
            if !out.success() {
                logger.warn(&format!(
                    "The images of the {project} project could not be resolved; they are not pulled."
                ));
                continue;
            }
            for image in out.stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
                self.pull_one(&project, image);
            }
        }
    }

    fn pull_one(&self, project: &str, image: &str) {
        let logger = self.env.logger;
        let before = self.image_id_via_docker(image);
        let pulled = {
            let command = Command::new("docker", &["pull", "-q", image], Duration::from_mins(10));
            run_logged(self.env.runner, logger, &command, LogOptions::default())
                .is_ok_and(|o| o.success())
        };
        if !pulled {
            logger.warn(&format!(
                "The {project} image {image} could not be pulled; the current image stays in use."
            ));
            return;
        }
        let Some(after) = self.image_id_via_docker(image) else {
            logger.warn(&format!(
                "The ID of the pulled image {image} could not be read."
            ));
            return;
        };
        if before.as_deref() == Some(after.as_str()) {
            return;
        }
        if let Some(before) = &before {
            let tag = previous_tag(image);
            let command = Command::new("docker", &["tag", before, &tag], PS_LIMIT);
            let tagged = run_logged(self.env.runner, logger, &command, LogOptions::default())
                .is_ok_and(|o| o.success());
            if !tagged {
                logger.warn(&format!(
                    "The previous {project} image {image} could not be tagged as {tag}."
                ));
            }
            logger.info(&format!(
                "Database image {project}: {image} changed from {} to {}; the previous image is tagged {tag}.",
                short(before, 19),
                short(&after, 19)
            ));
        }
        self.env.facts.add(
            logger,
            "watchtower_database",
            &format!("{project}|{image}|{}", short(&after, 12)),
        );
    }

    fn image_id_via_docker(&self, image: &str) -> Option<String> {
        let command = Command::new(
            "docker",
            &["image", "inspect", "--format", "{{.Id}}", image],
            PS_LIMIT,
        );
        let out = run_logged(
            self.env.runner,
            self.env.logger,
            &command,
            LogOptions::default(),
        )
        .ok()?;
        let id = out.stdout.trim().to_owned();
        (out.success() && id.starts_with("sha256:")).then_some(id)
    }
}

fn short(text: &str, len: usize) -> &str {
    text.get(..len).unwrap_or(text)
}

/// `axiom-previous/<repository>:previous`: without digest and tag, other
/// characters than `a-z0-9._-` become `-`.
fn previous_tag(image: &str) -> String {
    let mut name = image.split('@').next().unwrap_or(image).to_owned();
    let last = name.rsplit('/').next().unwrap_or_default().to_owned();
    if last.contains(':')
        && let Some(cut) = name.rfind(':')
    {
        name.truncate(cut);
    }
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("axiom-previous/{clean}:previous")
}

#[cfg(test)]
pub(super) fn previous_tag_for_tests(image: &str) -> String {
    previous_tag(image)
}
