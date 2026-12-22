use super::*;
use std::os::unix::fs::PermissionsExt;

fn table(text: &str) -> toml::Table {
    text.parse().unwrap()
}

const LOCAL: &str = r#"
CONFIG_VERSION = 1
ROLES = ["service-node"]
HOSTNAME = "server.example.org"
EMAIL_ADDRESS = "admin@example.org"
MATRIX_URL = "https://matrix.example.org"
MATRIX_ROOM_INFO = "!info:example.org"
MATRIX_ROOM_ALERT = "!alert:example.org"
BORG_REPO = "/mnt/data-backup/borg"
MONITOR_THRESHOLD = 3
BORG_RESTORE_SAMPLE = false
"#;

const SECRET: &str = r#"
BORG_PASSPHRASE = "correct horse battery"
MATRIX_TOKEN = "syt_abcdef123456"
"#;

#[test]
fn a_complete_configuration_loads_with_typed_access() {
    let config = Config::from_tables(&table(LOCAL), &table(SECRET)).unwrap();
    assert_eq!(config.text("HOSTNAME"), Some("server.example.org"));
    assert_eq!(config.integer("MONITOR_THRESHOLD"), Some(3));
    assert_eq!(config.flag("BORG_RESTORE_SAMPLE"), Some(false));
    assert_eq!(config.text("ADMIN_USER"), None);
    assert!(config.unknown_keys().is_empty());
}

#[test]
fn all_problems_are_reported_together_without_values() {
    let local = table(
        r#"
CONFIG_VERSION = 1
HOSTNAME = "bad_host"
MATRIX_URL = "ftp://x"
MONITOR_THRESHOLD = "three"
"#,
    );
    let err = Config::from_tables(&local, &table("")).unwrap_err();
    assert_eq!(err.exit_code(), 3);
    let text = err.to_string();
    assert!(
        text.contains("Configuration is invalid (10 problem(s))"),
        "{text}"
    );
    assert!(text.contains("HOSTNAME: has an invalid format"));
    assert!(text.contains("MONITOR_THRESHOLD: must be an integer"));
    assert!(text.contains("BORG_PASSPHRASE: is required but empty"));
    assert!(!text.contains("bad_host"), "values must never be reported");
}

#[test]
fn a_required_empty_string_counts_as_missing_but_optional_may_be_empty() {
    let local = LOCAL.replace("HOSTNAME = \"server.example.org\"", "HOSTNAME = \"\"");
    let err = Config::from_tables(&table(&local), &table(SECRET)).unwrap_err();
    assert!(err.to_string().contains("HOSTNAME: is required but empty"));

    let local = format!("{LOCAL}\nADMIN_USER = \"\"\n");
    let config = Config::from_tables(&table(&local), &table(SECRET)).unwrap();
    assert_eq!(config.text("ADMIN_USER"), None);
}

#[test]
fn a_secret_in_the_local_file_is_an_error() {
    let local = format!("{LOCAL}\nMATRIX_TOKEN = \"oops-oops-oops\"\n");
    let err = Config::from_tables(&table(&local), &table(SECRET)).unwrap_err();
    assert!(
        err.to_string()
            .contains("MATRIX_TOKEN: belongs in secrets.toml")
    );
}

#[test]
fn unknown_keys_are_collected_not_fatal() {
    let local = format!("{LOCAL}\nOBSOLETE_SETTING = 1\n");
    let config = Config::from_tables(&table(&local), &table(SECRET)).unwrap();
    assert_eq!(
        config.unknown_keys(),
        [(Kind::Local, "OBSOLETE_SETTING".to_owned())]
    );
}

#[test]
fn the_list_tables_are_not_unknown_settings() {
    let local = format!(
        "{LOCAL}\n[backup]\ntargets = [\"/home\"]\n[healthcheck]\nurls = []\n[[compose]]\nfile = \"/a.yml\"\n[monitor]\ncontainers = []\n"
    );
    let config = Config::from_tables(&table(&local), &table(SECRET)).unwrap();
    assert!(config.unknown_keys().is_empty());
}

#[test]
fn only_config_version_one_is_accepted() {
    let local = LOCAL.replace("CONFIG_VERSION = 1", "CONFIG_VERSION = 2");
    let err = Config::from_tables(&table(&local), &table(SECRET)).unwrap_err();
    assert!(err.to_string().contains("CONFIG_VERSION: expected 1"));
}

