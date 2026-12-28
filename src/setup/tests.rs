use super::*;
use crate::testing::{Bench, chatty_logger};

fn service_config() -> Config {
    Config::with_values(vec![(
        "ROLES",
        crate::config::Value::List(vec!["service-node".to_owned()]),
    )])
}

fn read(b: &Bench, name: &str) -> String {
    fs::read_to_string(b.paths.config_dir().join(name)).unwrap()
}

#[test]
fn a_new_file_gets_every_setting_of_its_kind() {
    let (text, added) = synced(Kind::Local, None).unwrap();
    assert!(text.starts_with("# AXIOM configuration."));
    assert!(text.contains("CONFIG_VERSION = 1\n"));
    assert!(text.contains("HOSTNAME = \"\"\n"));
    assert!(text.contains("# [[compose]]"));
    assert!(!text.contains("BORG_PASSPHRASE"));
    assert!(added.contains(&"HOSTNAME".to_owned()));
    assert!(text.parse::<toml::Table>().is_ok());
    let (secrets, _) = synced(Kind::Secret, None).unwrap();
    assert!(secrets.contains("BORG_PASSPHRASE = \"\"\n") && !secrets.contains("HOSTNAME"));
}

#[test]
fn existing_content_is_kept_and_new_keys_stay_above_the_first_table() {
    let old = "# mine\nHOSTNAME = \"srv.example.org\"   # keep\nUNKNOWN_KEY = 1\n\n[backup]\ntargets = [\"/a\"]\n";
    let (text, added) = synced(Kind::Local, Some(old)).unwrap();
    assert!(text.starts_with("# mine\nHOSTNAME = \"srv.example.org\"   # keep\nUNKNOWN_KEY = 1\n"));
    assert!(text.ends_with("[backup]\ntargets = [\"/a\"]\n"));
    assert!(!added.contains(&"HOSTNAME".to_owned()));
    let table: toml::Table = text.parse().unwrap();
    assert!(table.contains_key("EMAIL_ADDRESS"));
    assert_eq!(table["backup"]["targets"].as_array().unwrap().len(), 1);
    assert!(
        !table["backup"]
            .as_table()
            .unwrap()
            .contains_key("EMAIL_ADDRESS")
    );
}

#[test]
fn a_complete_file_is_returned_unchanged() {
    let (full, _) = synced(Kind::Secret, None).unwrap();
    let (again, added) = synced(Kind::Secret, Some(&full)).unwrap();
    assert_eq!((again, added.len()), (full, 0));
}

#[test]
fn a_file_without_a_final_newline_gets_new_keys_on_their_own_line() {
    let (text, _) = synced(Kind::Secret, Some("MATRIX_TOKEN = \"abcdefgh\"")).unwrap();
    assert!(text.starts_with("MATRIX_TOKEN = \"abcdefgh\"\n\n# added"));
    assert!(text.parse::<toml::Table>().is_ok());
}

#[test]
fn invalid_toml_is_a_configuration_error() {
    let error = synced(Kind::Local, Some("= nope")).unwrap_err();
    assert!(error.message().starts_with("config.toml: "));
}

