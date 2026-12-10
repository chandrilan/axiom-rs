//! Thin CLI entry point; behaviour belongs in the library crate.

use std::process::ExitCode;

fn main() -> ExitCode {
    if let Some("--version" | "-V") = std::env::args().nth(1).as_deref() {
        println!("axiom {}", axiom::version());
        ExitCode::SUCCESS
    } else {
        eprintln!("axiom {}: skeleton, no commands yet", axiom::version());
        ExitCode::from(2)
    }
}
