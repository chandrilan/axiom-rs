//! The nightly cleanup of Docker (V-658): old images kept for a way back
//! expire (V-646), stopped containers of no project go, so do the images no
//! container and no managed project names (V-644), dangling images and the
//! build cache (V-652). Volumes are never touched.

use super::Updates;
use super::rollback::{REPOSITORY, bare_repository};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::Duration;

const QUICK: Duration = Duration::from_mins(2);
const SLOW: Duration = Duration::from_mins(10);

/// `repository:tag` in the form Docker lists it.
fn full(reference: &str) -> String {
    let name = reference.split('@').next().unwrap_or_default();
    let tag = name
        .rfind(':')
        .map(|colon| &name[colon + 1..])
        .filter(|tag| !tag.contains('/'))
        .unwrap_or("latest");
    format!("{}:{tag}", bare_repository(name))
}

/// What a Compose file names, comparable with the tags and digests of an image.
fn named(reference: &str) -> String {
    match reference.split_once('@') {
        Some((_, digest)) => format!("{}@{digest}", bare_repository(reference)),
        None => full(reference),
    }
}

/// The size a `docker builder prune` names in its last line.
fn freed(output: &str) -> Option<&str> {
    let line = output.lines().rev().find(|l| l.starts_with("Total"))?;
    let size = line.split_once(':')?.1.trim();
    (!size.is_empty() && size != "0B").then_some(size)
}

