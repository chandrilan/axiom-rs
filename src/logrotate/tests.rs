use super::*;
use crate::testing::Bench;
use flate2::read::GzDecoder;
use std::fs::File;
use std::io::Read;

fn gunzip(path: &Path) -> String {
    let mut text = String::new();
    GzDecoder::new(File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text
}

fn big(text: &str) -> String {
    text.repeat((usize::try_from(MAX_BYTES).unwrap() / text.len()) + 1)
}

#[test]
fn a_small_log_stays() {
    let bench = Bench::new();
    bench.write("var/log/axiom/axiom.log", "small\n");
    let outcome = rotate(&bench.paths, SystemTime::now());
    assert_eq!(outcome, Outcome::default());
    assert_eq!(bench.read("var/log/axiom/axiom.log"), "small\n");
}

#[test]
fn axiom_log_is_compressed_and_cut_so_open_writers_keep_their_file() {
    let bench = Bench::new();
    let text = big("line\n");
    bench.write("var/log/axiom/axiom.log", &text);
    let outcome = rotate(&bench.paths, SystemTime::now());
    assert_eq!(outcome.rotated, ["axiom.log"]);
    let log = bench.paths.log_dir().join("axiom.log");
    assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
    assert_eq!(gunzip(&generation(&log, 1)), text);
}

#[test]
fn cron_log_is_copied_and_cut_so_cron_keeps_its_file() {
    let bench = Bench::new();
    let text = big("cron\n");
    bench.write("var/log/axiom/cron.log", &text);
    let _ = rotate(&bench.paths, SystemTime::now());
    let log = bench.paths.log_dir().join("cron.log");
    assert_eq!(fs::metadata(&log).unwrap().len(), 0);
    assert_eq!(gunzip(&generation(&log, 1)), text);
}

#[test]
fn generations_move_up_and_the_thirty_first_is_dropped() {
    let bench = Bench::new();
    let log = bench.paths.log_dir().join("axiom.log");
    fs::create_dir_all(bench.paths.log_dir()).unwrap();
    for n in 1..=GENERATIONS {
        fs::write(generation(&log, n), format!("gen {n}")).unwrap();
    }
    bench.write("var/log/axiom/axiom.log", &big("new\n"));
    let _ = rotate(&bench.paths, SystemTime::now());
    assert_eq!(fs::read_to_string(generation(&log, 2)).unwrap(), "gen 1");
    assert_eq!(fs::read_to_string(generation(&log, 30)).unwrap(), "gen 29");
    assert!(!generation(&log, 31).exists());
    assert!(gunzip(&generation(&log, 1)).starts_with("new\n"));
}

#[test]
fn generations_older_than_thirty_days_go_even_without_growth() {
    let bench = Bench::new();
    let log = bench.paths.log_dir().join("axiom.log");
    fs::create_dir_all(bench.paths.log_dir()).unwrap();
    fs::write(generation(&log, 1), "recent").unwrap();
    fs::write(generation(&log, 2), "old").unwrap();
    let later = SystemTime::now() + MAX_AGE + Duration::from_mins(1);
    fs::File::options()
        .write(true)
        .open(generation(&log, 1))
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_hours(1))
        .unwrap();
    let outcome = rotate(&bench.paths, later);
    assert_eq!(outcome.removed, ["axiom.log.2.gz"]);
    assert!(generation(&log, 1).exists());
}

#[test]
fn a_held_rotation_lock_skips_the_rotation() {
    let bench = Bench::new();
    bench.write("var/log/axiom/axiom.log", &big("x\n"));
    let held = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(bench.paths.log_dir().join(".rotate.lock"))
        .unwrap();
    held.lock().unwrap();
    assert_eq!(rotate(&bench.paths, SystemTime::now()), Outcome::default());
    assert!(bench.paths.log_dir().join("axiom.log").exists());
}

#[test]
fn a_missing_log_directory_is_not_an_error() {
    let bench = Bench::new();
    assert_eq!(rotate(&bench.paths, SystemTime::now()), Outcome::default());
}

#[test]
fn lines_written_while_the_log_is_compressed_are_not_lost() {
    // V-196: the old code copied, compressed, synced and only then cut; every
    // line written in that time was gone.
    let bench = Bench::new();
    let text = big("line\n");
    bench.write("var/log/axiom/axiom.log", &text);
    let log = bench.paths.log_dir().join("axiom.log");
    let writer = log.clone();
    let late = move || {
        let mut file = OpenOptions::new().append(true).open(&writer).unwrap();
        file.write_all(b"late 1\nlate 2\n").unwrap();
    };
    shift_free_rotate(&log, &late);
    assert_eq!(fs::metadata(&log).unwrap().len(), 0);
    assert_eq!(
        gunzip(&generation(&log, 1)),
        format!("{text}late 1\nlate 2\n")
    );
}

fn shift_free_rotate(log: &Path, hook: &dyn Fn()) {
    rotate_one_with(log, hook).unwrap();
}

#[test]
fn a_copy_that_fails_moves_no_generation() {
    let bench = Bench::new();
    let text = big("line\n");
    bench.write("var/log/axiom/axiom.log", &text);
    bench.write("var/log/axiom/axiom.log.1.gz", "old");
    // The copy cannot be written, as on a full disk.
    bench.write("var/log/axiom/axiom.log.part/x", "");
    let log = bench.paths.log_dir().join("axiom.log");
    assert!(rotate_one(&log).is_err());
    assert_eq!(fs::read_to_string(generation(&log, 1)).unwrap(), "old");
    assert!(!generation(&log, 2).exists());
    assert_eq!(fs::read_to_string(&log).unwrap(), text);
}
