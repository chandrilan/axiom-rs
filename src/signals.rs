//! Termination signals: HUP, INT and TERM are noted, never acted on inside
//! the handler. Running programs are stopped by the process runner, which
//! asks [`pending`] while it waits (B-051: a signal must reach the tool
//! first, and only then does the cleanup start).

use std::cell::Cell;
use std::sync::atomic::{AtomicI32, Ordering};

static PENDING: AtomicI32 = AtomicI32::new(0);
thread_local! {
    /// Open cleanup sections of this thread (programs run on the caller's thread).
    static CLEANUP: Cell<usize> = const { Cell::new(0) };
}

/// While a guard lives, the process runner starts and finishes its programs
/// even after a signal: restoring services, unmounting and sending the
/// message about the interruption must not be refused (B-051).
#[derive(Debug)]
pub struct CleanupGuard(());

impl CleanupGuard {
    /// Starts a cleanup section; it ends when the guard is dropped.
    #[must_use]
    pub fn begin() -> Self {
        CLEANUP.with(|depth| depth.set(depth.get() + 1));
        Self(())
    }
}

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        CLEANUP.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Whether a cleanup section is open on this thread.
#[must_use]
pub fn cleaning_up() -> bool {
    CLEANUP.with(Cell::get) > 0
}

/// Starts listening to HUP, INT and TERM. Calling it again has no effect.
///
/// # Errors
/// The signal handlers could not be installed.
pub fn install() -> std::io::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    static STARTED: std::sync::Once = std::sync::Once::new();
    let mut result = Ok(());
    STARTED.call_once(|| {
        result =
            signal_hook::iterator::Signals::new([SIGHUP, SIGINT, SIGTERM]).map(|mut signals| {
                std::thread::spawn(move || {
                    for signal in signals.forever() {
                        // The first signal counts; later ones do not hurry the shutdown.
                        let _ =
                            PENDING.compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst);
                    }
                });
            });
    });
    result
}

#[cfg(test)]
thread_local! {
    /// A stop request that exists for this test thread only.
    static PRETEND: Cell<i32> = const { Cell::new(0) };
}

/// Tests: makes a stop request by `signal` pending on this thread until the
/// guard is dropped (the real flag is process-wide and would reach other tests).
#[cfg(test)]
#[must_use]
pub fn pretend_stop(signal: i32) -> impl Drop {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            PRETEND.with(|p| p.set(0));
        }
    }
    PRETEND.with(|p| p.set(signal));
    Reset
}

/// The signal that asked the process to stop, if any.
#[must_use]
pub fn pending() -> Option<i32> {
    #[cfg(test)]
    if let pretended @ 1.. = PRETEND.with(Cell::get) {
        return Some(pretended);
    }
    match PENDING.load(Ordering::SeqCst) {
        0 => None,
        signal => Some(signal),
    }
}

/// The signal that asked the process to stop, unless a cleanup section is
/// open: whatever fails while this is `Some` is a consequence of the stop
/// (V-158), not a fault to report.
#[must_use]
pub fn stopping() -> Option<i32> {
    if cleaning_up() { None } else { pending() }
}

/// The name of a handled signal (`SIGTERM`).
#[must_use]
pub fn name(signal: i32) -> String {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    match signal {
        SIGHUP => "SIGHUP".to_owned(),
        SIGINT => "SIGINT".to_owned(),
        SIGTERM => "SIGTERM".to_owned(),
        other => format!("signal {other}"),
    }
}
