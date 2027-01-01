//! Setup, config sync, installation check.

use super::{
    Clock, Error, OwnerCheck, PRODUCTION_PATH, Paths, Result, Services, SystemRunner, Write,
    bootstrap,
};

/// `axiom setup [--role ROLE]… [--enable-timers]`.
pub(in crate::cli) fn setup(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
    enable_timers: bool,
    role: Option<crate::roles::Roles>,
) -> Result<()> {
    crate::cli::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    // V-100: a person at a terminal who gave no role is asked for it.
    let role = role.or_else(|| {
        crate::roles::Roles::read(paths)
            .is_empty()
            .then(ask_role)
            .flatten()
    });
    let changed = crate::setup::setup(paths, &logger, &locks, owner, role)?;
    let roles = crate::roles::Roles::read(paths);
    let runner = SystemRunner::with_path(PRODUCTION_PATH);
    let superblocks = crate::setup::write_superblock_rule(paths, &logger)?;
    if crate::setup::write_usb_rules(paths, &runner, &logger)? {
        take_up_usb_rule(&logger);
    } else if superblocks {
        // Only for the disks, not for the initramfs.
        let args = ["control", "--reload"];
        let command =
            crate::exec::Command::new("udevadm", &args, std::time::Duration::from_mins(1));
        if !crate::exec::Runner::run(&runner, &command).is_ok_and(|out| out.success()) {
            logger.warn("\"udevadm control --reload\" failed; run it by hand.");
        }
    }
    if crate::cli::completion::install(paths)? {
        logger.info("Tab completion written; a new shell knows it.");
    }
    if enable_timers {
        crate::exec::require_tools(PRODUCTION_PATH, &["systemctl"])?;
        let runner = SystemRunner::with_path(PRODUCTION_PATH);
        crate::units::enable(paths, &runner, &logger, roles, crate::web::enabled(paths))?;
    } else {
        if changed {
            crate::units::take_up(&runner, &logger, crate::web::enabled(paths));
        }
        crate::units::enable_added(&runner, &logger, crate::web::enabled(paths));
    }
    Ok(())
}

/// The rule counts from the next event and, for the boot, from the initramfs.
fn take_up_usb_rule(logger: &crate::log::Logger) {
    let runner = SystemRunner::with_path(PRODUCTION_PATH);
    for (program, args) in [
        ("udevadm", &["control", "--reload"][..]),
        ("update-initramfs", &["-u"]),
    ] {
        let command = crate::exec::Command::new(program, args, std::time::Duration::from_mins(10));
        if !crate::exec::Runner::run(&runner, &command).is_ok_and(|out| out.success()) {
            logger.warn(&format!(
                "\"{program} {}\" failed; run it by hand.",
                args.join(" ")
            ));
        }
    }
}

/// Asks at a terminal what this machine is; `None` without a terminal or
/// with an answer that is none of the three.
fn ask_role() -> Option<crate::roles::Roles> {
    use crate::roles::{Role, Roles};
    use std::io::{BufRead, IsTerminal, Write as _};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return None;
    }
    let mut out = std::io::stderr();
    write!(
        out,
        "What is this machine?\n  1  service-node (runs the services, makes the backup)\n  2  storage-node (keeps the second copy)\n  3  both\nChoose [1/2/3]: "
    )
    .and_then(|()| out.flush())
    .ok()?;
    let mut answer = String::new();
    stdin.lock().read_line(&mut answer).ok()?;
    match answer.trim() {
        "1" | "service-node" => Some(Roles::of(&[Role::Service])),
        "2" | "storage-node" => Some(Roles::of(&[Role::Storage])),
        "3" | "both" => Some(Roles::ALL),
        _ => None,
    }
}

/// `axiom config sync`.
pub(in crate::cli) fn config_sync(
    paths: &Paths,
    owner: OwnerCheck,
    debug: bool,
    clock: &Clock,
) -> Result<()> {
    crate::cli::require_root(owner)?;
    let (logger, locks) = bootstrap(paths, debug, clock)?;
    crate::setup::config_sync(paths, &logger, &locks, owner)
}