#[test]
fn sync_creates_both_files_private_and_reports_open_settings() {
    let b = Bench::new();
    let (logger, log) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    config_sync(&b.paths, &logger, &locks, OwnerCheck::Ignore).unwrap();
    for name in ["config.toml", "secrets.toml"] {
        let mode = fs::metadata(b.paths.config_dir().join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
    let text = log.text();
    assert!(text.contains("config.toml: created."));
    assert!(text.contains("Configuration files synchronized. Existing content was preserved."));
    assert!(
        text.contains("Required settings that still need a value: ROLES, HOSTNAME, BORG_REPO"),
        "{text}"
    );
    assert!(text.contains("Messages: no message channel: set NTFY_URL"));
    // second run changes nothing
    let before = read(&b, "config.toml");
    config_sync(&b.paths, &logger, &locks, OwnerCheck::Ignore).unwrap();
    assert_eq!(read(&b, "config.toml"), before);
}

#[test]
fn sync_adds_only_what_is_missing_and_says_so() {
    let b = Bench::new();
    b.write(
        "etc/axiom/config.toml",
        "CONFIG_VERSION = 1\nHOSTNAME = \"srv.example.org\"\n",
    );
    fs::set_permissions(
        b.paths.config_dir().join("config.toml"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let (logger, log) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    config_sync(&b.paths, &logger, &locks, OwnerCheck::Ignore).unwrap();
    let text = log.text();
    assert!(
        text.contains("config.toml: added settings: ROLES, EMAIL_ADDRESS,"),
        "{text}"
    );
    assert!(
        read(&b, "config.toml").starts_with("CONFIG_VERSION = 1\nHOSTNAME = \"srv.example.org\"\n")
    );
}

#[test]
fn sync_skips_a_bracket_line_inside_a_multi_line_value() {
    let existing = "CONFIG_VERSION = 1\nNOTE = \"\"\"\nfirst\n[not a table]\nlast\"\"\"\nLIST = [\n[1],\n[2],\n]\n[monitor]\nX = 1\n";
    let (text, added) = synced(Kind::Local, Some(existing)).unwrap();
    assert!(!added.is_empty());
    let table: toml::Table = text.parse().unwrap();
    assert_eq!(table["NOTE"].as_str(), Some("first\n[not a table]\nlast"));
    assert!(table.contains_key(added[0].as_str()));
    assert_eq!(table["monitor"]["X"].as_integer(), Some(1));
    assert!(text.starts_with(existing.split("[monitor]").next().unwrap()));
}

#[test]
fn sync_gives_up_while_a_maintenance_run_is_active() {
    let b = Bench::new();
    let (logger, _) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    let _held = locks.maintenance().unwrap().unwrap();
    let other = Locks::open(b.paths.lock_dir()).unwrap();
    let error = config_sync(&b.paths, &logger, &other, OwnerCheck::Ignore).unwrap_err();
    assert!(error.message().contains("Another maintenance run"));
}

#[test]
fn setup_makes_the_private_directories_and_then_syncs() {
    let b = Bench::new();
    let (logger, log) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    setup(
        &b.paths,
        &logger,
        &locks,
        OwnerCheck::Ignore,
        Some(Roles::ALL),
    )
    .unwrap();
    for dir in [b.paths.state_dir(), b.paths.log_dir(), b.paths.run_dir()] {
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    assert!(b.paths.config_dir().join("secrets.toml").is_file());
    assert!(
        log.text()
            .ends_with("Setup finished. Fill in the required settings, then run 'axiom check'.\n")
            || log
                .text()
                .contains("Setup finished. Fill in the required settings, then run 'axiom check'.")
    );
}

#[test]
fn setup_creates_the_list_of_kept_paths_once_and_takes_over_the_old_one() {
    let b = Bench::new();
    let (logger, _) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    setup(
        &b.paths,
        &logger,
        &locks,
        OwnerCheck::Ignore,
        Some(Roles::ALL),
    )
    .unwrap();
    let file = b.paths.config_dir().join("rollback-keep.list");
    assert_eq!(fs::read_to_string(&file).unwrap(), DEFAULT_KEPT);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640
    );
    fs::write(&file, "/mine/**\n").unwrap();
    setup(
        &b.paths,
        &logger,
        &locks,
        OwnerCheck::Ignore,
        Some(Roles::ALL),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "/mine/**\n");
}

#[test]
fn sync_adds_only_the_settings_of_the_role() {
    use crate::config::Scope;
    let storage = Roles::of(&[crate::roles::Role::Storage]);
    let (text, added) = synced_for(Kind::Local, None, storage).unwrap();
    assert!(added.contains(&"STORAGE_MOUNT".to_owned()), "{added:?}");
    assert!(!added.contains(&"BORG_REPO".to_owned()), "{added:?}");
    assert!(!added.contains(&"AIO_ENABLED".to_owned()), "{added:?}");
    assert!(
        added
            .iter()
            .all(|k| crate::config::find(k).is_some_and(|s| s.scope != Scope::Service))
    );
    assert!(!text.contains("[backup]"), "the lists are for a server");
    let service = Roles::of(&[crate::roles::Role::Service]);
    let (text, added) = synced_for(Kind::Local, None, service).unwrap();
    assert!(!added.contains(&"STORAGE_MOUNT".to_owned()), "{added:?}");
    assert!(added.contains(&"AIO_ENABLED".to_owned()));
    assert!(text.contains("[backup]"));
    // Lines that are there stay, also those of another role.
    let (kept, none) = synced_for(Kind::Local, Some("STORAGE_MOUNT = \"/x\"\n"), service).unwrap();
    assert!(kept.contains("STORAGE_MOUNT = \"/x\""));
    assert!(!none.contains(&"STORAGE_MOUNT".to_owned()));
    let (secrets, _) = synced_for(Kind::Secret, None, storage).unwrap();
    assert!(
        secrets.contains("MATRIX_TOKEN") && !secrets.contains("BORG_PASSPHRASE"),
        "{secrets}"
    );
}

#[test]
fn setup_for_a_storage_node_writes_a_short_configuration() {
    let b = Bench::new();
    let (logger, _) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    let storage = Roles::of(&[crate::roles::Role::Storage]);
    setup(&b.paths, &logger, &locks, OwnerCheck::Ignore, Some(storage)).unwrap();
    let text = fs::read_to_string(b.paths.config_dir().join("config.toml")).unwrap();
    assert!(
        text.contains("STORAGE_MOUNT") && !text.contains("BORG_REPO"),
        "{text}"
    );
    assert!(text.lines().count() < 40, "{}", text.lines().count());
}

#[test]
fn setup_without_a_role_installs_nothing_that_runs_jobs() {
    let b = Bench::new();
    let (logger, _) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    let error = setup(&b.paths, &logger, &locks, OwnerCheck::Ignore, None).unwrap_err();
    assert!(
        error.message().contains("no role yet"),
        "{}",
        error.message()
    );
    assert!(
        b.paths.config_dir().join("config.toml").is_file(),
        "the files are made"
    );
    assert!(
        crate::units::missing(&b.paths, Roles::ALL, false).len() == 5,
        "no unit written"
    );
    assert!(Roles::read(&b.paths).is_empty());
}

#[test]
fn setup_with_a_role_writes_it_and_never_overwrites_another_one() {
    let b = Bench::new();
    let (logger, _) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    let storage = Roles::of(&[crate::roles::Role::Storage]);
    setup(&b.paths, &logger, &locks, OwnerCheck::Ignore, Some(storage)).unwrap();
    let text = fs::read_to_string(b.paths.config_dir().join("config.toml")).unwrap();
    assert!(text.contains("ROLES = [\"storage-node\"]\n"), "{text}");
    assert_eq!(Roles::read(&b.paths), storage);
    // The same again is fine and later runs without a flag keep it.
    setup(&b.paths, &logger, &locks, OwnerCheck::Ignore, Some(storage)).unwrap();
    setup(&b.paths, &logger, &locks, OwnerCheck::Ignore, None).unwrap();
    let error = setup(
        &b.paths,
        &logger,
        &locks,
        OwnerCheck::Ignore,
        Some(Roles::ALL),
    )
    .unwrap_err();
    assert!(
        error.message().contains("already set"),
        "{}",
        error.message()
    );
}

fn valid_config(b: &Bench) -> Config {
    b.write(
        "etc/axiom/config.toml",
        "[backup]\ntargets = [\"/srv\"]\n[healthcheck]\nurls = [\"https://h/x\"]\n[[compose]]\nfile = \"/srv/c.yml\"\n",
    );
    b.write("srv/c.yml", "");
    Config::default()
}

#[test]
fn check_reports_missing_directories_tools_and_lists() {
    let b = Bench::new();
    let report = check(&b.paths, &service_config(), &|_| true);
    let joined = report.errors.join("\n");
    assert!(
        joined.contains("is missing; run 'axiom setup'."),
        "{joined}"
    );
    assert!(joined.contains("borg is not installed."));
    assert!(joined.contains("config.toml is missing"));
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w == "smartctl is not installed.")
    );
    assert!(!report.warnings.iter().any(|w| w.starts_with("timeshift")));
}

#[test]
fn a_missing_systemd_run_is_an_error_unless_the_scope_is_switched_off() {
    let b = Bench::new();
    let only_scope = |tool: &str| tool == "systemd-run";
    let report = check(&b.paths, &service_config(), &only_scope);
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.starts_with("systemd-run is not installed")),
        "{:?}",
        report.errors
    );
    b.write("etc/axiom/config.toml", "TICK_SYSTEMD_SCOPE = false\n");
    let report = check(&b.paths, &service_config(), &only_scope);
    assert!(
        !report.errors.iter().any(|e| e.contains("systemd-run")),
        "{:?}",
        report.errors
    );
}

