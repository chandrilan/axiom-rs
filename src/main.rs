//! Thin CLI entry point; behaviour belongs in the library crate.

use axiom::fsutil::OwnerCheck;
use axiom::paths::Paths;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // On a terminal `--version` shows a small rusty crab; anywhere else (pipes,
    // scripts, the self-test of `self-update`) it stays one plain line.
    let mut stdout = std::io::stdout();
    if axiom::banner::requested(&args) && stdout.is_terminal() {
        let color = axiom::banner::use_color(
            std::env::var_os("NO_COLOR").is_some(),
            std::env::var("TERM").ok().as_deref(),
        );
        let style = axiom::ui::Style::detect(
            true,
            std::env::var_os("NO_COLOR").is_some(),
            std::env::var("TERM").ok().as_deref(),
        );
        let days = jiff::Timestamp::now().as_second().div_euclid(86_400);
        let taglines = axiom::egg::tagline(style, days);
        let _ =
            stdout.write_all(axiom::banner::render(axiom::version(), color, taglines).as_bytes());
        return ExitCode::SUCCESS;
    }
    // Without handlers a signal would kill the program in the middle of a
    // run; with them the running tool is stopped first and the cleanup runs.
    // Without them the run could be cut off in the middle of a change, so
    // a failed installation stops before anything starts.
    if let Err(err) = axiom::signals::install() {
        eprintln!("axiom: cannot install the signal handlers: {err}");
        return ExitCode::FAILURE;
    }
    axiom::exec::leave_a_deleted_folder();
    // Everything AXIOM creates is private by default.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let paths = Paths::system().with_configured_mounts();
    // The first thing a job of the tick does: say that it runs (V-548).
    if let Ok(job) = std::env::var(axiom::tick::unanswered::JOB_VAR) {
        axiom::tick::unanswered::answered(&paths, &job);
    }
    axiom::output::begin(&args, &paths);
    let code = axiom::cli::run(
        &args,
        &paths,
        OwnerCheck::Root,
        &axiom::cli::Clock::system(),
        &mut axiom::ui::Decorate::new(stdout, axiom::ui::Style::stdout()),
        &mut std::io::stderr(),
    );
    // A run that ended after a signal never reports success.
    let code = match axiom::signals::pending().and_then(|s| u8::try_from(128 + s).ok()) {
        Some(signaled) if code < 128 => signaled,
        _ => code,
    };
    axiom::web::used::report(&paths, &args);
    axiom::output::end(code);
    ExitCode::from(code)
}