/// `axiom check`: prints every problem; failure if there is an error.
pub(in crate::cli) fn check(services: &Services, paths: &Paths, out: &mut dyn Write) -> Result<()> {
    let missing = |tool: &str| crate::exec::require_tools(PRODUCTION_PATH, &[tool]).is_err();
    let report = crate::setup::check(paths, &services.config, &missing);
    for warning in &report.warnings {
        services.logger.warn(warning);
    }
    for warning in crate::btrfs::root_name_warnings(services.runner.as_ref()) {
        services.logger.warn(&warning);
    }
    let chosen = services
        .config
        .text("BTRFS_MOUNTS")
        .filter(|v| !v.is_empty());
    for warning in crate::btrfs::metadata_warnings(services.runner.as_ref(), paths, chosen) {
        services.logger.warn(&warning);
    }
    for warning in crate::btrfs::smartd_warnings(services.runner.as_ref(), paths, chosen) {
        services.logger.warn(&warning);
    }
    if services.config.roles().has(crate::roles::Role::Service)
        && crate::exec::require_tools(PRODUCTION_PATH, &["docker"]).is_ok()
        && let Ok(compose) =
            crate::lists::entries_quiet(paths, crate::lists::List::ManagedCompose, false)
    {
        for warning in crate::rejoin::unlisted_warnings(services.runner.as_ref(), chosen, &compose)
        {
            services.logger.warn(&warning);
        }
    }
    if crate::exec::require_tools(PRODUCTION_PATH, &["systemctl"]).is_ok() {
        let runner = SystemRunner::with_path(PRODUCTION_PATH);
        for warning in crate::units::timer_warnings(
            &runner,
            services.config.roles(),
            crate::web::enabled(paths),
        ) {
            services.logger.warn(&warning);
        }
        if let Some(warning) = crate::units::cockpit_warning(paths, crate::web::enabled(paths)) {
            services.logger.warn(&warning);
        }
        if let Some(warning) = crate::units::second_updater(&runner, paths) {
            services.logger.warn(&warning);
        }
    }
    if services.config.roles().has(crate::roles::Role::Service)
        && crate::exec::require_tools(PRODUCTION_PATH, &["docker"]).is_ok()
    {
        let runner = SystemRunner::with_path(PRODUCTION_PATH);
        if let Some(warning) = crate::aio::switch_warning(&runner, services.config.aio_enabled()) {
            services.logger.warn(&warning);
        }
        let settings = crate::backup::Settings::from_config(&services.config);
        if let Ok(settings) = settings {
            let need = settings.keep_monthly.max(1) * 31;
            let need = need.max(settings.keep_daily);
            if services.config.aio_enabled()
                && let Some(warning) = crate::aio::retention_warning(&runner, need)
            {
                services.logger.warn(&warning);
            }
        }
    }
    for name in crate::setup::unknown_multipath_names(paths, services.runner.as_ref()) {
        services.logger.warn(&format!("/etc/multipath.conf names the disk \"{name}\", but no connected disk has that name: it gets no mapping. Read the names once the udev rule is there (\"USB disks of a Btrfs mirror\" in docs/operations.md)."));
    }
    if crate::setup::superblock_rule_missing(paths) {
        services.logger.warn("The udev rule that compares the disks of a Btrfs mirror before its mount is missing: \"sudo axiom setup\" writes it.");
    }
    if crate::setup::stays_after_panic(paths) {
        services.logger.warn("The kernel command line has no \"panic=\": after a kernel panic the machine stands until it is switched off and on (\"Common problems\" in docs/operations.md).");
    }
    if crate::setup::usb_rule_missing(paths) {
        services.logger.warn("/etc/multipath.conf allows USB disks, but the udev rule for them is missing: a boot can mount the raw disks instead of the mappings. \"sudo axiom setup\" writes it.");
    }
    if services.config.roles().has(crate::roles::Role::Service)
        && let Some(warning) = crate::setup::recovery_kit_warning(
            services.config.text("RECOVERY_KIT_CHECKED"),
            jiff::Timestamp::now()
                .to_zoned_datetime(jiff::tz::TimeZone::UTC)
                .date(),
        )
    {
        services.logger.warn(&warning);
    }
    // V-091: `check` is the one place for the state of the installation, the
    // lists and the version files included.
    let lists = check_lists(paths, &services.logger, services.config.roles());
    let mut errors = report.errors.clone();
    if let Err(error) = lists {
        errors.push(error.message().to_owned());
    }
    for error in &errors {
        services.logger.error(error);
    }
    if errors.is_empty() {
        writeln!(out, "All checks passed.")
            .map_err(|e| Error::failure(format!("Cannot write the output: {e}.")))?;
        Ok(())
    } else {
        Err(Error::config(format!("{} check(s) failed.", errors.len())))
    }
}

/// The lists describe services and their backup: a machine that only stores
/// the second copy has none, and that is no error.
fn check_lists(
    paths: &Paths,
    logger: &crate::log::Logger,
    roles: crate::roles::Roles,
) -> Result<()> {
    if roles.has(crate::roles::Role::Service) {
        crate::lists::validate(paths, logger, true, true)
    } else {
        Ok(())
    }
}

/// `axiom monitor log-sample`: the grouped error and warning lines of the
/// watched logs (see `monitor::checks::logs`).
pub(in crate::cli) fn log_sample(paths: &Paths, since: &str) -> String {
    use crate::monitor::checks::logs;
    let list = crate::monitor::MonitorList::from_config(&crate::lists::config_file(paths));
    let containers: Vec<String> = if list.log_containers.is_empty() {
        logs::DEFAULT_CONTAINERS.map(str::to_owned).to_vec()
    } else {
        list.log_containers
    };
    let runner = SystemRunner::with_path(PRODUCTION_PATH);
    logs::sample(&runner, &containers, since)
}

#[cfg(test)]
mod tests {
    use super::check_lists;
    use crate::roles::{Role, Roles};
    use crate::testing::Bench;

    #[test]
    fn the_things_for_a_total_loss_are_confirmed_once_a_year() {
        let today = jiff::civil::date(2026, 12, 22);
        let says = |text| crate::setup::recovery_kit_warning(text, today);
        assert!(says(None).unwrap().contains("Nobody has confirmed"));
        assert!(says(Some("soon")).unwrap().contains("no date"));
        assert!(says(Some("2027-01-01")).unwrap().contains("future"));
        assert!(says(Some("2025-12-01")).unwrap().contains("2025-12-01"));
        assert_eq!(says(Some("2025-12-22")), None);
        assert_eq!(says(Some("2026-12-22")), None);
    }

    #[test]
    fn a_storage_node_needs_no_lists() {
        let b = Bench::new();
        let check = |roles: Roles| check_lists(&b.paths, &b.logger, roles);
        assert!(check(Roles::of(&[Role::Storage])).is_ok());
        assert!(check(Roles::of(&[Role::Service])).is_err());
        assert!(check(Roles::ALL).is_err());
    }
}