#[test]
fn negative_integers_and_wrong_yesno_types_are_rejected() {
    let local = format!("{LOCAL}\nMISSED_RUN_HOURS = -1\nTIMESHIFT_ENABLED = \"yes\"\n");
    let err = Config::from_tables(&table(&local), &table(SECRET)).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("MISSED_RUN_HOURS: must not be negative"));
    assert!(text.contains("TIMESHIFT_ENABLED: must be true or false"));
}

fn write_installation(root: &Path, local: &str, secret: &str) -> Paths {
    let paths = Paths::with_root(root);
    let dir = paths.config_dir();
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    for (name, text) in [("config.toml", local), ("secrets.toml", secret)] {
        fsutil::write_atomic(&dir.join(name), text.as_bytes(), 0o600).unwrap();
    }
    paths
}

#[test]
fn loading_registers_secrets_for_redaction() {
    let root = tempfile::tempdir().unwrap();
    let paths = write_installation(root.path(), LOCAL, SECRET);
    let redactor = Redactor::new();
    Config::load(&paths, OwnerCheck::Ignore, &redactor).unwrap();
    assert_eq!(redactor.apply("token syt_abcdef123456"), "token [REDACTED]");
    assert_eq!(
        redactor.apply("host server.example.org"),
        "host server.example.org"
    );
}

#[test]
fn loading_rejects_world_readable_secrets() {
    let root = tempfile::tempdir().unwrap();
    let paths = write_installation(root.path(), LOCAL, SECRET);
    let file = paths.config_dir().join("secrets.toml");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let err = Config::load(&paths, OwnerCheck::Ignore, &Redactor::new()).unwrap_err();
    assert_eq!(err.exit_code(), 3);
    assert!(err.to_string().contains("accessible by group or others"));
}

#[test]
fn a_missing_directory_or_file_points_to_setup() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::with_root(root.path());
    let err = Config::load(&paths, OwnerCheck::Ignore, &Redactor::new()).unwrap_err();
    assert!(err.to_string().contains("axiom setup"));

    fs::create_dir_all(paths.config_dir()).unwrap();
    let err = Config::load(&paths, OwnerCheck::Ignore, &Redactor::new()).unwrap_err();
    assert!(err.to_string().contains("config.toml is missing"));
}

#[test]
fn toml_syntax_errors_name_the_file() {
    let root = tempfile::tempdir().unwrap();
    let paths = write_installation(root.path(), "HOSTNAME = ", SECRET);
    let err = Config::load(&paths, OwnerCheck::Ignore, &Redactor::new()).unwrap_err();
    assert_eq!(err.exit_code(), 3);
    assert!(err.to_string().contains("config.toml"));
}

#[test]
fn a_secret_under_six_characters_is_refused_because_it_cannot_be_hidden() {
    let short = SECRET.replace("syt_abcdef123456", "abc12");
    let err = Config::from_tables(&table(LOCAL), &table(&short)).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("MATRIX_TOKEN: a secret needs at least 6 characters"),
        "{text}"
    );
    assert!(!text.contains("abc12"), "{text}");
    // an empty optional secret is simply unset
    let unset = format!("{SECRET}AIO_BORG_PASSPHRASE = \"\"\n");
    assert!(Config::from_tables(&table(LOCAL), &table(&unset)).is_ok());
}

#[test]
fn the_roles_are_required_and_checked() {
    let without = LOCAL.replace("ROLES = [\"service-node\"]\n", "");
    let err = Config::from_tables(&table(&without), &table(SECRET)).unwrap_err();
    assert!(err.to_string().contains("ROLES: must be a list of roles"));
    for (roles, reason) in [
        ("[]", "ROLES: is required but empty"),
        (
            "[\"pi\"]",
            "ROLES: unknown role; allowed: service-node, storage-node",
        ),
        (
            "[\"service-node\", \"service-node\"]",
            "ROLES: service-node is listed twice",
        ),
        ("\"service-node\"", "ROLES: must be a list of roles"),
    ] {
        let local = LOCAL.replace("[\"service-node\"]", roles);
        let err = Config::from_tables(&table(&local), &table(SECRET)).unwrap_err();
        assert!(err.to_string().contains(reason), "{roles}: {err}");
    }
}

