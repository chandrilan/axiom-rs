//! Thin CLI entry point; behaviour belongs in the library crate.

use axiom::fsutil::OwnerCheck;
use axiom::paths::Paths;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Without handlers a signal would kill the program in the middle of a
    // run; with them the running tool is stopped first and the cleanup runs.
    let _ = axiom::signals::install();
    // Everything AXIOM creates is private by default.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let code = axiom::cli::run(
        &args,
        &Paths::system(),
        OwnerCheck::Root,
        &axiom::cli::Clock::system(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    );
    // A run that ended after a signal never reports success.
    let code = match axiom::signals::pending().and_then(|s| u8::try_from(128 + s).ok()) {
        Some(signaled) if code < 128 => signaled,
        _ => code,
    };
    ExitCode::from(code)
}
