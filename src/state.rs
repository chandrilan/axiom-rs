//! The run marker (`active-run`): proof that a changing run is unfinished.
//!
//! A marker is never overwritten, except one with status `done` (a run that
//! failed but verified that nothing is left to recover). It is removed only
//! by the run that owns it, after its postconditions were verified. Anything
//! else leaves it for recovery to inspect.
//!
//! Three statuses (V-207): `running`, `needs-recovery` and `done`; how a run
//! stopped is the separate field `cause` (`incomplete`, `failed`,
//! `interrupted`). Markers of the older format (status `incomplete`,
//! `failed`, `failed-recovered`, `interrupted`) are read as the matching pair
//! and written in the new format.

use crate::error::{Error, Result};
use crate::fsutil;
use crate::lock::MaintenanceLock;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Marker format version.
pub const FORMAT: u32 = 1;

/// State of a run as recorded in the marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunStatus {
    Running,
    /// The run stopped without finishing and nothing says the world is fine:
    /// recovery inspects it (`cause` tells how it stopped).
    NeedsRecovery,
    /// The run failed, but verified that nothing is left to recover; the next
    /// run replaces the marker with a warning.
    Done,
}

/// How a run stopped (the reason next to a status other than `running`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// The process ended with status 0 without removing the marker.
    Incomplete,
    /// The run failed with an exit status.
    Failed,
    /// HUP, INT or TERM.
    Interrupted,
}

impl Cause {
    /// The text used in messages.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incomplete => "incomplete",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }
}

impl RunStatus {
    /// The text of the status as written in the marker.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NeedsRecovery => "needs-recovery",
            Self::Done => "done",
        }
    }
}

/// The content of the marker file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawMarker")]
pub struct Marker {
    pub format: u32,
    pub run_id: String,
    pub boot_id: String,
    pub pid: u32,
    /// Start time, seconds since the Unix epoch.
    pub started_at: i64,
    pub phase: String,
    pub status: RunStatus,
    /// How the run stopped; none while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<i32>,
}

impl Marker {
    /// One word for messages: `running`, or how the run stopped
    /// (`incomplete`, `failed`, `interrupted`), `failed-recovered` for a
    /// `done` run that failed.
    #[must_use]
    pub fn describe(&self) -> &'static str {
        match (self.status, self.cause) {
            (RunStatus::Running, _) => "running",
            (RunStatus::Done, _) => "failed-recovered",
            (RunStatus::NeedsRecovery, Some(cause)) => cause.as_str(),
            (RunStatus::NeedsRecovery, None) => "needs-recovery",
        }
    }

    /// Whether the run failed and has told so itself (an alert or a message
    /// went out): the cause is `failed`.
    #[must_use]
    pub fn reported_itself(&self) -> bool {
        self.cause == Some(Cause::Failed)
    }
}

/// The marker as written, in either format: the status is a word, so the
/// old statuses can be translated (V-207 transition rule).
#[derive(Deserialize)]
struct RawMarker {
    format: u32,
    run_id: String,
    boot_id: String,
    pid: u32,
    started_at: i64,
    phase: String,
    status: String,
    #[serde(default)]
    cause: Option<Cause>,
    #[serde(default)]
    exit_status: Option<i32>,
}

impl TryFrom<RawMarker> for Marker {
    type Error = String;

    fn try_from(raw: RawMarker) -> std::result::Result<Self, String> {
        let (status, cause) = match raw.status.as_str() {
            "running" => (RunStatus::Running, None),
            "needs-recovery" => (RunStatus::NeedsRecovery, raw.cause),
            "done" => (RunStatus::Done, raw.cause),
            // the format before V-207
            "incomplete" => (RunStatus::NeedsRecovery, Some(Cause::Incomplete)),
            "failed" => (RunStatus::NeedsRecovery, Some(Cause::Failed)),
            "failed-recovered" => (RunStatus::Done, Some(Cause::Failed)),
            "interrupted" => (RunStatus::NeedsRecovery, Some(Cause::Interrupted)),
            other => return Err(format!("unknown run status '{other}'")),
        };
        Ok(Self {
            format: raw.format,
            run_id: raw.run_id,
            boot_id: raw.boot_id,
            pid: raw.pid,
            started_at: raw.started_at,
            phase: raw.phase,
            status,
            cause,
            exit_status: raw.exit_status,
        })
    }
}

