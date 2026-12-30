//! Dry runs, self-update, own jobs, diagnose, notify test, list validation.

use super::{
    Clock, Config, Error, Locks, OwnerCheck, PRODUCTION_PATH, Paths, Redactor, Result, Services,
    SystemRunner, UreqHttp, Write, check_private_dirs, has_tool, logger, notifier, schedule,
    snapshot_command, status, with_env,
};

pub(in crate::cli) fn eprintln_line(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// `--dry-run` of the changing commands (V-015): reads the machine, changes
/// nothing. `Ok(true)`: the real run would start.
pub(in crate::cli) fn dry_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    command: crate::dryrun::Command,
    out: &mut dyn Write,
) -> Result<bool> {
    use crate::dryrun::{Command, Facts};
    use crate::lists::{self, List};
    use crate::monitor::checks::inspect_run_marker_at;
    let load = |list, check_paths| {
        Some(lists::entries_quiet(paths, list, check_paths).map_err(|e| e.message().to_owned()))
    };
    let aio = services.config.aio_enabled();
    if !aio
        && matches!(
            command,
            Command::AioBackup | Command::AppsUpdate { now: true }
        )
    {
        return Err(Error::config(crate::aio::SWITCHED_OFF));
    }
    let locks = Locks::open(paths.lock_dir())?;
    let mut facts = Facts::quiet();
    facts.aio_own = services.config.aio_own_backup();
    facts.aio = aio;
    facts.missing_tools = command
        .tools()
        .iter()
        .filter(|tool| !has_tool(tool))
        .map(|tool| (*tool).to_owned())
        .collect();
    facts.private_dirs = check_private_dirs(paths).map_err(|e| e.message().to_owned());
    // Lock probes: taken and released at once.
    facts.maintenance_free = locks.maintenance()?.is_some();
    facts.aio_borg_free = Some(
        locks
            .repository("aio-borg", crate::lock::Mode::Exclusive)?
            .is_some(),
    );
    facts.nightly_active = locks.is_held("nightly");
    if let Ok(settings) = crate::backup::Settings::from_config(&services.config) {
        facts.keep = (settings.keep_daily, settings.keep_monthly);
    }
    facts.mounts = paths
        .required_mounts()
        .iter()
        .map(|mount| mount.display().to_string())
        .collect();
    let marker = inspect_run_marker_at(paths);
    facts.marker = (marker.kind, marker.detail);
    match command {
        Command::Backup => {
            facts.targets = load(List::BackupTargets, true);
            facts.compose = load(List::ManagedCompose, true);
            facts.services = lists::service_defs_of(paths).unwrap_or_default();
            facts.settings = crate::backup::Settings::from_config(&services.config)
                .map(|_| ())
                .map_err(|e| e.message().to_owned());
            facts.snapshots = snapshot_plan(services, paths, clock, &facts)?;
        }
        Command::UpdatesRun { .. } => {
            facts.compose = load(List::ManagedCompose, true);
            facts.healthchecks = load(List::HealthcheckUrls, false);
        }
        Command::RebootRun { .. } => facts.compose = load(List::ManagedCompose, true),
        Command::BootRecover => facts.compose = load(List::ManagedCompose, false),
        Command::AppsUpdate { .. } => {
            let (set, _) =
                crate::apps::weekday(services.config.integer("NEXTCLOUD_APP_UPDATE_WEEKDAY"));
            let today = clock
                .zone
                .to_datetime(jiff::Timestamp::from_second(clock.now).unwrap_or_default())
                .weekday()
                .to_monday_one_offset();
            facts.weekday = Some((set, u8::try_from(today).unwrap_or(0)));
        }
        Command::AioBackup => {}
        Command::Nightly => {
            facts.targets = load(List::BackupTargets, true);
            facts.compose = load(List::ManagedCompose, true);
            facts.services = lists::service_defs_of(paths).unwrap_or_default();
            facts.healthchecks = load(List::HealthcheckUrls, false);
            facts.settings = crate::backup::Settings::from_config(&services.config)
                .map(|_| ())
                .map_err(|e| e.message().to_owned());
            facts.skip = crate::nightly::skipped_steps(services.config.text("NIGHTLY_SKIP"));
            facts.snapshot_root =
                Some(crate::btrfs::root_layout(services.runner.as_ref()).is_some());
            let (set, _) =
                crate::apps::weekday(services.config.integer("NEXTCLOUD_APP_UPDATE_WEEKDAY"));
            let today = clock
                .zone
                .to_datetime(jiff::Timestamp::from_second(clock.now).unwrap_or_default())
                .weekday()
                .to_monday_one_offset();
            facts.weekday = Some((set, u8::try_from(today).unwrap_or(0)));
        }
    }
    Ok(crate::dryrun::build(command, &facts).print(out))
}

