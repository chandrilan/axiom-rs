use super::*;
use crate::testing::{Bench, chatty_logger};

const CONF: &str = "# local\nCONFIG_VERSION=1\nHOSTNAME=srv.example.org\nEMAIL_ADDRESS=\"root@example.org\"\nMATRIX_URL=https://matrix.example.org\nMATRIX_ROOM_INFO=!info:example.org\nMATRIX_ROOM_ALERT=!alert:example.org\nBORG_REPO=/mnt/backup/borg\nMONITOR_THRESHOLD=3\nBORG_RESTORE_SAMPLE=no\nOBSOLETE_SETTING=x\n";
const SECRETS: &str = "BORG_PASSPHRASE=correct horse battery\nMATRIX_TOKEN=syt_abcdefghijklmnop\n";

fn legacy(b: &Bench) {
    b.write("etc/axiom/config.conf", CONF);
    b.write("etc/axiom/secrets.conf", SECRETS);
    b.write("etc/axiom/backup-targets.list", "# t\n/opt/docker\n/home\n");
    b.write(
        "etc/axiom/managed-compose.list",
        "/opt/docker/a/compose.yml\n/opt/docker/b/compose.yml\n",
    );
    b.write(
        "etc/axiom/database-compose.list",
        "/opt/docker/a/compose.yml\n",
    );
    b.write(
        "etc/axiom/healthcheck-urls.list",
        "https://a.example.org/health\n",
    );
    b.write(
        "etc/axiom/monitor.list",
        "http|Web|https://a.example.org/x|200 301|ok.*\ncontainer|db\nservice|crowdsec\nignore-container|^tmp-\n",
    );
}

#[test]
fn the_old_syntax_is_read_with_its_rules() {
    let map = parse_conf("# c\n\nA=1\nB=\"two words\"\nC=\n").unwrap();
    assert_eq!(map["A"], "1");
    assert_eq!(map["B"], "two words");
    assert_eq!(map["C"], "");
    for (text, why) in [
        ("A=1\r\n", "line 1: carriage return"),
        ("nokey\n", "line 1: missing '='"),
        ("a=1\n", "line 1: invalid key"),
        ("A=1\nA=2\n", "line 2: duplicate key A"),
        ("A=\"x\n", "line 1: unbalanced quotes"),
        ("A= x\n", "line 1: leading or trailing space"),
    ] {
        assert_eq!(parse_conf(text).unwrap_err(), why, "{text:?}");
    }
}

#[test]
fn a_full_migration_produces_valid_files_and_keeps_the_old_ones() {
    let b = Bench::new();
    legacy(&b);
    let (logger, log) = chatty_logger();
    run(&b.paths, &logger).unwrap();
    let dir = b.paths.config_dir();
    let config = fs::read_to_string(dir.join("config.toml")).unwrap();
    assert!(config.contains("MONITOR_THRESHOLD = 3\n"), "{config}");
    assert!(config.contains("BORG_RESTORE_SAMPLE = false\n"));
    assert!(config.contains("HOSTNAME = \"srv.example.org\"\n"));
    assert!(
        config.contains("[[compose]]\nfile = \"/opt/docker/a/compose.yml\"\ndatabase = true\n")
    );
    assert!(config.contains("[[monitor.http]]\nname = \"Web\""));
    let secrets = fs::read_to_string(dir.join("secrets.toml")).unwrap();
    assert!(secrets.contains("BORG_PASSPHRASE = \"correct horse battery\"\n"));
    // the new files load as a whole
    let loaded = Config::load(
        &b.paths,
        fsutil::OwnerCheck::Ignore,
        &crate::redact::Redactor::new(),
    );
    assert!(loaded.is_ok(), "{loaded:?}");
    for list in List::ALL {
        assert!(
            lists::entries_quiet(&b.paths, list, false).is_ok(),
            "{list:?}"
        );
    }
    assert_eq!(
        lists::entries_quiet(&b.paths, List::DatabaseCompose, false).unwrap(),
        ["/opt/docker/a/compose.yml"]
    );
    let monitor = MonitorList::from_config(&lists::config_file(&b.paths));
    assert_eq!(
        (monitor.problem, monitor.http.len(), monitor.containers),
        (None, 1, vec!["db".to_owned()])
    );
    // the old files are in the backup directory, nothing is left behind
    assert!(dir.join(BACKUP_DIR).join("config.conf").is_file());
    assert!(dir.join(BACKUP_DIR).join("monitor.list").is_file());
    assert!(!dir.join("config.conf").exists());
    assert!(
        log.text()
            .contains("OBSOLETE_SETTING is not a setting of this file")
    );
    assert!(!log.text().contains("syt_abcdefghijklmnop"));
}

#[test]
fn nothing_is_changed_when_the_result_would_not_validate() {
    let b = Bench::new();
    legacy(&b);
    b.write(
        "etc/axiom/config.conf",
        &CONF.replace("HOSTNAME=srv.example.org", "HOSTNAME=bad host"),
    );
    let (logger, _) = chatty_logger();
    let error = run(&b.paths, &logger).unwrap_err();
    assert!(
        error.message().contains("would not validate"),
        "{}",
        error.message()
    );
    assert!(b.paths.config_dir().join("config.conf").is_file());
    assert!(!b.paths.config_dir().join("config.toml").exists());
}

#[test]
fn a_value_of_the_wrong_type_stops_the_migration() {
    let b = Bench::new();
    legacy(&b);
    b.write(
        "etc/axiom/config.conf",
        &CONF.replace("MONITOR_THRESHOLD=3", "MONITOR_THRESHOLD=three"),
    );
    let (logger, _) = chatty_logger();
    let error = run(&b.paths, &logger).unwrap_err();
    assert!(error.message().contains("MONITOR_THRESHOLD"));
    assert!(!b.paths.config_dir().join("config.toml").exists());
}

#[test]
fn an_existing_toml_file_means_there_is_nothing_to_migrate() {
    let b = Bench::new();
    legacy(&b);
    b.write("etc/axiom/config.toml", "");
    let (logger, _) = chatty_logger();
    assert!(
        run(&b.paths, &logger)
            .unwrap_err()
            .message()
            .contains("nothing to migrate")
    );
}

#[test]
fn a_database_project_must_also_be_managed() {
    let b = Bench::new();
    legacy(&b);
    b.write(
        "etc/axiom/database-compose.list",
        "/opt/docker/zzz/compose.yml\n",
    );
    let (logger, _) = chatty_logger();
    assert!(
        run(&b.paths, &logger)
            .unwrap_err()
            .message()
            .contains("managed-compose.list does not")
    );
}

#[test]
fn files_that_setup_created_from_the_template_do_not_block_the_migration() {
    let b = Bench::new();
    b.write("etc/axiom/config.conf", "HOSTNAME=host.example.org\n");
    b.write("etc/axiom/secrets.conf", "");
    for kind in [crate::config::Kind::Local, crate::config::Kind::Secret] {
        let (text, _) = crate::setup::synced(kind, None).unwrap();
        let name = if kind == crate::config::Kind::Local {
            "config.toml"
        } else {
            "secrets.toml"
        };
        b.write(&format!("etc/axiom/{name}"), &text);
    }
    let error = run(&b.paths, &b.logger)
        .err()
        .map(|e| e.message().to_owned());
    assert!(
        !error
            .as_deref()
            .is_some_and(|m| m.contains("nothing to migrate")),
        "{error:?}"
    );
}