/// How a run ended, for [`RunState::conclude`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Stopped by HUP, INT or TERM.
    Signal,
    /// The process exits with status 0.
    Success,
    /// The process exits with a failure; `safe` is true only if the caller
    /// verified that nothing changed or everything was restored.
    Failure { safe: bool, exit_status: i32 },
}

/// Access to the marker file.
#[derive(Debug)]
pub struct RunState {
    path: PathBuf,
}

impl RunState {
    /// Marker at `path` (normally `Paths::run_marker`).
    #[must_use]
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Reads the marker; `None` if there is none.
    ///
    /// # Errors
    /// Configuration error (exit 3) if the marker is a symlink, not a
    /// regular file, or unreadable.
    pub fn read(&self) -> Result<Option<Marker>> {
        match fs::symlink_metadata(&self.path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(unusable(&self.path, &err.to_string())),
            Ok(meta) if !meta.file_type().is_file() => {
                return Err(unusable(&self.path, "not a regular file"));
            }
            Ok(_) => {}
        }
        let text =
            fs::read_to_string(&self.path).map_err(|err| unusable(&self.path, &err.to_string()))?;
        toml::from_str(&text)
            .map(Some)
            .map_err(|err| unusable(&self.path, err.message()))
    }

    /// Starts a run. Only possible while holding the maintenance lock.
    ///
    /// Returns a warning text if a `failed-recovered` marker was replaced.
    ///
    /// # Errors
    /// Exit 1 if an unfinished marker exists (recovery must inspect it);
    /// exit 3 if the marker file itself is unusable.
    pub fn begin(
        &self,
        proof: &MaintenanceLock,
        run_id: &str,
        boot_id: &str,
        pid: u32,
        now: i64,
    ) -> Result<Option<String>> {
        let mut warning = None;
        if let Some(old) = self.read()? {
            if old.status == RunStatus::Done {
                warning = Some(
                    "The previous run failed, but its system state was verified as safe; \
                     its marker is replaced."
                        .to_owned(),
                );
            } else {
                return Err(Error::failure(format!(
                    "An unfinished AXIOM run exists (status={}, phase={}); recovery must \
                     inspect it before another run starts; run 'axiom boot recover'.",
                    old.describe(),
                    old.phase
                )));
            }
        }
        self.replace(proof, run_id, boot_id, pid, now)?;
        Ok(warning)
    }

    /// Writes the marker of a new run over whatever is there, in one step:
    /// recovery takes over, and there is no moment without a marker.
    ///
    /// # Errors
    /// The marker cannot be written.
    pub fn replace(
        &self,
        _proof: &MaintenanceLock,
        run_id: &str,
        boot_id: &str,
        pid: u32,
        now: i64,
    ) -> Result<()> {
        self.write(&Marker {
            format: FORMAT,
            run_id: run_id.to_owned(),
            boot_id: boot_id.to_owned(),
            pid,
            started_at: now,
            phase: "start".to_owned(),
            status: RunStatus::Running,
            cause: None,
            exit_status: None,
        })
    }

    /// [`Self::set_phase`] for a running job: a failure is only a warning.
    pub fn note_phase(&self, logger: &crate::log::Logger, run_id: &str, phase: &str) {
        if let Err(error) = self.set_phase(run_id, phase) {
            logger.warn(&format!(
                "Cannot record the phase {phase}: {}",
                error.message()
            ));
        }
    }

    /// Records the current phase of the own run.
    ///
    /// # Errors
    /// Fails if the phase name is invalid, no marker exists or it belongs to
    /// another run.
    pub fn set_phase(&self, run_id: &str, phase: &str) -> Result<()> {
        check_phase(phase)?;
        let mut marker = self.own(run_id)?;
        phase.clone_into(&mut marker.phase);
        self.write(&marker)
    }

