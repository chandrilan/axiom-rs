//! Backup runs: nightly backup, AIO backup, borg check.

use super::{
    Clock, Error, Locks, PRODUCTION_PATH, Paths, Result, Services, Timestamp, check_private_dirs,
    fsutil, has_tool, locked_run, with_env,
};
use crate::dryrun::Command as DryCommand;
use std::io::IsTerminal as _;

/// `axiom backup run`.
pub(in crate::cli) fn backup_run(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    use crate::backup::{Backup, Lists, Settings};
    use crate::lists::{self, List};
    use crate::state::RunState;
    crate::exec::require_tools(PRODUCTION_PATH, DryCommand::Backup.tools())?;
    let locks = Locks::open(paths.lock_dir())?;
    let proof = locks.maintenance()?.ok_or_else(|| {
        crate::notify::note_known_failure();
        Error::failure("Another AXIOM maintenance run is active; backup was not started.")
    })?;
    check_private_dirs(paths)?;
    lists::validate(paths, &services.logger, true, true)?;
    let settings = Settings::from_config(&services.config)?;
    let load = |list| lists::entries(paths, &services.logger, list, false);
    let targets = load(List::BackupTargets)?;
    let lists = Lists {
        targets,
        compose: load(List::ManagedCompose)?,
        services: lists::service_defs_of(paths)?,
    };
    let state = RunState::new(paths.run_marker());
    let outcome = with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        let mut backup = Backup::new(env, &settings, &lists, &state, &now, &sleep);
        if !settings.aio_own {
            return backup.run(&proof, &locks);
        }
        let none = crate::updates::Lists::default();
        let mut updates = crate::updates::Updates::new(
            env,
            &state,
            &locks,
            &none,
            &now,
            &sleep,
            &has_tool,
            &settings.hostname,
        );
        updates.around_own_backup(|| {
            let result = backup.run(&proof, &locks);
            (result, backup.aio_outcome().clone())
        })
    })?;
    match outcome {
        Ok(()) => Ok(()),
        Err(failure) => {
            let run_id = services.logger.run_id().as_str().to_owned();
            if let Err(error) = state.conclude(&run_id, Backup::ending(&failure)) {
                services.logger.warn(&format!(
                    "Cannot conclude the run marker: {}",
                    error.message()
                ));
            }
            Err(failure.error)
        }
    }
}

