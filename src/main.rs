//! Thin CLI entry point; behaviour belongs in the library crate.

use axiom::fsutil::OwnerCheck;
use axiom::paths::Paths;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = axiom::cli::run(
        &args,
        &Paths::system(),
        OwnerCheck::Root,
        &axiom::cli::Clock::system(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    );
    ExitCode::from(code)
}