    /// Removes the marker after the caller verified the postconditions.
    ///
    /// # Errors
    /// Fails if the marker belongs to another run.
    pub fn finish(&self, run_id: &str) -> Result<()> {
        self.own(run_id)?;
        fs::remove_file(&self.path).map_err(|err| unusable(&self.path, &err.to_string()))?;
        if let Some(dir) = self.path.parent() {
            let _ = fs::File::open(dir).and_then(|d| d.sync_all());
        }
        Ok(())
    }

    /// Final marker write when the process ends without `finish`. Does
    /// nothing if the marker is gone or belongs to another run. Returns the
    /// status that was recorded.
    ///
    /// # Errors
    /// Fails if the marker cannot be rewritten.
    pub fn conclude(&self, run_id: &str, ending: Ending) -> Result<Option<RunStatus>> {
        let Some(mut marker) = self.read()? else {
            return Ok(None);
        };
        if marker.run_id != run_id || marker.status != RunStatus::Running {
            return Ok(None);
        }
        let (status, cause, exit_status) = match ending {
            Ending::Signal => (RunStatus::NeedsRecovery, Cause::Interrupted, None),
            Ending::Success => (RunStatus::NeedsRecovery, Cause::Incomplete, Some(0)),
            Ending::Failure {
                safe: true,
                exit_status,
            } => (RunStatus::Done, Cause::Failed, Some(exit_status)),
            Ending::Failure {
                safe: false,
                exit_status,
            } => (RunStatus::NeedsRecovery, Cause::Failed, Some(exit_status)),
        };
        marker.status = status;
        marker.cause = Some(cause);
        marker.exit_status = exit_status;
        self.write(&marker)?;
        Ok(Some(status))
    }

    fn own(&self, run_id: &str) -> Result<Marker> {
        match self.read()? {
            Some(marker) if marker.run_id == run_id => Ok(marker),
            Some(_) => Err(Error::failure("the run marker belongs to another run")),
            None => Err(Error::failure("there is no run marker")),
        }
    }

    fn write(&self, marker: &Marker) -> Result<()> {
        let text = toml::to_string(marker)
            .map_err(|err| Error::failure(format!("cannot serialize the run marker: {err}")))?;
        fsutil::write_atomic(&self.path, text.as_bytes(), 0o600)
    }

    /// The marker path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn check_phase(phase: &str) -> Result<()> {
    let mut chars = phase.chars();
    let valid = phase.len() <= 48
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if valid {
        Ok(())
    } else {
        Err(Error::failure(format!("invalid phase name '{phase}'")))
    }
}