/// `axiom aio backup --own` (V-411): AXIOM's own backup of AIO alone.
pub(in crate::cli) fn aio_own_backup(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
) -> Result<()> {
    use crate::backup::{Backup, Lists, Settings};
    if !services.config.aio_enabled() {
        return Err(Error::config(crate::aio::SWITCHED_OFF));
    }
    crate::exec::require_tools(PRODUCTION_PATH, DryCommand::Backup.tools())?;
    if let Some(reason) = crate::repohold::reason(paths, &clock.zone) {
        return Err(Error::failure(format!("AIO backup postponed: {reason}.")));
    }
    check_private_dirs(paths)?;
    let mut settings = Settings::from_config(&services.config)?;
    // A trial writes no freshness marker while the switch is off.
    settings.aio_own = services.config.aio_own_backup();
    locked_run(
        services,
        paths,
        "Another AXIOM maintenance run is active; AIO backup was deferred.",
        |proof, locks, state| {
            let lists = Lists::default();
            with_env(services, paths, clock, |env| {
                let now = || Timestamp::now().as_second();
                let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
                let mut backup = Backup::new(env, &settings, &lists, state, &now, &sleep);
                backup.run_aio_only(proof, locks)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    )
}

/// `axiom aio backup`.
pub(in crate::cli) fn aio_backup(services: &Services, paths: &Paths, clock: &Clock) -> Result<()> {
    use crate::updates::Updates;
    if !services.config.aio_enabled() {
        return Err(Error::config(crate::aio::SWITCHED_OFF));
    }
    if services.config.aio_own_backup() {
        return Err(Error::config(
            "AXIOM backs up Nextcloud AIO itself (AIO_OWN_BACKUP): run 'sudo axiom backup run', or 'sudo axiom aio backup --own' for AIO alone.",
        ));
    }
    crate::exec::require_tools(PRODUCTION_PATH, DryCommand::AioBackup.tools())?;
    // V-150: a full repository check holds the AIO repository for hours.
    if let Some(reason) = crate::repohold::reason(paths, &clock.zone) {
        return Err(Error::failure(format!("AIO backup postponed: {reason}.")));
    }
    let hostname = services
        .config
        .text("HOSTNAME")
        .unwrap_or_default()
        .to_owned();
    locked_run(
        services,
        paths,
        "Another AXIOM maintenance run is active; AIO backup was deferred.",
        |proof, locks, state| {
            let lists = crate::updates::Lists::default();
            with_env(services, paths, clock, |env| {
                let now = || Timestamp::now().as_second();
                let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
                let mut updates = Updates::new(
                    env, state, locks, &lists, &now, &sleep, &has_tool, &hostname,
                );
                updates.aio_backup_run(proof)
            })
            .map_err(|error| crate::job::RunFailure { error, safe: true })?
        },
    )
}

/// `axiom restore list|files|get ...` (V-104).
pub(in crate::cli) fn restore(
    services: &Services,
    paths: &Paths,
    words: &[&str],
    out: &mut dyn std::io::Write,
) -> Result<()> {
    let request = crate::restore::parse(words)?;
    crate::exec::require_tools(PRODUCTION_PATH, &["borg"])?;
    let settings = crate::borgcheck::Settings::from_config(&services.config, paths)?;
    let locks = Locks::open(paths.lock_dir())?;
    crate::restore::run(
        services.runner.as_ref(),
        &settings,
        &locks,
        crate::restore::REPOSITORY,
        &request,
        out,
    )
}

/// `axiom restore nextcloud [ARCHIVE]` (V-411): AIO restores itself, started by
/// AXIOM, after a person typed `restore`.
pub(in crate::cli) fn restore_nextcloud(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    wanted: &str,
    input: &mut dyn std::io::BufRead,
    out: &mut dyn std::io::Write,
) -> Result<()> {
    use crate::aio::control::{Control, Held};
    use crate::lock::Mode;
    if !services.config.aio_enabled() {
        return Err(Error::config(crate::aio::SWITCHED_OFF));
    }
    crate::exec::require_tools(PRODUCTION_PATH, &["borg", "docker"])?;
    let settings = crate::borgcheck::Settings::from_config(&services.config, paths)?;
    let repository = settings
        .repository_for(crate::restore::REPOSITORY)
        .map(std::path::Path::new)
        .filter(|r| r.is_absolute() && r.ends_with("borg"))
        .and_then(std::path::Path::parent)
        .ok_or_else(|| {
            Error::config(
                "AIO restores only from a local repository in a folder named \"borg\" (BORG_REPO).",
            )
        })?;
    let locks = Locks::open(paths.lock_dir())?;
    let proof = locks.maintenance()?.filter(|_| !locks.is_held("nightly"));
    let proof = proof.ok_or_else(|| {
        Error::failure("Another AXIOM maintenance run is active; nothing was restored.")
    })?;
    let lock = locks
        .repository(crate::restore::REPOSITORY, Mode::Exclusive)?
        .ok_or_else(|| {
            Error::failure("The Borg repository is busy (a backup or check runs). Try again later.")
        })?;
    let archive = crate::restore::aio_archive(services.runner.as_ref(), &settings, wanted)?;
    let _ = writeln!(
        out,
        "Nextcloud's data, database and settings are replaced by the state of {archive}; what was written since is lost. On Btrfs the state of now is kept as a snapshot for at least 3 days.\nType 'restore' to go on:"
    );
    let _ = out.flush();
    let mut answer = String::new();
    if input.read_line(&mut answer).is_err() || answer.trim() != "restore" {
        return Err(Error::failure("Nothing was restored."));
    }
    check_private_dirs(paths)?;
    if let Ok(text) = crate::monitor::hold_for_switch(paths, &clock.zone, clock.now) {
        let _ = writeln!(out, "{text}");
    }
    let location = repository.display().to_string();
    let restored = with_env(services, paths, clock, |env| {
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        let now = || Timestamp::now().as_second();
        let control = Control::new(env, "", &sleep, &now);
        let held = Held::new(&proof, &lock).map_err(|e| e.message().to_owned())?;
        let restored = control.restore_from(
            held,
            &location,
            settings.passphrase_for(crate::restore::REPOSITORY),
            &archive,
        );
        crate::maintenance::end_run(env);
        restored
    })?;
    let text = restored.map_err(|reason| {
        Error::failure(format!(
            "{reason}\nNextcloud may be stopped or half restored. Run the command again, or restore in the AIO interface."
        ))
    })?;
    if let Some(release) = crate::monitor::release_switch(paths) {
        let _ = writeln!(out, "{release}");
    }
    let _ = writeln!(
        out,
        "{text}\nRestored from {archive}. Log in and check your files."
    );
    Ok(())
}

/// `axiom restore system ...` (V-398).
pub(in crate::cli) fn restore_system(words: &[&str], out: &mut dyn std::io::Write) -> Result<()> {
    let request = crate::systemdisk::restore::parse(words)?;
    crate::exec::require_tools(
        PRODUCTION_PATH,
        &crate::systemdisk::restore::tools(&request),
    )?;
    crate::systemdisk::restore::run(
        &crate::exec::SystemRunner::with_path(PRODUCTION_PATH),
        &request,
        std::env::var("BORG_PASSPHRASE").ok().as_deref(),
        &mut std::io::stdin().lock(),
        out,
    )
}

/// `axiom backup check [--full|--quick]`.
pub(in crate::cli) fn borg_check(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    depth: Option<crate::borgcheck::Depth>,
) -> Result<()> {
    check_private_dirs(paths)?;
    crate::exec::require_tools(PRODUCTION_PATH, &["borg", "mountpoint", "timeout"])?;
    let settings = crate::borgcheck::Settings::from_config(&services.config, paths)?;
    fsutil::create_private_dir(&paths.run_dir())?;
    let locks = Locks::open(paths.lock_dir())?;
    with_env(services, paths, clock, |env| {
        let now = || Timestamp::now().as_second();
        let sleep = |pause: std::time::Duration| std::thread::sleep(pause);
        let check = crate::borgcheck::BorgCheck::new(env, &settings, &locks, &sleep, &now);
        // V-488: a check started by hand by accident runs for hours.
        if std::io::stdin().is_terminal() && std::env::var_os("AXIOM_TICK_JOB").is_none() {
            eprintln!("{}", check.outlook(depth));
        }
        check.run_all(depth)
    })?
}
