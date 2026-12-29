use super::*;
use crate::testing::Bench;

fn run(b: &Bench) -> (Result<(), String>, String) {
    let facts = crate::record::Facts::none();
    let env = Env {
        paths: &b.paths,
        runner: b.runner.as_ref(),
        logger: &b.logger,
        notify: &b.notify,
        history: Some(&b.history),
        facts: &facts,
        now: NOW,
        zone: TimeZone::get("Europe/Berlin").unwrap(),
        nightly_run_id: None,
        aio: b.aio(),
    };
    let mut out = Vec::new();
    let result = check(&env, &mut out).map_err(|e| e.message().to_owned());
    (result, String::from_utf8(out).unwrap())
}

fn prepared() -> Bench {
    let b = Bench::new();
    b.route("docker info", "ok\n");
    b.route("docker compose version", "Docker Compose version v2\n");
    b
}

#[test]
fn everything_in_place_is_ok_and_a_missing_backup_is_only_a_note() {
    let b = prepared();
    let (result, text) = run(&b);
    assert_eq!(result, Ok(()), "{text}");
    assert!(text.contains("[ok]   docker: the daemon answers\n"));
    assert!(text.contains("[ok]   compose: docker compose is available\n"));
    assert!(text.contains("[ok]   rollback: every recorded old image is kept\n"));
    assert!(text.contains("[note] backup: No confirmed successful backup is recorded."));
}

#[test]
fn a_missing_compose_plugin_fails() {
    let b = prepared();
    b.route_exit("docker compose version", 1, "");
    let (result, text) = run(&b);
    assert_eq!(
        result,
        Err("1 precondition(s) of the updates are not met.".to_owned())
    );
    assert!(text.contains("[fail] compose: docker compose does not answer\n"));
}

#[test]
fn a_recorded_old_image_that_is_gone_fails() {
    let b = prepared();
    b.write(
        "var/lib/axiom/image-rollback.tsv",
        "cinny\tref\told\tnew\t2026-12-11\t\t\t\n",
    );
    b.route_exit("docker image inspect axiom-rollback/cinny:previous", 1, "");
    let (result, text) = run(&b);
    assert!(result.is_err());
    assert!(
        text.contains("[fail] rollback: the old image is gone for: cinny\n"),
        "{text}"
    );
}

#[test]
fn without_docker_nothing_else_is_checked() {
    let b = Bench::new();
    let (result, text) = run(&b);
    assert!(result.is_err());
    assert!(text.contains("[fail] docker: the daemon does not answer\n"));
    assert!(text.contains("[fail] compose: not checked (Docker is not reachable)\n"));
}
