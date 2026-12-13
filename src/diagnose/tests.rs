//! Tests of the diagnostic export: what is removed, what is cut, what stays.

use super::*;
use crate::config::Value;
use crate::exec::Output;
use crate::testing::Bench;

fn secrets() -> Redactor {
    let redactor = Redactor::new();
    redactor.register("correct-horse-battery");
    redactor
}

fn cleaned(text: &str) -> String {
    redact(text, &secrets(), &[])
}

#[test]
fn registered_secrets_and_known_values_go_first() {
    let known = vec!["example.org".to_owned(), "beta".to_owned()];
    assert_eq!(
        redact(
            "pw correct-horse-battery for beta at example.org",
            &secrets(),
            &known
        ),
        "pw [REDACTED] for [REDACTED] at [REDACTED]"
    );
}

#[test]
fn the_patterns_remove_addresses_names_and_tokens() {
    for (input, expected) in [
        (
            "https://user:pass@example.org/x",
            "https://[REDACTED]@example.org/x"
                .replace("example.org", "[HOST]")
                .as_str(),
        ),
        ("MATRIX_TOKEN = abc123", "MATRIX_TOKEN=[REDACTED]"),
        ("db_password: hunter2", "db_password=[REDACTED]"),
        (
            "room !AbCd:matrix.example.org here",
            "room [MATRIX-ROOM] here",
        ),
        (
            "room %21AbCd%3Amatrix.example.org here",
            "room [MATRIX-ROOM] here",
        ),
        ("user @alice:matrix.example.org", "user [MATRIX-USER]"),
        ("mail alice@example.org now", "mail [EMAIL] now"),
        ("mac 00:1a:2B:3c:4d:5e up", "mac [MAC] up"),
        ("id 123e4567-e89b-12d3-a456-426614174000.", "id [UUID]."),
        (
            "v6 2001:0db8:85a3:0000:0000:8a2e:0370:7334 ok",
            "v6 [IPv6] ok",
        ),
        ("v6 fe80::1 ok", "v6 [IPv6] ok"),
        ("from 192.168.178.20 to 10.0.0.1", "from [IPv4] to [IPv4]"),
        ("see cloud.example.com and foo.dev", "see [HOST] and [HOST]"),
        (&format!("key {}", "a".repeat(40)), "key [TOKEN]"),
    ] {
        assert_eq!(cleaned(input), expected, "{input}");
    }
    // short strings and version numbers stay
    assert_eq!(
        cleaned("kernel 6.12.48 on x86_64"),
        "kernel 6.12.48 on x86_64"
    );
}

#[test]
fn only_configured_identity_values_of_three_or_more_characters_are_known() {
    let config = Config::with_values(vec![
        ("HOSTNAME", Value::Text("srv.example.org".to_owned())),
        ("EMAIL_ADDRESS", Value::Text("me@example.org".to_owned())),
        (
            "MATRIX_URL",
            Value::Text("https://matrix.example.org:8448/x".to_owned()),
        ),
        ("USER_HOME", Value::Text("inwxuser".to_owned())),
        ("ADMIN_USER", Value::Text("al".to_owned())),
        (
            "CADDY_EXTRA_CONF",
            Value::Text("/etc/caddy/extra".to_owned()),
        ),
        ("MATRIX_TOKEN", Value::Text("secret-token-value".to_owned())),
    ]);
    let known = known_values(&config, &["short".to_owned(), "tiny".to_owned()]);
    assert!(known.contains(&"srv.example.org".to_owned()));
    assert!(known.contains(&"me@example.org".to_owned()));
    assert!(known.contains(&"https://matrix.example.org:8448/x".to_owned()));
    assert!(known.contains(&"matrix.example.org".to_owned()));
    assert!(known.contains(&"inwxuser".to_owned()));
    assert!(known.contains(&"short".to_owned()));
    for not in ["al", "/etc/caddy/extra", "secret-token-value", "tiny"] {
        assert!(!known.contains(&not.to_owned()), "{not}");
    }
}

#[test]
fn the_configuration_section_names_keys_but_never_values() {
    let config = Config::with_values(vec![
        ("CONFIG_VERSION", Value::Integer(1)),
        ("HOSTNAME", Value::Text("srv.example.org".to_owned())),
        ("TIMESHIFT_ENABLED", Value::Bool(true)),
    ]);
    let text = config_section(&config);
    assert!(text.contains("set    CONFIG_VERSION = 1\n"));
    assert!(text.contains("set    HOSTNAME (hostname)\n"));
    assert!(text.contains("set    TIMESHIFT_ENABLED (yesno)\n"));
    assert!(text.contains("unset  EMAIL_ADDRESS (local, required for service-node)\n"));
    assert!(text.contains("unset  MATRIX_TOKEN (secret, required)\n"));
    assert!(text.contains("unset  SIGNUPS_NOTIFY_DIR (local, optional)\n"));
    assert!(!text.contains("home"));
}

