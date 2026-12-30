//! The update rollback: before the pull of the container updates every
//! container's image is recorded and held under a tag; after the restart the
//! old image of each changed container stays tagged
//! `axiom-rollback/<container>:previous`, and `axiom updates history` shows
//! the commands that put it back. The record travels between the two phases
//! in `image-pending.tsv`. When the checks after the restart fail,
//! [`Rollback::revert`] puts the old images back by itself. The image can go
//! back, the data cannot.

use crate::error::Result;
use crate::exec::{Command, LogOptions, run_logged};
use crate::fsutil;
use crate::job::Env;
use jiff::Timestamp;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::time::Duration;

pub(crate) const REPOSITORY: &str = "axiom-rollback";
const PS_LIMIT: Duration = Duration::from_secs(15);
const INSPECT_LIMIT: Duration = Duration::from_secs(30);
const TAG_LIMIT: Duration = Duration::from_secs(15);
const REVERT_LIMIT: Duration = Duration::from_mins(10);

/// How long the old image of an update is kept (V-284, V-646).
const KEEP_PREVIOUS: i64 = 3 * 86_400;
/// The tenth field of a line whose old image is no longer held (V-645, V-647).
const GONE: &str = "gone";

/// A container as recorded before the image stages.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    reference: String,
    id: String,
    files: String,
    service: String,
    project: String,
    /// `org.opencontainers.image.version` of the image, if it has one.
    version: String,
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

/// The repository of a reference, without tag, digest and the parts Docker
/// Hub leaves out.
pub(crate) fn bare_repository(reference: &str) -> &str {
    let name = reference.split('@').next().unwrap_or_default();
    let name = match name.rfind(':') {
        // A colon before the last slash is the port of the registry.
        Some(colon) if !name[colon..].contains('/') => &name[..colon],
        _ => name,
    };
    let name = name.strip_prefix("docker.io/").unwrap_or(name);
    name.strip_prefix("library/").unwrap_or(name)
}

fn valid_digest(text: &str) -> bool {
    text.split_once('@').is_some_and(|(repo, id)| {
        !repo.is_empty()
            && repo
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '/' | ':'))
            && valid_image_id(id)
    })
}

/// Whether a line of the record holds no way back any more.
fn is_gone(line: &str) -> bool {
    line.split('\t').nth(9) == Some(GONE)
}

/// One container that runs a new image.
#[derive(Debug, PartialEq, Eq)]
pub struct Changed {
    pub name: String,
    pub reference: String,
    /// The new short image id.
    pub id: String,
    /// The versions from the image label before and after (empty if unknown).
    pub old_version: String,
    pub new_version: String,
    /// Build dates (`YYYY-MM-DD`) of the old and the new image, only looked
    /// up when the image has no version label (V-209); empty if unknown.
    pub old_built: String,
    pub new_built: String,
}

/// What [`Rollback::finish`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Finished {
    /// Containers that were recorded before the pull.
    pub scanned: usize,
    /// Containers whose image changed.
    pub changed: Vec<Changed>,
    /// Containers with a kept old image (this night's and earlier ones).
    pub kept: usize,
}

/// What [`Rollback::revert`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reverted {
    pub done: Vec<String>,
    pub failed: Vec<String>,
}