#[test]
fn a_prepared_installation_passes_the_check() {
    let b = Bench::new();
    for dir in [b.paths.state_dir(), b.paths.log_dir(), b.paths.run_dir()] {
        fs::create_dir_all(dir).unwrap();
    }
    let config = valid_config(&b);
    crate::units::write(&b.paths, &b.logger, config.roles(), false).unwrap();
    let report = check(&b.paths, &config, &|_| false);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn missing_systemd_units_are_a_warning() {
    let b = Bench::new();
    for dir in [b.paths.state_dir(), b.paths.log_dir(), b.paths.run_dir()] {
        fs::create_dir_all(dir).unwrap();
    }
    let report = check(&b.paths, &valid_config(&b), &|_| false);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.starts_with("systemd units not in place: axiom-tick.service"))
    );
}

#[test]
fn the_udev_rule_for_usb_disks_is_written_once_multipath_allows_them() {
    let bench = crate::testing::Bench::new();
    let log = crate::log::memory::Buffer::default();
    let logger = Logger::new(
        crate::log::RunId::from_string("s1".to_owned()),
        crate::redact::Redactor::new(),
        crate::log::Verbosity::default(),
        Some(Box::new(log.clone())),
        Box::new(crate::log::memory::Buffer::default()),
        Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    );
    // Without multipath, or with USB disks left out, nothing is written.
    assert!(!write_usb_rules(&bench.paths, &bench.runner, &logger).unwrap());
    bench.write(
        "etc/multipath.conf",
        "defaults {\n    # allow_usb_devices yes\n}\n",
    );
    assert!(!usb_rule_missing(&bench.paths));
    bench.write(
        "etc/multipath.conf",
        "defaults {\n    allow_usb_devices yes\n}\n",
    );
    assert!(usb_rule_missing(&bench.paths));
    assert!(write_usb_rules(&bench.paths, &bench.runner, &logger).unwrap());
    let file = bench.paths.root().join(USB_RULE_FILE);
    assert!(
        fs::read_to_string(&file)
            .unwrap()
            .contains("IMPORT{builtin}=\"usb_id\"")
    );
    assert!(!write_usb_rules(&bench.paths, &bench.runner, &logger).unwrap());
    // Both run before the rule of multipath, `ata_id` after `usb_id`.
    assert!(USB_RULE_FILE < SERIAL_RULE_FILE);
    assert!(SERIAL_RULE_FILE.rsplit('/').next().unwrap() < "60-multipath.rules");
}