fn unusable(path: &Path, why: &str) -> Error {
    Error::config(format!("run marker {} is unusable: {why}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::Locks;

    struct Fixture {
        _dir: tempfile::TempDir,
        state: RunState,
        proof: MaintenanceLock,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let locks = Locks::open(dir.path().join("locks")).unwrap();
        let proof = locks.maintenance().unwrap().unwrap();
        let state = RunState::new(dir.path().join("active-run"));
        Fixture {
            _dir: dir,
            state,
            proof,
        }
    }

    fn begin(f: &Fixture, run: &str) -> Result<Option<String>> {
        f.state.begin(&f.proof, run, "boot-1", 42, 1_000)
    }

    #[test]
    fn a_run_goes_through_begin_phase_finish() {
        let f = fixture();
        assert!(f.state.read().unwrap().is_none());
        begin(&f, "run-a").unwrap();
        f.state.set_phase("run-a", "backup").unwrap();
        let marker = f.state.read().unwrap().unwrap();
        assert_eq!(marker.phase, "backup");
        assert_eq!(marker.status, RunStatus::Running);
        assert_eq!(marker.pid, 42);
        f.state.finish("run-a").unwrap();
        assert!(f.state.read().unwrap().is_none());
    }

    #[test]
    fn an_existing_marker_is_never_overwritten() {
        let f = fixture();
        begin(&f, "run-a").unwrap();
        f.state.set_phase("run-a", "backup").unwrap();
        let err = begin(&f, "run-b").unwrap_err();
        assert_eq!(err.exit_code(), 1);
        let text = err.to_string();
        assert!(text.contains("status=running, phase=backup"), "{text}");
        assert!(text.contains("axiom boot recover"));
        assert_eq!(f.state.read().unwrap().unwrap().run_id, "run-a");
    }

    #[test]
    fn a_failed_recovered_marker_is_replaced_with_a_warning() {
        let f = fixture();
        begin(&f, "run-a").unwrap();
        f.state
            .conclude(
                "run-a",
                Ending::Failure {
                    safe: true,
                    exit_status: 1,
                },
            )
            .unwrap();
        let warning = begin(&f, "run-b").unwrap().expect("warning");
        assert!(warning.contains("verified as safe"));
        assert_eq!(f.state.read().unwrap().unwrap().run_id, "run-b");
    }

    #[test]
    fn only_the_owner_may_change_or_remove_the_marker() {
        let f = fixture();
        begin(&f, "run-a").unwrap();
        assert!(f.state.set_phase("run-b", "x").is_err());
        assert!(f.state.finish("run-b").is_err());
        assert!(f.state.read().unwrap().is_some());
    }

    #[test]
    fn phase_names_are_validated() {
        let f = fixture();
        begin(&f, "run-a").unwrap();
        for bad in ["", "Backup", "1x", "a b", &"a".repeat(49)] {
            assert!(f.state.set_phase("run-a", bad).is_err(), "{bad}");
        }
    }

    /// V-206: the other half of the marker table (the recovery side is in
    /// `recovery::tests`): every ending leaves a status that either lets the
    /// next run begin at once (only `failed-recovered`, with a warning) or is
    /// refused until recovery has handled it.
    #[test]
    fn every_ending_leaves_a_marker_with_a_defined_way_back() {
        let endings = [
            (Ending::Signal, RunStatus::NeedsRecovery, false),
            (Ending::Success, RunStatus::NeedsRecovery, false),
            (
                Ending::Failure {
                    safe: false,
                    exit_status: 1,
                },
                RunStatus::NeedsRecovery,
                false,
            ),
            (
                Ending::Failure {
                    safe: true,
                    exit_status: 1,
                },
                RunStatus::Done,
                true,
            ),
        ];
        for (ending, status, next_run_may_begin) in endings {
            let f = fixture();
            begin(&f, "run-a").unwrap();
            assert_eq!(f.state.conclude("run-a", ending).unwrap(), Some(status));
            let next = begin(&f, "run-b");
            assert_eq!(next.is_ok(), next_run_may_begin, "{status:?}");
            if next_run_may_begin {
                assert!(next.unwrap().is_some(), "with a warning");
            } else {
                assert_eq!(next.unwrap_err().exit_code(), 1, "{status:?}");
                // the way back: only the owner of the marker, or recovery
                // after archiving it, gets past it
                assert_eq!(f.state.read().unwrap().unwrap().run_id, "run-a");
            }
        }
        // a run that never ended stays `running` and is refused as well
        let f = fixture();
        begin(&f, "run-a").unwrap();
        assert!(begin(&f, "run-b").is_err());
    }

    #[test]
    fn ending_decides_the_final_status() {
        let cases = [
            (
                Ending::Signal,
                RunStatus::NeedsRecovery,
                Cause::Interrupted,
                None,
            ),
            (
                Ending::Success,
                RunStatus::NeedsRecovery,
                Cause::Incomplete,
                Some(0),
            ),
            (
                Ending::Failure {
                    safe: false,
                    exit_status: 3,
                },
                RunStatus::NeedsRecovery,
                Cause::Failed,
                Some(3),
            ),
            (
                Ending::Failure {
                    safe: true,
                    exit_status: 1,
                },
                RunStatus::Done,
                Cause::Failed,
                Some(1),
            ),
        ];
        for (ending, status, cause, exit) in cases {
            let f = fixture();
            begin(&f, "run-a").unwrap();
            assert_eq!(f.state.conclude("run-a", ending).unwrap(), Some(status));
            let marker = f.state.read().unwrap().unwrap();
            assert_eq!(
                (marker.status, marker.cause, marker.exit_status),
                (status, Some(cause), exit)
            );
        }
    }

    /// V-207 transition rule: a marker in the format before the change is
    /// read as the matching pair of status and cause, and is written in the
    /// new format by the next change.
    #[test]
    fn a_marker_of_the_old_format_is_read_as_status_and_cause() {
        let old = [
            ("running", RunStatus::Running, None, "running"),
            (
                "incomplete",
                RunStatus::NeedsRecovery,
                Some(Cause::Incomplete),
                "incomplete",
            ),
            (
                "failed",
                RunStatus::NeedsRecovery,
                Some(Cause::Failed),
                "failed",
            ),
            (
                "failed-recovered",
                RunStatus::Done,
                Some(Cause::Failed),
                "failed-recovered",
            ),
            (
                "interrupted",
                RunStatus::NeedsRecovery,
                Some(Cause::Interrupted),
                "interrupted",
            ),
        ];
        for (word, status, cause, described) in old {
            let f = fixture();
            fs::write(
                f.state.path(),
                format!(
                    "format = 1\nrun_id = \"old\"\nboot_id = \"b\"\npid = 1\nstarted_at = 5\nphase = \"backup\"\nstatus = \"{word}\"\n"
                ),
            )
            .unwrap();
            let marker = f.state.read().unwrap().unwrap();
            assert_eq!((marker.status, marker.cause), (status, cause), "{word}");
            assert_eq!(marker.describe(), described, "{word}");
        }
        // the new format round-trips, and an unknown word is no marker
        let f = fixture();
        begin(&f, "run-a").unwrap();
        f.state.conclude("run-a", Ending::Signal).unwrap();
        let text = fs::read_to_string(f.state.path()).unwrap();
        assert!(text.contains("status = \"needs-recovery\""), "{text}");
        assert!(text.contains("cause = \"interrupted\""), "{text}");
        fs::write(f.state.path(), text.replace("needs-recovery", "mystery")).unwrap();
        assert_eq!(f.state.read().unwrap_err().exit_code(), 3);
    }

    #[test]
    fn conclude_leaves_foreign_or_already_concluded_markers_alone() {
        let f = fixture();
        assert_eq!(f.state.conclude("run-a", Ending::Signal).unwrap(), None);
        begin(&f, "run-a").unwrap();
        assert_eq!(f.state.conclude("run-b", Ending::Signal).unwrap(), None);
        f.state.conclude("run-a", Ending::Signal).unwrap();
        assert_eq!(
            f.state.conclude("run-a", Ending::Success).unwrap(),
            None,
            "a concluded marker keeps its first final status"
        );
        let marker = f.state.read().unwrap().unwrap();
        assert_eq!(
            (marker.status, marker.cause),
            (RunStatus::NeedsRecovery, Some(Cause::Interrupted))
        );
    }

    #[test]
    fn a_symlink_or_directory_as_marker_is_a_configuration_error() {
        let f = fixture();
        let target = f.state.path().with_file_name("elsewhere");
        fs::write(&target, "x").unwrap();
        std::os::unix::fs::symlink(&target, f.state.path()).unwrap();
        assert_eq!(f.state.read().unwrap_err().exit_code(), 3);
        assert_eq!(begin(&f, "run-a").unwrap_err().exit_code(), 3);
    }

    #[test]
    fn a_corrupt_marker_blocks_new_runs() {
        let f = fixture();
        fs::write(f.state.path(), "this is not toml = = =").unwrap();
        assert_eq!(begin(&f, "run-a").unwrap_err().exit_code(), 3);
    }
}