#[test]
fn a_tool_that_fails_is_reported_in_the_text_and_never_stops_the_export() {
    let bench = Bench::new();
    bench.route("free -m", "              total\n");
    bench
        .runner
        .route("df -i -x tmpfs", Output::exited(1, "", ""));
    assert_eq!(
        tool(bench.runner.as_ref(), "free", &["-m"]),
        "              total\n"
    );
    assert_eq!(
        tool(bench.runner.as_ref(), "lsblk", &["-o", "NAME"]),
        "[lsblk exited with status 127]"
    );
    bench
        .runner
        .route("false", Output::exited(3, "partial\n", "oops\n"));
    assert_eq!(
        tool(bench.runner.as_ref(), "false", &[]),
        "partial\noops\n\n[false exited with status 3]".replace("\n\n[", "\n[")
    );
}

#[test]
fn the_system_section_reads_proc_and_runs_the_read_only_tools() {
    let bench = Bench::new();
    bench.write("proc/loadavg", "0.10 0.20 0.30 1/200 999\n");
    bench.write("proc/mdstat", "Personalities : [raid1]\n");
    bench.route("free -m", "Mem: 1\n");
    bench.route(
        "df -hT -x tmpfs -x devtmpfs -x squashfs -x overlay",
        "/dev/md0 ext4\n",
    );
    bench.route(
        "df -i -x tmpfs -x devtmpfs -x squashfs -x overlay",
        "inodes\n",
    );
    bench.route("lsblk -o NAME,SIZE,FSTYPE,MOUNTPOINT", "sda\n");
    bench.route("systemctl --failed --no-legend --no-pager", "");
    let text = system_section(bench.runner.as_ref(), &bench.paths);
    assert_eq!(
        text,
        "--- load\n0.10 0.20 0.30 1/200 999\n--- memory (MiB)\nMem: 1\n--- disk space\n/dev/md0 ext4\n--- inodes\ninodes\n--- block devices\nsda\n--- RAID\nPersonalities : [raid1]\n--- failed systemd units\n\n"
    );
}

#[test]
fn incidents_show_the_count_and_the_newest_three_newest_first() {
    let bench = Bench::new();
    for n in 1..=5 {
        bench.write(
            &format!("var/lib/axiom/incident-2026120{n}.txt"),
            &format!("incident {n}\n"),
        );
    }
    bench.write("var/lib/axiom/incident-big.txt", &"x".repeat(2000));
    let text = incidents_section(&bench.paths, &|t| t.to_owned());
    assert!(
        text.starts_with("6 incident file(s) in total\n--- incident-big.txt\n"),
        "{text}"
    );
    assert!(text.contains(&format!(
        "--- incident-big.txt\n{}\n--- incident-20261205.txt\nincident 5\n\n",
        "x".repeat(1500)
    )));
    assert!(!text.contains("incident 2\n"));
    assert_eq!(
        incidents_section(&Bench::new().paths, &|t| t.to_owned()),
        "0 incident file(s) in total\n"
    );
}

#[test]
fn the_log_excerpt_has_warnings_and_the_last_lines() {
    let bench = Bench::new();
    assert_eq!(log_section(&bench.paths), "no log file\n");
    let mut log = String::new();
    for n in 1..=60 {
        let level = if n % 10 == 0 { "WARN" } else { "INFO" };
        let _ = writeln!(log, "2026-12-11 10:00:{n:02} {level} line {n}");
    }
    bench.write("var/log/axiom/axiom.log", &log);
    let text = log_section(&bench.paths);
    let (warnings, lines) = text.split_once("--- newest log lines\n").unwrap();
    assert_eq!(warnings.lines().count(), 1 + 6);
    assert!(warnings.contains("line 10\n") && warnings.contains("line 60\n"));
    assert_eq!(lines.lines().count(), 40);
    assert!(lines.starts_with("2026-12-11 10:00:21 INFO line 21\n"));
}

fn section(title: &'static str, limit: usize, text: &str) -> Section {
    Section {
        title,
        limit,
        text: text.to_owned(),
    }
}

#[test]
fn sections_are_redacted_before_they_are_cut() {
    // the secret straddles the limit: cut first would leave a part of it
    let text = format!("{} correct-horse-battery tail", "x".repeat(8));
    let body = assemble(&[section("A", 20, &text)], &secrets(), &[]);
    assert!(!body.contains("correct"), "{body}");
    assert!(!body.contains("horse"), "{body}");
    assert!(
        body.contains("xxxxxxxx [REDACTED] \n[... cut: this section is limited to 20 bytes]"),
        "{body}"
    );
}