/// What the backup would do with snapshots; `None` without usable lists
/// or settings (the checks above say why).
fn snapshot_plan(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    facts: &crate::dryrun::Facts,
) -> Result<Option<crate::backup::SnapshotPlan>> {
    let (Some(Ok(targets)), Some(Ok(compose))) = (&facts.targets, &facts.compose) else {
        return Ok(None);
    };
    let lists = crate::backup::Lists {
        targets: targets.clone(),
        compose: compose.clone(),
        services: facts.services.clone(),
    };
    with_env(services, paths, clock, |env| {
        Some(crate::backup::snapshot_plan(env, &lists))
    })
}

/// `axiom self-update [--check|--build|--rollback]` (V-018, V-030). The
/// configuration is optional: a fresh machine installs the binary first.
pub(in crate::cli) fn self_update(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    mode: crate::selfupdate::Mode,
    out: &mut dyn Write,
) -> Result<()> {
    use crate::selfupdate::{GithubFetch, Mode, SelfUpdate, Version};
    let redactor = Redactor::new();
    let config = Config::load(paths, owner, &redactor).ok();
    let logger = logger(paths, redactor, debug, clock);
    let locks = Locks::open(paths.lock_dir())?;
    let held = if mode == Mode::Check {
        None
    } else {
        if locks.is_held("nightly") {
            return Err(Error::failure(
                "A nightly run is active; the binary is not replaced during the night.",
            ));
        }
        Some(locks.maintenance()?.ok_or_else(|| {
            Error::failure("Another AXIOM maintenance run is active; the binary was not replaced.")
        })?)
    };
    let text = |key: &str| {
        config
            .as_ref()
            .and_then(|c| c.text(key))
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let runner = SystemRunner::with_path(PRODUCTION_PATH);
    let token = text("GITHUB_TOKEN").or_else(|| {
        crate::selfupdate::gh_token(&runner, std::env::var("SUDO_USER").ok().as_deref())
    });
    let fetch = GithubFetch::new(token);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let update = SelfUpdate {
        paths,
        runner: &runner,
        logger: &logger,
        fetch: &fetch,
        current: Version::parse(crate::version())
            .ok_or_else(|| Error::failure("The own version is not a release version."))?,
        exe: std::env::current_exe()
            .map_err(|e| Error::failure(format!("Cannot find the running file: {e}.")))?,
        arch: std::env::consts::ARCH.to_owned(),
        build_user: text("SELF_UPDATE_BUILD_USER"),
        source_repo: text("SELF_UPDATE_REPO").map(std::path::PathBuf::from),
        release_key: crate::selfupdate::release_key(),
        unique: format!("{}-{nanos}", std::process::id()),
        alert: &|subject, text| alert(paths, owner, debug, clock, subject, text),
        replaced_binary: std::cell::Cell::new(false),
    };
    update.run(mode, out)?;
    drop(held);
    update.set_up(out)
}

/// An alert by the usual channels; without a usable configuration the
/// terminal has to do.
fn alert(paths: &Paths, owner: OwnerCheck, debug: bool, clock: &Clock, subject: &str, text: &str) {
    use crate::notify::{Level, Why};
    let Ok(services) = super::services(paths, owner, debug, clock) else {
        return;
    };
    let http = crate::notify::UreqHttp::new();
    let facts = crate::record::Facts::from_env(paths);
    if let Ok(notifier) = super::notifier(&services, paths, &http, &facts) {
        notifier.notify(
            Level::Alert(Why::ActionNeeded("sudo axiom check")),
            subject,
            text,
            None,
        );
    }
}

/// `axiom script NAME`: one own script (V-268), started by the tick.
pub(in crate::cli) fn script_run(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    owner: OwnerCheck,
    name: &str,
) -> Result<bool> {
    let job = crate::scripts::load(paths)?
        .jobs
        .into_iter()
        .find(|job| job.name == name)
        .ok_or_else(|| {
            Error::usage(format!(
                "No usable script named '{name}'; see 'axiom schedule'."
            ))
        })?;
    let locks = Locks::open(paths.lock_dir())?;
    check_private_dirs(paths)?;
    let tick = crate::scripts::Tick {
        job: std::env::var("AXIOM_TICK_JOB")
            .ok()
            .filter(|j| !j.is_empty()),
        new_slot: std::env::var("AXIOM_TICK_NEW_SLOT").is_ok_and(|v| v == "1"),
    };
    with_env(services, paths, clock, |env| {
        crate::scripts::run(env, &locks, &job, &tick, owner)
    })?
}

/// Text from a script may come from anywhere (a sign-up form): no control or
/// format characters but line breaks, and no more than `limit` characters.
fn plain_text(text: &str, limit: usize) -> String {
    text.chars()
        .map(|c| match c {
            '\n' => c,
            '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            _ if c.is_control() => ' ',
            _ => c,
        })
        .take(limit)
        .collect()
}

/// `axiom notify send info|both|alert SUBJECT [TEXT]`: how own scripts
/// report; secrets are redacted like everywhere.
pub(in crate::cli) fn notify_send(
    services: &Services,
    paths: &Paths,
    clock: &Clock,
    level: &str,
    subject: &str,
    text: &str,
) -> Result<()> {
    use crate::notify::{Channel, Level, Why};
    let subject = plain_text(subject, 200).replace('\n', " ");
    let text = plain_text(text, 4000);
    let channel = with_env(services, paths, clock, |env| match level {
        "both" => env.notify.notify_both(&subject, &text),
        "alert" => env.notify.notify(
            Level::Alert(Why::ActionNeeded("axiom schedule")),
            &subject,
            &text,
            None,
        ),
        _ => env.notify.notify(Level::Info, &subject, &text, None),
    })?;
    if channel == Channel::None {
        return Err(Error::failure("The message could not be delivered."));
    }
    Ok(())
}

/// The names of this machine, to be blanked out.
fn own_names(runner: &dyn crate::exec::Runner) -> Vec<String> {
    [&["hostname"][..], &["hostname", "-f"]]
        .into_iter()
        .filter_map(|args| {
            let output = runner
                .run(&crate::exec::Command::new(
                    "hostname",
                    &args[1..],
                    std::time::Duration::from_secs(5),
                ))
                .ok()?;
            output
                .success()
                .then(|| output.combined().trim().to_owned())
        })
        .collect()
}

/// `axiom diagnose [--print]`: the redacted export (see `crate::diagnose`).
pub(in crate::cli) fn diagnose(
    services: &Services,
    paths: &Paths,
    owner: OwnerCheck,
    clock: &Clock,
    print: bool,
    out: &mut dyn Write,
) -> Result<()> {
    use crate::diagnose::{self as dg, Section};
    let runner = services.runner.as_ref();
    let text_of = |run: &mut dyn FnMut(&mut Vec<u8>)| {
        let mut buffer = Vec::new();
        run(&mut buffer);
        String::from_utf8_lossy(&buffer).into_owned()
    };
    let status = text_of(&mut |buffer| {
        let _ = status(services, paths, owner, clock, buffer);
    });
    let schedule_text = text_of(&mut |buffer| {
        let _ = schedule(
            paths,
            owner,
            false,
            clock,
            &[],
            crate::ui::Style::PLAIN,
            buffer,
        );
    });
    let snapshot_text = text_of(&mut |buffer| {
        let _ = snapshot_command(services, paths, clock, &["list"], buffer);
    });
    let own_names = own_names(runner);
    let known = dg::known_values(&services.config, &own_names);
    let has_docker = has_tool("docker");
    let redactor = services.logger.redactor();
    let sections = vec![
        Section {
            title: "Overview",
            limit: 2000,
            text: dg::overview_section(runner, paths, clock.now, env!("CARGO_PKG_VERSION")),
        },
        Section {
            title: "Configuration keys",
            limit: 3500,
            text: dg::config_section(&services.config),
        },
        Section {
            title: "Status",
            limit: 9000,
            text: status,
        },
        Section {
            title: "Schedule and snapshots",
            limit: 3000,
            text: format!("{schedule_text}\n{snapshot_text}"),
        },
        Section {
            title: "Incidents",
            limit: 5000,
            text: dg::incidents_section(paths, &|text| dg::redact(text, redactor, &known)),
        },
        Section {
            title: "System",
            limit: 5500,
            text: dg::system_section(runner, paths),
        },
        Section {
            title: "Btrfs use",
            limit: 2500,
            text: crate::btrfsuse::report(
                runner,
                &paths.run_dir(),
                services
                    .config
                    .text("BTRFS_MOUNTS")
                    .filter(|v| !v.is_empty()),
            ),
        },
        Section {
            title: "Docker",
            limit: 3500,
            text: dg::docker_section(runner, has_docker),
        },
        Section {
            title: "Log excerpt",
            limit: 9000,
            text: dg::log_section(paths),
        },
    ];
    let body = dg::assemble(&sections, services.logger.redactor(), &known);
    if print {
        writeln!(out, "{body}")
            .map_err(|e| Error::failure(format!("Cannot write the output: {e}.")))?;
        return Ok(());
    }
    let (file, size) = dg::store(paths, &services.logger, clock.now, &body)?;
    writeln!(
        out,
        "Diagnostic export written: {} ({size} bytes)",
        file.display()
    )
    .map_err(|e| Error::failure(format!("Cannot write the output: {e}.")))?;
    Ok(())
}

/// `axiom notify test [info|alert] [TEXT]`: a test message through the
/// real channels. Only the first one that is set up counts as success.
pub(in crate::cli) fn notify_test(
    services: &Services,
    paths: &Paths,
    level: crate::notify::Level,
    text: &str,
) -> Result<()> {
    use crate::notify::Channel;
    // Matrix goes out through the built-in HTTP client; `mail` is needed only
    // where an address is configured (a storage-node has none).
    if services
        .config
        .text("EMAIL_ADDRESS")
        .is_some_and(|address| !address.is_empty())
    {
        crate::exec::require_tools(PRODUCTION_PATH, &["mail"])?;
    }
    let http = UreqHttp::new();
    let notifier = notifier(services, paths, &http, &crate::record::Facts::none())?;
    let channel = notifier.notify(level, "AXIOM test message", text, None);
    let first = notifier.first_channel();
    match channel {
        channel if channel == first => {
            services
                .logger
                .info(&format!("Test message delivered via {}.", first.title()));
            Ok(())
        }
        Channel::Push if first == Channel::Mail => Err(Error::failure(
            "E-mail delivery failed; the test message went out by push instead.",
        )),
        Channel::Mail => Err(Error::failure(
            "Matrix delivery failed; the test message was sent by e-mail instead.",
        )),
        Channel::Push => Err(Error::failure(
            "Matrix and e-mail delivery failed; the test message went out by push instead.",
        )),
        _ => Err(Error::failure("The test message could not be delivered.")),
    }
}

/// The lists part of `axiom check --config`.
pub(in crate::cli) fn lists_validate(
    services: &Services,
    paths: &Paths,
    owner: OwnerCheck,
    syntax_only: bool,
) -> Result<()> {
    if !syntax_only {
        crate::cli::require_root(owner)?;
    }
    crate::lists::validate(paths, &services.logger, !syntax_only, !syntax_only)
}
