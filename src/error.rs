//! Error type shared by all modules, mapped to the documented exit codes.

use std::fmt;

/// Exit status of the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitStatus {
    /// The operation failed (exit 1).
    Failure = 1,
    /// Wrong usage or missing root rights (exit 2).
    Usage = 2,
    /// Configuration, lists, installation or prerequisites unusable (exit 3).
    Config = 3,
    /// Another run holds the lock; nothing was done and nothing is wrong
    /// (exit 75, `EX_TEMPFAIL`, V-310).
    Busy = 75,
}

/// [`ExitStatus::Busy`] as the exit code of the process.
pub const BUSY: u8 = ExitStatus::Busy as u8;

/// An error with a human-readable message and the exit status it maps to.
#[derive(Debug)]
pub struct Error {
    status: ExitStatus,
    message: String,
    /// The signal that stopped the program, if it did.
    signal: Option<i32>,
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// Creates an error with an explicit exit status.
    #[must_use]
    pub fn new(status: ExitStatus, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            signal: None,
        }
    }

    /// The program was asked to stop by a signal (exit `128 + signal`).
    #[must_use]
    pub fn interrupted(signal: i32) -> Self {
        Self {
            status: ExitStatus::Failure,
            message: format!(
                "Received {}; stopped after the running tool ended.",
                crate::signals::name(signal)
            ),
            signal: Some(signal),
        }
    }

    /// The signal that stopped the program.
    #[must_use]
    pub fn signal(&self) -> Option<i32> {
        self.signal
    }

    /// The operation failed (exit 1).
    #[must_use]
    pub fn failure(message: impl Into<String>) -> Self {
        Self::new(ExitStatus::Failure, message)
    }

    /// Wrong usage (exit 2).
    #[must_use]
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ExitStatus::Usage, message)
    }

    /// Unusable configuration or prerequisites (exit 3).
    #[must_use]
    pub fn config(message: impl Into<String>) -> Self {
        Self::new(ExitStatus::Config, message)
    }

    /// Another run is active; this start does nothing (exit 75).
    #[must_use]
    pub fn busy(message: impl Into<String>) -> Self {
        Self::new(ExitStatus::Busy, message)
    }

    /// The exit status this error maps to.
    #[must_use]
    pub fn status(&self) -> ExitStatus {
        self.status
    }

    /// The process exit code.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self.signal.and_then(|s| u8::try_from(128 + s).ok()) {
            Some(code) => code,
            None => self.status as u8,
        }
    }

    /// The message without any prefix.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Adds context in front of the message, keeping the exit status.
    #[must_use]
    pub fn context(self, context: impl fmt::Display) -> Self {
        Self {
            status: self.status,
            message: format!("{context}: {}", self.message),
            signal: self.signal,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::failure(err.to_string())
    }
}

/// `text` as a sentence: a full stop is added unless it ends in one
/// already (V-010: no doubled full stops).
#[must_use]
pub fn sentence(text: &str) -> String {
    if text.ends_with('.') {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_stop_is_added_only_once() {
        assert_eq!(sentence("It failed"), "It failed.");
        assert_eq!(sentence("It failed."), "It failed.");
    }

    #[test]
    fn exit_codes_match_the_documented_values() {
        assert_eq!(Error::failure("x").exit_code(), 1);
        assert_eq!(Error::usage("x").exit_code(), 2);
        assert_eq!(Error::config("x").exit_code(), 3);
        assert_eq!(Error::busy("x").exit_code(), 75);
    }

    #[test]
    fn context_keeps_the_status() {
        let err = Error::config("bad").context("file");
        assert_eq!(err.to_string(), "file: bad");
        assert_eq!(err.status(), ExitStatus::Config);
    }
}