#[test]
fn the_export_lists_its_sections_and_marks_empty_ones() {
    let body = assemble(
        &[section("One", 100, "first\n\n"), section("Two", 100, "")],
        &secrets(),
        &[],
    );
    assert!(body.starts_with(
        "AXIOM diagnostic export (redacted)\nSections:\n  - One\n  - Two\n\nRedacted: "
    ));
    assert!(body.contains("\n=== One ===\nfirst\n\n=== Two ===\n(nothing to show)\n"));
    assert!(body.contains("Left out: configuration values"));
}

#[test]
fn the_whole_export_is_cut_at_forty_thousand_characters() {
    let big = "ä".repeat(9000);
    let sections: Vec<Section> = ["A", "B", "C", "D", "E", "F"]
        .into_iter()
        .map(|t| section(t, 9000, &big))
        .collect();
    let body = assemble(&sections, &secrets(), &[]);
    assert!(body.ends_with("\n[... cut: the export is limited to 40 KB]"));
    assert_eq!(
        body.chars().count(),
        MAX_CHARS
            + "\n[... cut: the export is limited to 40 KB]"
                .chars()
                .count()
    );
}

#[test]
fn an_export_is_private_and_only_the_newest_five_stay() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new();
    let dir = directory(&bench.paths);
    fsutil::create_private_dir(&dir).unwrap();
    for n in 0..7 {
        let file = dir.join(format!("diagnose-old-{n}.txt"));
        fs::write(&file, "old").unwrap();
        let time = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000 + n);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    let (file, size) = store(&bench.paths, &bench.logger, 1_796_000_000, "body").unwrap();
    assert_eq!(size, 5);
    assert_eq!(fs::read_to_string(&file).unwrap(), "body\n");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        file.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("diagnose-20261130T")
    );
    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left.len(), KEEP);
    // the newest export and the four newest older ones remain
    assert!(left.contains(&"diagnose-old-6.txt".to_owned()));
    assert!(!left.contains(&"diagnose-old-0.txt".to_owned()));
    assert!(!left.contains(&"diagnose-old-2.txt".to_owned()));
}

#[test]
fn the_overview_names_the_machine_without_needing_git() {
    let bench = Bench::new();
    bench.write(
        "etc/os-release",
        "NAME=\"Debian GNU/Linux\"\nPRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\n",
    );
    bench.write(
        "proc/sys/kernel/random/boot_id",
        "123e4567-e89b-12d3-a456-426614174000\n",
    );
    bench.route("uname -r", "6.12.48+deb13-amd64\n");
    bench.route("uptime -p", "up 3 days, 2 hours\n");
    let text = overview_section(bench.runner.as_ref(), &bench.paths, 1_796_000_000, "0.1.0");
    assert_eq!(
        text,
        "axiom: 0.1.0\ncreated: 2026-11-30T00:53:20Z\nos: Debian GNU/Linux 13 (trixie)\nkernel: 6.12.48+deb13-amd64\nuptime: up 3 days, 2 hours\nboot-id: 123e4567\n"
    );
}

#[test]
fn docker_is_optional() {
    let bench = Bench::new();
    assert_eq!(
        docker_section(bench.runner.as_ref(), false),
        "docker is not installed\n"
    );
    bench.route("docker version --format {{.Server.Version}}", "27.3.1\n");
    bench.route(
        "docker ps -a --format {{.Names}} {{.State}} {{.Status}}",
        "caddy running Up 2 days\n",
    );
    assert_eq!(
        docker_section(bench.runner.as_ref(), true),
        "server version: 27.3.1\n--- containers (name, state, status)\ncaddy running Up 2 days\n"
    );
}

#[test]
fn json_fields_and_values_with_several_words_are_removed() {
    let secrets = Redactor::new();
    for (input, expected) in [
        (
            r#"{"user":"x","password": "correct horse \"b\"","n":1}"#,
            r#"{"user":"x","password": "[REDACTED]","n":1}"#,
        ),
        (r#"{"api_key":12345678}"#, r#"{"api_key":"[REDACTED]"}"#),
        (
            r#"PASSWORD="two words" next=1"#,
            "PASSWORD=[REDACTED] next=1",
        ),
        (
            "db_password: correct horse battery",
            "db_password=[REDACTED]",
        ),
    ] {
        assert_eq!(redact(input, &secrets, &[]), expected, "{input}");
    }
}

#[test]
fn a_secret_at_the_cut_of_an_incident_file_is_gone_before_the_cut() {
    let bench = Bench::new();
    let secret = "s3cr3t-value-that-straddles";
    let text = format!("{}{secret}\n", "x".repeat(1490));
    bench.write("var/lib/axiom/incident-1.txt", &text);
    let secrets = Redactor::new();
    secrets.register(secret);
    let section = incidents_section(&bench.paths, &|t| redact(t, &secrets, &[]));
    assert!(!section.contains("s3cr3t"), "{section}");
    assert!(section.contains("[REDACTED]"), "{section}");
}