#[test]
fn the_rule_with_ata_id_is_written_only_where_no_listed_name_changes() {
    let bench = Bench::new();
    let logger = Logger::new(
        crate::log::RunId::from_string("s1".to_owned()),
        crate::redact::Redactor::new(),
        crate::log::Verbosity::default(),
        Some(Box::new(crate::log::memory::Buffer::default())),
        Box::new(crate::log::memory::Buffer::default()),
        Box::new(|| "2026-12-10T03:00:00+01:00[Europe/Berlin]".parse().unwrap()),
    );
    let conf = |name: &str| {
        bench.write(
            "etc/multipath.conf",
            &format!(
                "defaults {{\n allow_usb_devices yes\n}}\nblacklist {{\n wwid \".*\"\n}}\nblacklist_exceptions {{\n {name}\n}}\n"
            ),
        );
    };
    let written = || bench.paths.root().join(SERIAL_RULE_FILE).exists();
    let write = || write_usb_rules(&bench.paths, &bench.runner, &logger).unwrap();
    bench.write("sys/block/sda/size", "1");
    bench.route(
        "udevadm info -q property --property=ID_SERIAL --value /dev/sda",
        "ENCLOSURE_A-0:0\n",
    );
    let ata = "/usr/lib/udev/ata_id --export /dev/sda";
    // A listed disk that is not connected, and a name that would change.
    conf("wwid \"ST_OLD\"");
    write();
    assert!(!written());
    conf("wwid \"ENCLOSURE_A-0:0\"");
    bench.route(ata, "ID_ATA=1\nID_SERIAL=MODEL_X1\n");
    write();
    assert!(!written());
    // Without a listed name nothing can change.
    conf("property \"ID_SERIAL\"");
    assert!(write());
    assert!(written());
    assert!(!write());
    assert!(
        std::fs::read_to_string(bench.paths.root().join(SERIAL_RULE_FILE))
            .unwrap()
            .contains("ata_id --export $devnode")
    );
}