#[test]
fn a_storage_node_needs_no_borg_and_no_mail() {
    let local = r#"
CONFIG_VERSION = 1
ROLES = ["storage-node"]
HOSTNAME = "pi.example.org"
MATRIX_URL = "https://matrix.example.org"
MATRIX_ROOM_INFO = "!info:example.org"
MATRIX_ROOM_ALERT = "!alert:example.org"
OFFSITE_TARGET = "puller@server.example.org"
"#;
    let secret = "MATRIX_TOKEN = \"syt_abcdef123456\"\n";
    let config = Config::from_tables(&table(local), &table(secret)).unwrap();
    assert!(config.roles().has(crate::roles::Role::Storage));
    assert!(!config.roles().has(crate::roles::Role::Service));
    // The same machine as a service-node would lack two settings.
    let both = local.replace("[\"storage-node\"]", "[\"service-node\", \"storage-node\"]");
    let err = Config::from_tables(&table(&both), &table(secret)).unwrap_err();
    let text = err.to_string();
    for key in ["BORG_REPO", "BORG_PASSPHRASE"] {
        assert!(
            text.contains(&format!("{key}: is required but empty")),
            "{text}"
        );
    }
}

#[test]
fn one_message_channel_is_enough_and_matrix_needs_all_its_settings() {
    // V-302.
    let load = |channel: &str, token: &str| {
        let local = format!(
            "CONFIG_VERSION = 1\nROLES = [\"service-node\"]\nHOSTNAME = \"srv\"\nBORG_REPO = \"/b\"\n{channel}"
        );
        let secret = format!("BORG_PASSPHRASE = \"passphrase-1\"\n{token}");
        Config::from_tables(&table(&local), &table(&secret))
            .map_or_else(|err| err.to_string(), |_| String::new())
    };
    assert_eq!(load("NTFY_URL = \"https://ntfy.example.org/t\"", ""), "");
    assert_eq!(load("EMAIL_ADDRESS = \"me@example.org\"", ""), "");
    // What `axiom setup` writes: every key, all empty.
    let none = load("MATRIX_URL = \"\"\nNTFY_URL = \"\"", "MATRIX_TOKEN = \"\"");
    assert!(
        none.contains("(1 problem(s))") && none.contains("no message channel"),
        "{none}"
    );
    let mail = "EMAIL_ADDRESS = \"me@example.org\"\nMATRIX_URL = \"https://m.example.org\"";
    let half = load(mail, "MATRIX_TOKEN = \"syt_abcdef123456\"");
    assert!(half.contains("(2 problem(s))"), "{half}");
    assert!(half.contains("MATRIX_ROOM_INFO: is required") && half.contains("MATRIX_ROOM_ALERT"));
}

#[test]
fn dyndns_entries_take_their_password_from_the_secrets() {
    let local: toml::Table = r#"
CONFIG_VERSION = 1
ROLES = ["storage-node"]
HOSTNAME = "pi.example.org"
MATRIX_URL = "https://matrix.example.org"
MATRIX_ROOM_INFO = "!AbCd:matrix.example.org"
MATRIX_ROOM_ALERT = "!AbCd:matrix.example.org"
OFFSITE_TARGET = "puller@server.example.org"

[[dyndns]]
name = "home"
user = "u"
hostname = "home.example.org"
"#
    .parse()
    .unwrap();
    let secret: toml::Table =
        "MATRIX_TOKEN = \"syt_abcdef123456\"\n[dyndns]\nhome = \"secret-pw\"\n"
            .parse()
            .unwrap();
    let config = Config::from_tables(&local, &secret).unwrap();
    assert_eq!(config.dyndns()[0].password, "secret-pw");
    assert!(config.unknown_keys().is_empty());
}

#[test]
fn aio_is_on_unless_it_is_switched_off() {
    // V-298: an existing configuration without the key changes nothing.
    let with = |line: &str| {
        let local = format!("{LOCAL}\n{line}\n");
        Config::from_tables(&table(&local), &table(SECRET))
            .unwrap()
            .aio_enabled()
    };
    assert!(with(""));
    assert!(with("AIO_ENABLED = true"));
    assert!(!with("AIO_ENABLED = false"));
}

#[test]
fn the_smallest_configuration_of_the_docs_is_valid() {
    // V-302: what people copy must load.
    let docs = include_str!("../../docs/configuration.md");
    let part = docs
        .split("\n## Smallest configuration")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .unwrap();
    let blocks: Vec<&str> = part
        .split("```toml\n")
        .skip(1)
        .filter_map(|block| block.split("```").next())
        .collect();
    let config = Config::from_tables(&table(blocks[0]), &table(blocks[1])).unwrap();
    assert!(config.unknown_keys().is_empty() && !config.aio_enabled());
}
