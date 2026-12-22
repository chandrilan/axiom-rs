//! What a job that changes the system needs from the outside world.

use crate::error::Error;
use crate::exec::Runner;
use crate::history::History;
use crate::log::Logger;
use crate::notify::Notify;
use crate::paths::Paths;
use crate::record::{Facts, Recorder};
use crate::state::Ending;
use jiff::tz::TimeZone;

/// The context of one job (Timeshift snapshot, backup, updates, …). The
/// outside world is behind [`Runner`] and [`Notify`], so tests replay
/// recorded outputs and read the messages afterwards.
pub struct Env<'a> {
    pub paths: &'a Paths,
    pub runner: &'a dyn Runner,
    pub logger: &'a Logger,
    pub notify: &'a dyn Notify,
    /// The archive; `None` if it could not be opened (best effort).
    pub history: Option<&'a History>,
    /// Facts of the nightly run; none outside it.
    pub facts: &'a Facts,
    /// Seconds since the epoch.
    pub now: i64,
    /// Zone for stamps and weekdays (local time in production).
    pub zone: TimeZone,
    /// The id of the nightly run (`AXIOM_NIGHTLY_RUN_ID`), if one runs.
    pub nightly_run_id: Option<String>,
    /// `AIO_ENABLED` (V-298): without Nextcloud AIO every AIO step is left
    /// out and nothing waits for it.
    pub aio: bool,
}

impl Env<'_> {
    /// The state of Nextcloud AIO; [`State::Off`](crate::aio::State::Off)
    /// without a look when this machine has none.
    #[must_use]
    pub fn inspect_aio(&self) -> crate::aio::Inspection {
        crate::aio::inspect_if(self.aio, self.runner, self.logger)
    }

    /// "AIO and " at the start of a list in a message, nothing without AIO.
    #[must_use]
    pub fn aio_and(&self) -> &'static str {
        if self.aio { "AIO and " } else { "" }
    }

    /// The end of a list in a message: ", AIO and", or " and" without AIO.
    #[must_use]
    pub fn and_aio(&self) -> &'static str {
        if self.aio { ", AIO and" } else { " and" }
    }

    /// The writer of incident and evidence files.
    #[must_use]
    pub fn recorder(&self) -> Recorder<'_> {
        Recorder {
            paths: self.paths,
            logger: self.logger,
            history: self.history,
            now: self.now,
            zone: self.zone.clone(),
        }
    }

    /// The id that names this job in comments: the nightly run's, else the
    /// own run's.
    #[must_use]
    pub fn comment_run_id(&self) -> String {
        self.nightly_run_id
            .clone()
            .unwrap_or_else(|| self.logger.run_id().as_str().to_owned())
    }
}

/// Why a run ended without success. `safe` says that nothing was changed or
/// everything was put back, so the run marker needs no recovery.
#[derive(Debug)]
pub struct RunFailure {
    pub error: Error,
    pub safe: bool,
}

impl RunFailure {
    /// The marker ending that matches this failure.
    #[must_use]
    pub fn ending(&self) -> Ending {
        Ending::Failure {
            safe: self.safe,
            exit_status: i32::from(self.error.exit_code()),
        }
    }
}