#[test]
fn a_name_in_multipath_conf_that_no_disk_has_is_named() {
    let bench = Bench::new();
    bench.write(
        "etc/multipath.conf",
        "defaults {\n allow_usb_devices yes\n}\nblacklist {\n wwid \".*\"\n}\nblacklist_exceptions {\n wwid \"ENCLOSURE_A-0:0\"\n wwid \"ST_OLD\"\n}\n",
    );
    let ask = "udevadm info -q property --property=ID_SERIAL --value /dev/sda";
    // Nothing is said without a disk to ask.
    assert!(unknown_multipath_names(&bench.paths, &bench.runner).is_empty());
    bench.write("sys/block/sda/size", "1");
    bench.route(ask, "ENCLOSURE_A-0:0\n");
    assert_eq!(
        unknown_multipath_names(&bench.paths, &bench.runner),
        ["ST_OLD"]
    );
}

#[test]
fn only_a_command_line_with_panic_lets_a_panic_restart() {
    let bench = Bench::new();
    assert!(!stays_after_panic(&bench.paths));
    for (line, stays) in [
        ("root=/dev/sda1 quiet", true),
        ("root=/dev/sda1 panic=0", true),
        ("root=/dev/sda1 panic=30 quiet", false),
    ] {
        bench.write("proc/cmdline", line);
        assert_eq!(stays_after_panic(&bench.paths), stays, "{line}");
    }
}

#[test]
fn sync_removes_settings_a_version_dropped_and_keeps_the_file_before() {
    let b = Bench::new();
    let (logger, log) = chatty_logger();
    let locks = Locks::open(b.paths.lock_dir()).unwrap();
    let old = "CONFIG_VERSION = 1\nBACKUP_SNAPSHOT = true\nTIMESHIFT_MODE = \"BTRFS\"\nMY_OWN = 1\n\n[backup]\ntargets = []\n\n[updates]\nexclude = []\nignore_units = [\n  \"old.timer\",\n]\n";
    b.write("etc/axiom/config.toml", old);
    fs::set_permissions(
        b.paths.config_dir().join("config.toml"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    config_sync(&b.paths, &logger, &locks, OwnerCheck::Ignore).unwrap();
    let new = read(&b, "config.toml");
    assert!(!new.contains("BACKUP_SNAPSHOT") && !new.contains("TIMESHIFT_MODE"));
    // What AXIOM never knew stays.
    assert!(new.contains("MY_OWN = 1") && new.contains("[backup]"));
    assert!(new.contains("exclude = []") && !new.contains("old.timer"));
    assert!(log.text().contains("removed settings that no longer exist"));
    assert_eq!(read(&b, "config.toml.before-dropped-settings"), old);
}

/// V-492: a yes/no setting is added commented out, once.
#[test]
fn sync_adds_yes_no_settings_as_commented_lines() {
    let (text, _) = synced(Kind::Local, Some("CONFIG_VERSION = 1\n[monitor]\n")).unwrap();
    assert!(text.contains("\n# AIO_OWN_BACKUP = false\n"), "{text}");
    assert!(text.contains("\n# AIO_ENABLED = true\n"), "{text}");
    let (again, added) = synced(Kind::Local, Some(&text)).unwrap();
    assert_eq!(again, text);
    assert!(added.is_empty(), "{added:?}");
    let on = text.replace("# AIO_OWN_BACKUP = false", "AIO_OWN_BACKUP = true");
    let table: toml::Table = on.parse().unwrap();
    assert_eq!(table["AIO_OWN_BACKUP"].as_bool(), Some(true));
}

/// V-493: the comment above new settings names the version that added them.
#[test]
fn sync_names_the_version_in_its_comment() {
    let (text, _) = synced(Kind::Local, Some("CONFIG_VERSION = 1\n")).unwrap();
    let line = format!(
        "# added by AXIOM {} (config sync)\n",
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(text.matches(&line).count(), 1, "{text}");
    assert_eq!(synced(Kind::Local, Some(&text)).unwrap().0, text);
}