/// Records the images before the pull and keeps what changed after.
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

    /// The build date of an image (`YYYY-MM-DD`), empty if Docker cannot say.
    fn built(&self, id: &str) -> String {
        if !valid_image_id(id) {
            return String::new();
        }
        let Some(out) = self.run(
            INSPECT_LIMIT,
            &["image", "inspect", "--format", "{{.Created}}", id],
        ) else {
            return String::new();
        };
        let text = out.combined();
        let day: String = text.trim().chars().take(10).collect();
        let shaped = day.len() == 10
            && day.char_indices().all(|(i, c)| match i {
                4 | 7 => c == '-',
                _ => c.is_ascii_digit(),
            });
        if shaped { day } else { String::new() }
    }

    /// `repository@sha256:…` under which the registry still has this image
    /// (V-647); empty for one that was built here.
    fn digest(&self, id: &str, reference: &str) -> String {
        let Some(out) = self.run(
            INSPECT_LIMIT,
            &["image", "inspect", "--format", "{{json .RepoDigests}}", id],
        ) else {
            return String::new();
        };
        let list: Vec<String> = serde_json::from_str(out.stdout.trim()).unwrap_or_default();
        let wanted = bare_repository(reference);
        list.iter()
            .find(|d| bare_repository(d) == wanted)
            .or_else(|| list.first())
            .filter(|d| valid_digest(d))
            .cloned()
            .unwrap_or_default()
    }

    /// The build dates of an image pair, asked only for containers whose
    /// image carries no version label.
    fn built_pair(&self, old: &Seen, new_id: &str, new_version: &str) -> (String, String) {
        if !old.version.is_empty() && !new_version.is_empty() {
            return (String::new(), String::new());
        }
        (self.built(&old.id), self.built(new_id))
    }

    /// One entry per running container that AXIOM does not leave to someone
    /// else (AIO manages its own containers).
    fn inspect(&self) -> Option<Vec<(String, Seen)>> {
        self.running().filter(|found| !found.is_empty())
    }

    /// Like [`Self::inspect`], but "no container runs" is an answer (an empty
    /// list); `None` only if Docker could not be asked (V-200).
    fn running(&self) -> Option<Vec<(String, Seen)>> {
        let names = self.run(PS_LIMIT, &["ps", "--format", "{{.Names}}"])?;
        let names = names.combined();
        let names: Vec<&str> = names
            .lines()
            .filter(|n| valid_container(n))
            .filter(|n| !n.starts_with("nextcloud-aio-"))
            .collect();
        if names.is_empty() {
            return Some(Vec::new());
        }
        let mut args = vec![
            "inspect",
            "--format",
            "{{.Name}}|{{.Config.Image}}|{{.Image}}|{{index .Config.Labels \"com.docker.compose.project.config_files\"}}|{{index .Config.Labels \"com.docker.compose.service\"}}|{{index .Config.Labels \"com.docker.compose.project\"}}|{{index .Config.Labels \"org.opencontainers.image.version\"}}",
        ];
        let base = args.len();
        args.extend(&names);
        // One container that vanished since the listing fails the whole call:
        // then each is asked on its own, and only the vanished one is missing
        // (V-241). One that still runs but cannot be read is no answer.
        let text = if let Some(out) = self.run(INSPECT_LIMIT, &args) {
            out.combined()
        } else {
            let mut text = String::new();
            for name in &names {
                args.truncate(base);
                args.push(name);
                if let Some(out) = self.run(INSPECT_LIMIT, &args) {
                    text.push_str(&out.combined());
                    text.push('\n');
                } else {
                    let now = self.run(PS_LIMIT, &["ps", "--format", "{{.Names}}"])?;
                    if now.combined().lines().any(|n| n == *name) {
                        return None;
                    }
                }
            }
            text
        };
        Some(
            text.lines()
                .filter_map(|line| {
                    let mut fields = line.splitn(7, '|');
                    let name = fields.next()?.trim_start_matches('/').to_owned();
                    let seen = Seen {
                        reference: fields.next()?.to_owned(),
                        id: fields.next()?.to_owned(),
                        files: fields.next().unwrap_or_default().to_owned(),
                        service: fields.next().unwrap_or_default().to_owned(),
                        project: fields.next().unwrap_or_default().to_owned(),
                        version: fields.next().unwrap_or_default().trim().to_owned(),
                    };
                    (!name.is_empty()).then_some((name, seen))
                })
                .collect(),
        )
    }

    /// Before the pull: remembers every container's image and holds it under
    /// the tag `candidate`. Returns the Compose files with a container whose
    /// image could not be held: without a way back they are not pulled
    /// (V-241).
    ///
    /// # Errors
    /// Docker could not be asked; nothing is held.
    pub fn snapshot(&mut self) -> std::result::Result<Vec<String>, String> {
        self.before.clear();
        self.active = false;
        let found = self
            .running()
            .ok_or("the images of the running containers could not be recorded")?;
        let mut without = Vec::new();
        for (name, seen) in found {
            let tag = format!("{}:candidate", repository(&name));
            if valid_image_id(&seen.id) && self.run(TAG_LIMIT, &["tag", &seen.id, &tag]).is_some() {
                self.before.insert(name, seen);
                continue;
            }
            self.env.logger.warn(&format!(
                "Update rollback: could not tag the image of {name}."
            ));
            without.extend(seen.files.split(',').map(str::to_owned));
        }
        self.active = true;
        Ok(without)
    }

    /// The Compose files of the recorded containers.
    pub fn files(&self) -> Vec<String> {
        let mut files: Vec<String> = self
            .before
            .values()
            .flat_map(|seen| seen.files.split(','))
            .filter(|file| file.starts_with('/'))
            .map(str::to_owned)
            .collect();
        files.sort();
        files.dedup();
        files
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

    /// Writes the record of the pull (after it succeeded) for the restart
    /// that follows the backup. A failed write is a warning: the restart then
    /// finds no pending update and changes nothing.
    pub fn save_pending(&self, now: i64) -> bool {
        let mut text = format!("# pulled {now}\n");
        for (name, seen) in &self.before {
            text.push_str(
                &[
                    name.as_str(),
                    &seen.reference,
                    &seen.id,
                    &seen.files,
                    &seen.service,
                    &seen.project,
                    &seen.version,
                ]
                .join("\t"),
            );
            text.push('\n');
        }
        let file = self.env.paths.image_pending_file();
        match fsutil::write_atomic(&file, text.as_bytes(), 0o600) {
            Ok(()) => true,
            Err(error) => {
                self.env.logger.warn(&format!(
                    "The record of the pulled images {} could not be written ({error}); the containers keep their images tonight.",
                    file.display()
                ));
                false
            }
        }
    }

    /// Removes the pending record (a failed pull, or the update is done).
    pub fn clear_pending(&self) {
        let file = self.env.paths.image_pending_file();
        if fs::symlink_metadata(&file).is_ok() {
            let _ = fs::remove_file(&file);
        }
    }

    /// Reads the record of the pull. `Err` carries the reason that there is
    /// nothing to restart for (none, too old, unreadable); the old record is
    /// removed when it is too old.
    ///
    /// # Errors
    /// The reason text.
    pub fn load_pending(&mut self, now: i64, max_age: i64) -> std::result::Result<(), String> {
        self.before.clear();
        self.active = false;
        let file = self.env.paths.image_pending_file();
        let regular = fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
        if !regular {
            return Err("no pulled container update is pending".to_owned());
        }
        let text = fs::read_to_string(&file)
            .map_err(|e| format!("the record of the pulled images is unreadable ({e})"))?;
        let mut lines = text.lines();
        let pulled = lines
            .next()
            .and_then(|l| l.strip_prefix("# pulled "))
            .and_then(|n| n.trim().parse::<i64>().ok())
            .ok_or_else(|| "the record of the pulled images is malformed".to_owned())?;
        if now - pulled > max_age {
            self.clear_pending();
            return Err(
                "the pulled images are too old (the pull of an earlier night); nothing is restarted"
                    .to_owned(),
            );
        }
        for line in lines {
            let mut f = line.splitn(7, '\t');
            let (Some(name), Some(reference), Some(id)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            if !valid_container(name) || !valid_image_id(id) {
                continue;
            }
            self.before.insert(
                name.to_owned(),
                Seen {
                    reference: reference.to_owned(),
                    id: id.to_owned(),
                    files: f.next().unwrap_or_default().to_owned(),
                    service: f.next().unwrap_or_default().to_owned(),
                    project: f.next().unwrap_or_default().to_owned(),
                    version: f.next().unwrap_or_default().to_owned(),
                },
            );
        }
        self.active = true;
        Ok(())
    }

    /// Read only (V-136, 6): which containers of the record already run a
    /// different image than before the pull, e.g. right after the restart
    /// of the backup. Nothing is tagged, removed or cleared: the record stays
    /// for the update stage and its way back. Never fails; empty if there is
    /// no usable record or the containers cannot be inspected.
    pub fn observe(&mut self, now: i64, max_age: i64) -> Vec<Changed> {
        if self.load_pending(now, max_age).is_err() {
            return Vec::new();
        }
        self.active = false;
        let Some(after) = self.inspect() else {
            return Vec::new();
        };
        let short = |id: &str| id.get(7..19).unwrap_or(id).to_owned();
        after
            .into_iter()
            .filter_map(|(name, seen)| {
                let before = self.before.get(&name)?;
                (before.id != seen.id).then(|| {
                    let (old_built, new_built) = self.built_pair(before, &seen.id, &seen.version);
                    Changed {
                        name,
                        reference: before.reference.clone(),
                        id: short(&seen.id),
                        old_version: before.version.clone(),
                        new_version: seen.version,
                        old_built,
                        new_built,
                    }
                })
            })
            .collect()
    }

    /// After the restart: every container whose image changed keeps its old
    /// image under `previous` and gets a line in the state file; the
    /// `candidate` tags go. Never fails.
    pub fn finish(&mut self, now: i64) -> Finished {
        let mut found = Finished::default();
        if !self.active {
            return found;
        }
        found.scanned = self.before.len();
        self.active = false;
        let after: BTreeMap<String, (String, String)> = if let Some(found) = self.inspect() {
            found
                .into_iter()
                .map(|(n, s)| (n, (s.id, s.version)))
                .collect()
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
            let mut candidate_done = after.get(name).is_some_and(|(id, _)| *id == seen.id);
            if let Some((new_id, new_version)) = after.get(name)
                && *new_id != seen.id
            {
                let tag = format!("{repo}:previous");
                if self.run(TAG_LIMIT, &["tag", &seen.id, &tag]).is_some() {
                    candidate_done = true;
                    let short = |id: &str| id.get(7..19).unwrap_or(id).to_owned();
                    let (old_built, new_built) = self.built_pair(seen, new_id, new_version);
                    found.changed.push(Changed {
                        name: name.clone(),
                        reference: seen.reference.clone(),
                        id: short(new_id),
                        old_version: seen.version.clone(),
                        new_version: new_version.clone(),
                        old_built,
                        new_built,
                    });
                    let digest = self.digest(&seen.id, &seen.reference);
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
                            &digest,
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
        found.kept = lines.values().filter(|line| !is_gone(line)).count();
        self.clear_pending();
        found
    }

    /// The recorded containers of these files whose reference no longer points
    /// to the image they ran: name, reference and the image it points to now
    /// (`None`: Docker did not say). The record holds every running container,
    /// so only these have a pulled image.
    fn moved(&self, files: &[String]) -> Vec<(String, String, Option<String>)> {
        if !self.active {
            return Vec::new();
        }
        let mut now: BTreeMap<&str, Option<String>> = BTreeMap::new();
        self.before
            .iter()
            .filter(|(_, seen)| seen.files.split(',').any(|f| files.iter().any(|g| g == f)))
            .filter_map(|(name, seen)| {
                let id = now.entry(&seen.reference).or_insert_with(|| {
                    let args = ["image", "inspect", "--format", "{{.Id}}", &seen.reference];
                    let id = self.run(TAG_LIMIT, &args)?.stdout.trim().to_owned();
                    (!id.is_empty()).then_some(id)
                });
                (id.as_deref() != Some(seen.id.as_str()))
                    .then(|| (name.clone(), seen.reference.clone(), id.clone()))
            })
            .collect()
    }

    /// Whether an image was pulled for one of these files that it does not run.
    #[must_use]
    pub fn touches(&self, files: &[String]) -> bool {
        !self.moved(files).is_empty()
    }

    /// V-459: points the references of these files back to the old images for
    /// one start, so that the services run what they ran before the backup.
    /// Returns what [`Self::release`] needs to point them to the pulled images
    /// again; `None` if not every one could be held, then nothing is changed.
    pub fn hold_for_start(&mut self, files: &[String]) -> Option<Vec<(String, String)>> {
        let moved = self.moved(files);
        let mut pulled: Vec<(String, String)> = Vec::new();
        for (_, reference, id) in &moved {
            let id = id.clone()?;
            if !pulled.iter().any(|(r, _)| r == reference) {
                pulled.push((reference.clone(), id));
            }
        }
        if self.tag_old(&moved).len() < moved.len() {
            self.release(&pulled);
            return None;
        }
        Some(pulled)
    }

    /// Points the references to the pulled images again.
    pub fn release(&self, pulled: &[(String, String)]) {
        for (reference, id) in pulled {
            if self.run(TAG_LIMIT, &["tag", id, reference]).is_none() {
                self.env.logger.warn(&format!(
                    "{reference} could not be pointed to the pulled image again; it is pulled anew tomorrow."
                ));
            }
        }
    }

    /// V-212: the services of a Compose file whose backup failed start
    /// again with the old image: the reference (`image:tag`) points to the
    /// image of the `candidate` tag before `compose up` creates the
    /// containers. The record of the pull must be loaded. Returns the
    /// containers held back.
    pub fn hold_old(&mut self, files: &[String]) -> Vec<String> {
        self.tag_old(&self.moved(files))
    }

    /// Points these references to their `candidate` tags; the names it worked for.
    fn tag_old(&self, moved: &[(String, String, Option<String>)]) -> Vec<String> {
        let mut held = Vec::new();
        for (name, reference, _) in moved {
            let candidate = format!("{}:candidate", repository(name));
            if !reference.is_empty()
                && self
                    .run(TAG_LIMIT, &["tag", &candidate, reference])
                    .is_some()
            {
                held.push(name.clone());
            }
        }
        held
    }

    /// V-284, V-646: the old image of an update is kept three days, then its
    /// tag goes and the cleanup that follows removes the image. A tag that
    /// is gone already (removed by hand) is not tried again (V-645). The
    /// line stays with the digest, so that the image can be pulled again
    /// (V-647); without one it goes.
    pub fn expire(&self, now: i64) {
        let cutoff = Timestamp::from_second(now - KEEP_PREVIOUS)
            .unwrap_or(Timestamp::UNIX_EPOCH)
            .to_zoned_datetime(self.env.zone.clone())
            .strftime("%Y-%m-%d")
            .to_string();
        let lines = self.read_lines();
        let mut kept: BTreeMap<String, String> = BTreeMap::new();
        let mut changed = false;
        for (name, line) in lines {
            if is_gone(&line) {
                kept.insert(name, line);
                continue;
            }
            let old = line
                .split('\t')
                .nth(4)
                .is_some_and(|day| day.len() == 10 && day < cutoff.as_str());
            let tag = format!("{}:previous", repository(&name));
            // `None`: Docker did not answer, so nothing is concluded.
            let listed = self
                .run(TAG_LIMIT, &["image", "ls", "--quiet", &tag])
                .map(|out| !out.stdout.trim().is_empty());
            let gone = match listed {
                Some(false) => true,
                // A tag that cannot be removed keeps its line: next night again.
                _ => old && self.run(TAG_LIMIT, &["rmi", &tag]).is_some(),
            };
            if !gone {
                kept.insert(name, line);
                continue;
            }
            changed = true;
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.get(8).is_some_and(|d| valid_digest(d)) {
                let mut fields: Vec<&str> = fields.into_iter().take(9).collect();
                fields.push(GONE);
                kept.insert(name, fields.join("\t"));
            }
        }
        if !changed {
            return;
        }
        let data: String = kept.values().fold(String::new(), |mut acc, l| {
            acc.push_str(l);
            acc.push('\n');
            acc
        });
        if let Err(e) = fsutil::write_atomic(
            &self.env.paths.image_rollback_file(),
            data.as_bytes(),
            0o600,
        ) {
            self.env
                .logger
                .warn(&format!("The rollback record could not be written ({e})."));
        }
    }

    /// V-282: containers with a new image that Docker has restarted at least
    /// `at_least` times since it created them. They crash after a while, so
    /// they may look healthy at the moment they are judged.
    pub fn restarting(&self, at_least: u32) -> Vec<String> {
        if !self.active {
            return Vec::new();
        }
        let Some(running) = self.running() else {
            return Vec::new();
        };
        running
            .into_iter()
            .filter(|(name, now)| {
                self.before
                    .get(name)
                    .is_some_and(|before| before.id != now.id)
            })
            .filter(|(name, _)| {
                self.run(
                    PS_LIMIT,
                    &["inspect", "--format", "{{.RestartCount}}", name],
                )
                .and_then(|out| out.combined().trim().parse::<u32>().ok())
                .is_some_and(|count| count >= at_least)
            })
            .map(|(name, _)| name)
            .collect()
    }

    /// The restart failed its checks: every container whose image changed or
    /// that is gone gets its old image back (the `candidate` tag becomes the reference
    /// again, the service is recreated without a pull). Data that a new
    /// version already migrated is not touched; that stays a decision of
    /// the operator.
    pub fn revert(&mut self) -> Reverted {
        let mut result = Reverted::default();
        if !self.active {
            return result;
        }
        // V-200: a container that is gone after the update (the new one could
        // not be created) gets its old image back as well. Without an answer
        // from Docker nothing can be judged and nothing is touched.
        let Some(running) = self.running() else {
            return result;
        };
        let after: BTreeMap<String, String> = running.into_iter().map(|(n, s)| (n, s.id)).collect();
        let changed: Vec<(String, Seen)> = self
            .before
            .iter()
            .filter(|(name, seen)| after.get(*name).is_none_or(|id| *id != seen.id))
            .map(|(n, s)| (n.clone(), s.clone()))
            .collect();
        for (name, seen) in changed {
            let candidate = format!("{}:candidate", repository(&name));
            let usable = !seen.files.is_empty()
                && !seen.service.is_empty()
                && seen.files != "<no value>"
                && self
                    .run(TAG_LIMIT, &["tag", &candidate, &seen.reference])
                    .is_some();
            if !usable {
                result.failed.push(name);
                continue;
            }
            let mut args: Vec<String> = vec!["compose".to_owned()];
            if !seen.project.is_empty() && valid_project(&seen.project) {
                args.push("-p".to_owned());
                args.push(seen.project.clone());
            }
            for file in seen.files.split(',') {
                args.push("-f".to_owned());
                args.push(file.to_owned());
            }
            args.extend(
                [
                    "up",
                    "-d",
                    "--no-deps",
                    "--force-recreate",
                    "--pull",
                    "never",
                ]
                .map(str::to_owned),
            );
            args.push(seen.service.clone());
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            if self.run(REVERT_LIMIT, &refs).is_some() {
                result.done.push(name);
            } else {
                result.failed.push(name);
            }
        }
        result
    }
}

fn valid_project(project: &str) -> bool {
    project.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && project
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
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
        .filter(|line| !is_gone(line))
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

/// `axiom updates history`: the containers with a kept old image and the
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
        let mut fields = line.splitn(10, '\t');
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
        let digest = fields.next().filter(|d| valid_digest(d));
        let repo = repository(name);
        let present = !is_gone(line)
            && env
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
        if present {
            let _ = writeln!(out, "  docker tag {repo}:previous {reference}");
        } else if let Some(digest) = digest {
            // V-647: the registry still knows the old image by its digest.
            let _ = writeln!(out, "  docker pull {digest}");
            let _ = writeln!(out, "  docker tag {digest} {reference}");
        } else {
            continue;
        }
        if !files.is_empty() && !service.is_empty() && files != "<no value>" {
            let project_option = if valid_project(project) {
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
        "\nNotes: the next night pulls the newest image again; pin the tag in the Compose file or put the project on the exclusion list (updates.exclude) until the problem is solved."
    );
    let _ = writeln!(
        out,
        "A database that has already migrated its data may not start with the old image: restore it from the backup instead."
    );
    Ok(())
}