impl Updates<'_> {
    pub(super) fn clean_docker(&mut self) {
        self.rollback.expire((self.clock)());
        self.remove_containers();
        self.remove_images();
        let output = self.command(SLOW, "docker", &["image", "prune", "-f"]);
        if !output.success() {
            self.cleanup_failed("docker image prune failed.");
        }
        self.remove_build_cache();
    }

    fn cleanup_failed(&mut self, reason: &str) {
        self.add_warning(reason);
        self.incident(reason);
    }

    /// Said in the log and in the message of the night.
    fn cleaned(&self, text: &str) {
        self.env.logger.info(text);
        self.env.facts.add(self.env.logger, "cleaned", text);
    }

    fn answer(&self, args: &[&str]) -> Option<String> {
        let out = self.command(QUICK, "docker", args);
        out.success().then_some(out.stdout)
    }

    /// Stopped containers that no Compose project made. AIO manages its own.
    fn remove_containers(&mut self) {
        let Some(listed) = self.answer(&[
            "ps",
            "-a",
            "--filter",
            "status=exited",
            "--filter",
            "status=created",
            "--filter",
            "status=dead",
            "--format",
            "{{.Names}}|{{.Label \"com.docker.compose.project\"}}",
        ]) else {
            self.cleanup_failed("The stopped containers could not be listed.");
            return;
        };
        let names: Vec<&str> = listed
            .lines()
            .filter_map(|line| line.split_once('|'))
            .filter(|(name, project)| {
                project.is_empty() && !name.is_empty() && !name.starts_with("nextcloud-aio-")
            })
            .map(|(name, _)| name)
            .collect();
        if names.is_empty() {
            return;
        }
        let mut args = vec!["rm"];
        args.extend(&names);
        if self.command(SLOW, "docker", &args).success() {
            self.cleaned(&format!(
                "Removed stopped containers of no project: {}",
                names.join(", ")
            ));
        } else {
            self.cleanup_failed("docker rm of the stopped containers failed.");
        }
    }

    /// The references the managed Compose files name: their images stay, also
    /// while the project is down (`axiom stop`). `None`: one cannot be read.
    fn wanted(&self) -> Option<BTreeSet<String>> {
        let mut wanted = BTreeSet::new();
        for file in &self.lists.compose {
            let listed = self.answer(&["compose", "-f", file, "config", "--images"])?;
            wanted.extend(listed.lines().filter(|l| !l.is_empty()).map(named));
        }
        Some(wanted)
    }

    /// The images of all containers, also the stopped ones.
    fn used(&self) -> Option<BTreeSet<String>> {
        let ids = self.answer(&["ps", "-a", "-q", "--no-trunc"])?;
        let ids: Vec<&str> = ids.lines().filter(|l| !l.is_empty()).collect();
        if ids.is_empty() {
            return Some(BTreeSet::new());
        }
        let mut args = vec!["inspect", "--format", "{{.Image}}"];
        args.extend(ids);
        Some(self.answer(&args)?.lines().map(str::to_owned).collect())
    }

    /// Tagged images that nothing uses, if a registry still has them.
    fn remove_images(&mut self) {
        // Pulled images wait for the restart of their containers.
        if self.env.paths.image_pending_file().exists() {
            return;
        }
        let Some(listed) = self.answer(&["image", "ls", "--no-trunc", "--quiet"]) else {
            self.cleanup_failed("The images could not be listed.");
            return;
        };
        if listed.trim().is_empty() {
            return;
        }
        let (Some(used), Some(wanted)) = (self.used(), self.wanted()) else {
            self.env.logger.warn(
                "Which images are in use could not be told (containers or a Compose file); unused images stay tonight.",
            );
            return;
        };
        let ids: BTreeSet<&str> = listed
            .lines()
            .filter(|id| !id.is_empty() && !used.contains(*id))
            .collect();
        if ids.is_empty() {
            return;
        }
        let mut args = vec![
            "image",
            "inspect",
            "--format",
            "{{.Id}}\t{{json .RepoTags}}\t{{json .RepoDigests}}",
        ];
        args.extend(ids);
        let Some(inspected) = self.answer(&args) else {
            self.cleanup_failed("The unused images could not be inspected.");
            return;
        };
        let mut removed: Vec<String> = Vec::new();
        for line in inspected.lines() {
            let mut fields = line.splitn(3, '\t');
            let (Some(_), Some(tags), Some(digests)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let tags: Vec<String> = serde_json::from_str(tags).unwrap_or_default();
            let digests: Vec<String> = serde_json::from_str(digests).unwrap_or_default();
            let keep = tags.is_empty()
                || tags.iter().any(|t| t.starts_with(REPOSITORY))
                || tags.iter().any(|t| wanted.contains(&full(t)))
                || digests.iter().any(|d| wanted.contains(&named(d)));
            // Without a registry that has it, it could not come back: built here.
            let Some(digest) = digests.first().filter(|_| !keep) else {
                continue;
            };
            if self.answer(&["manifest", "inspect", digest]).is_none() {
                self.env.logger.info(&format!(
                    "The unused image {} stays: no registry says that it has it.",
                    tags[0]
                ));
                continue;
            }
            let mut args = vec!["rmi"];
            args.extend(tags.iter().map(String::as_str));
            if self.command(SLOW, "docker", &args).success() {
                removed.push(tags[0].clone());
            } else {
                self.env.logger.warn(&format!(
                    "The unused image {} could not be removed.",
                    tags[0]
                ));
            }
        }
        if !removed.is_empty() {
            let mut text = String::from("Removed unused images: ");
            let _ = write!(text, "{}", removed.join(", "));
            self.cleaned(&text);
        }
    }

    fn remove_build_cache(&mut self) {
        let output = self.command(SLOW, "docker", &["builder", "prune", "-a", "-f"]);
        if !output.success() {
            self.cleanup_failed("docker builder prune failed.");
            return;
        }
        if let Some(size) = freed(&output.stdout) {
            self.cleaned(&format!("Removed the Docker build cache: {size}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_compare_however_they_are_written() {
        assert_eq!(named("nginx"), "nginx:latest");
        assert_eq!(named("docker.io/library/nginx:1.29"), "nginx:1.29");
        assert_eq!(named("host:5000/app"), "host:5000/app:latest");
        assert_eq!(named("ghcr.io/x/y:2@sha256:ab"), "ghcr.io/x/y@sha256:ab");
    }

    #[test]
    fn the_freed_size_is_the_last_total() {
        assert_eq!(freed("ID SIZE\nTotal:\t1.2GB\n"), Some("1.2GB"));
        assert_eq!(freed("Total reclaimed space: 0B\n"), None);
        assert_eq!(freed(""), None);
    }
}
