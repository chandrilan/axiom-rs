use super::*;
use jiff::civil::{date, datetime};

fn berlin() -> TimeZone {
    TimeZone::get("Europe/Berlin").unwrap()
}

fn expr(text: &str) -> Expr {
    parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn local(y: i16, mo: i8, d: i8, h: i8, mi: i8) -> DateTime {
    datetime(y, mo, d, h, mi, 0, 0)
}

fn texts(slots: &[DateTime]) -> Vec<String> {
    slots
        .iter()
        .map(|s| format!("{:02}:{:02}", s.hour(), s.minute()))
        .collect()
}

// ---- parsing ----------------------------------------------------------

#[test]
fn every_documented_example_parses() {
    for text in [
        "03:00",
        "3:00",
        "sun 06:00",
        "mon,thu 22:15",
        "weekdays 07:30",
        "weekends 09:00",
        "day 1,15 07:00 jan,jul",
        "day 1 07:00",
        "every 10m at :05",
        "every 6h at :30",
        "every 5m",
        "every 24h",
        "off",
        "06:00; 18:00",
        "  SUN 06:00  ",
    ] {
        assert!(parse(text).is_ok(), "{text}");
    }
    assert_eq!(parse("OFF").unwrap(), Expr::Off);
}

#[test]
fn invalid_expressions_are_rejected_with_the_allowed_forms() {
    for text in [
        "",
        "25:00",
        "03:60",
        "03:5",
        "noon",
        "someday 06:00",
        "day 0 07:00",
        "day 29 07:00",
        "day 1 07:00 foo",
        "every 0m",
        "every 721m",
        "every 25h",
        "every 10x",
        "every 10m at :10",
        "every 10m at 05",
        "every 6h at :60",
        "06:00;;18:00",
        "06:00; off",
        "06:00;",
        "sun",
        "sun mon 06:00",
    ] {
        let err = parse(text).unwrap_err();
        assert!(err.contains("Allowed:"), "{text}: {err}");
    }
}

#[test]
fn catchup_windows() {
    assert_eq!(Catchup::parse("0").unwrap(), Catchup::Zero);
    assert_eq!(Catchup::parse("2h").unwrap(), Catchup::Hours(2));
    assert_eq!(Catchup::parse("999D").unwrap(), Catchup::Days(999));
    assert_eq!(Catchup::parse("any").unwrap(), Catchup::Any);
    for bad in ["", "0h", "1000d", "3x", "h", "-1d"] {
        assert!(Catchup::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(Catchup::Zero.seconds(), Some(59));
    assert_eq!(Catchup::Hours(2).seconds(), Some(7200));
    assert_eq!(Catchup::Any.seconds(), None);
}

// ---- slots ------------------------------------------------------------

#[test]
fn daily_slots_before_and_after() {
    let e = expr("03:00");
    let now = local(2026, 12, 10, 12, 0);
    assert_eq!(previous_slot(&e, now), Some(local(2026, 12, 10, 3, 0)));
    assert_eq!(next_slot(&e, now), Some(local(2026, 12, 11, 3, 0)));
    let at_slot = local(2026, 12, 10, 3, 0);
    assert_eq!(
        previous_slot(&e, at_slot),
        Some(at_slot),
        "slot time itself counts"
    );
    assert_eq!(next_slot(&e, at_slot), Some(local(2026, 12, 11, 3, 0)));
}

#[test]
fn weekly_slots_use_the_right_weekday() {
    // 2026-12-10 is a Thursday.
    let e = expr("sun 06:00");
    let now = local(2026, 12, 10, 12, 0);
    assert_eq!(previous_slot(&e, now), Some(local(2026, 12, 6, 6, 0)));
    assert_eq!(next_slot(&e, now), Some(local(2026, 12, 13, 6, 0)));

    let e = expr("weekdays 07:30");
    assert_eq!(
        next_slot(&e, local(2026, 12, 11, 8, 0)),
        Some(local(2026, 12, 14, 7, 30))
    );
    let e = expr("weekends 09:00");
    assert_eq!(next_slot(&e, now), Some(local(2026, 12, 12, 9, 0)));
}

#[test]
fn monthly_slots_respect_days_and_months() {
    let e = expr("day 1 07:00 jan,apr,jul,oct");
    let now = local(2026, 12, 10, 12, 0);
    assert_eq!(previous_slot(&e, now), Some(local(2026, 10, 1, 7, 0)));
    assert_eq!(next_slot(&e, now), Some(local(2027, 1, 1, 7, 0)));
    let e = expr("day 1,15 07:00");
    assert_eq!(next_slot(&e, now), Some(local(2026, 12, 15, 7, 0)));
}

#[test]
fn every_n_minutes_counts_from_midnight_with_an_offset() {
    let e = expr("every 10m at :03");
    let Expr::Clauses(_) = &e else { panic!() };
    let slots = slots_on(&e, date(2026, 12, 10));
    assert_eq!(slots.len(), 144);
    assert_eq!(texts(&slots)[..3], ["00:03", "00:13", "00:23"]);
    assert_eq!(texts(&slots).last().unwrap(), "23:53");
    assert!(e.is_every());

    let slots = slots_on(&expr("every 6h at :30"), date(2026, 12, 10));
    assert_eq!(texts(&slots), ["00:30", "06:30", "12:30", "18:30"]);

    let slots = slots_on(&expr("every 5m"), date(2026, 12, 10));
    assert_eq!(slots.len(), 288);
    // The count restarts at midnight even if 7m does not divide the day.
    let slots = slots_on(&expr("every 7m"), date(2026, 12, 10));
    assert_eq!(texts(&slots)[0], "00:00");
    assert_eq!(texts(&slots).last().unwrap(), "23:55");
}

#[test]
fn several_clauses_are_merged_and_sorted() {
    let e = expr("18:00; 06:00");
    let now = local(2026, 12, 10, 12, 0);
    assert_eq!(previous_slot(&e, now), Some(local(2026, 12, 10, 6, 0)));
    assert_eq!(next_slot(&e, now), Some(local(2026, 12, 10, 18, 0)));
    assert!(!e.is_every());
}

#[test]
fn off_has_no_slots() {
    assert_eq!(previous_slot(&Expr::Off, local(2026, 1, 1, 0, 0)), None);
    assert_eq!(next_slot(&Expr::Off, local(2026, 1, 1, 0, 0)), None);
}

#[test]
fn the_search_crosses_year_boundaries() {
    let e = expr("day 1 07:00 jan");
    assert_eq!(
        previous_slot(&e, local(2026, 12, 31, 23, 59)),
        Some(local(2026, 1, 1, 7, 0))
    );
}

// ---- slots and daylight saving time -----------------------------------

#[test]
fn a_normal_slot_maps_to_its_instant() {
    let slot = Slot::from_local(&berlin(), local(2026, 12, 10, 3, 0)).unwrap();
    assert_eq!(slot.text, "2026-12-10T03:00");
    // 03:00 CET = 02:00 UTC
    assert_eq!(
        slot.epoch,
        "2026-12-10T02:00:00Z"
            .parse::<Timestamp>()
            .unwrap()
            .as_second()
    );
}

#[test]
fn a_slot_in_the_spring_gap_counts_from_the_first_minute_after_it() {
    // 2027-03-28: 02:00 CET jumps to 03:00 CEST. 02:30 does not exist.
    let slot = Slot::from_local(&berlin(), local(2027, 3, 28, 2, 30)).unwrap();
    assert_eq!(slot.text, "2027-03-28T02:30");
    let transition = "2027-03-28T01:00:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .as_second();
    assert_eq!(slot.epoch, transition);
}

#[test]
fn a_repeated_autumn_slot_counts_at_its_first_occurrence() {
    // 2027-10-31: 03:00 CEST falls back to 02:00 CET; 02:30 happens twice.
    let slot = Slot::from_local(&berlin(), local(2027, 10, 31, 2, 30)).unwrap();
    let first = "2027-10-31T00:30:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .as_second();
    assert_eq!(slot.epoch, first);
}

#[test]
fn the_current_slot_after_the_gap_is_the_skipped_one() {
    let now = "2027-03-28T01:00:30Z".parse::<Timestamp>().unwrap(); // 03:00:30 CEST
    let slot = current_slot(&expr("02:30"), &berlin(), now)
        .unwrap()
        .unwrap();
    assert_eq!(slot.text, "2027-03-28T02:30");
    assert_eq!(now.as_second() - slot.epoch, 30, "30 s late, not 1 h");
}

#[test]
fn the_second_pass_of_the_repeated_autumn_hour_gets_its_own_slot_text() {
    let first = "2027-10-31T00:45:00Z".parse::<Timestamp>().unwrap(); // 02:45 CEST
    let second = "2027-10-31T01:45:00Z".parse::<Timestamp>().unwrap(); // 02:45 CET
    let a = current_slot(&expr("02:30"), &berlin(), first)
        .unwrap()
        .unwrap();
    let b = current_slot(&expr("02:30"), &berlin(), second)
        .unwrap()
        .unwrap();
    assert_eq!(a.text, "2027-10-31T02:30");
    assert_eq!(b.text, "2027-10-31T02:30#2");
    assert_eq!(b.epoch - a.epoch, 3600, "the second pass is an hour later");
    assert_eq!(base_text(&b.text), a.text);
    // Just before the second pass the slot is still the first one.
    let between = "2027-10-31T00:59:00Z".parse::<Timestamp>().unwrap(); // 02:59 CEST
    let c = current_slot(&expr("02:30"), &berlin(), between)
        .unwrap()
        .unwrap();
    assert_eq!(c.text, a.text);
}

/// Plays the night of the autumn change minute by minute: what the tick
/// would start. `last` is the state after each decision, as the tick keeps it.
fn autumn_night(text: &str, catchup: Catchup) -> Vec<String> {
    let tz = berlin();
    let e = expr(text);
    // 2026-10-25, 02:00 CEST is 00:00 UTC; begin 10 minutes before.
    let start = "2026-10-25T00:00:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .as_second()
        - 600;
    let mut entry: Option<Entry> = None;
    let mut log = Vec::new();
    for minute in 0..200 {
        let now = start + minute * 60;
        let ts = Timestamp::from_second(now).unwrap();
        let current = current_slot(&e, &tz, ts).unwrap();
        let decision = decide(&Facts {
            entry: entry.as_ref(),
            slot: current.as_ref(),
            every: e.is_every(),
            catchup,
            now,
            busy: false,
        });
        let Some(slot) = current else { continue };
        let keep = |entry: &mut Option<Entry>, started: bool| {
            let last_start = if started {
                now
            } else {
                entry.as_ref().map_or(0, |x| x.last_start)
            };
            *entry = Some(Entry {
                last_slot: slot.text.clone(),
                last_slot_epoch: slot.epoch,
                last_start,
                pause_until: 0,
            });
        };
        match decision {
            Decision::First => keep(&mut entry, false),
            Decision::Due => {
                log.push(format!("{} {}", tz.to_datetime(ts), slot.text));
                keep(&mut entry, true);
            }
            Decision::Missed { .. } => {
                log.push(format!("MISSED {}", slot.text));
                keep(&mut entry, false);
            }
            _ => {}
        }
    }
    log
}

#[test]
fn every_jobs_run_through_the_whole_repeated_autumn_hour() {
    let log = autumn_night("every 5m", Catchup::Zero);
    assert!(!log.iter().any(|l| l.starts_with("MISSED")), "{log:?}");
    // 02:00-02:55 CEST, 02:00-02:55 CET: 24 starts, none lost, none doubled.
    let in_hours = log.iter().filter(|l| l.contains("T02:")).count();
    assert_eq!(in_hours, 24, "{log:?}");
    assert_eq!(log.iter().filter(|l| l.ends_with("#2")).count(), 12);
}

#[test]
fn an_hourly_every_job_runs_in_both_passes() {
    let log = autumn_night("every 1h", Catchup::Zero);
    let at_two: Vec<_> = log.iter().filter(|l| l.contains("T02:00")).collect();
    assert_eq!(at_two.len(), 2, "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("MISSED")), "{log:?}");
}

#[test]
fn a_daily_job_in_the_repeated_hour_runs_once() {
    // The first sight remembers yesterday's slot; today's 02:30 CEST starts
    // the job, the second 02:30 (CET, `#2`) does not.
    let log = autumn_night("02:30", Catchup::Hours(2));
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].ends_with("T02:30"), "{log:?}");
}

// ---- decisions ---------------------------------------------------------

fn slot(text: &str, epoch: i64) -> Slot {
    Slot {
        text: text.to_owned(),
        epoch,
    }
}

fn entry(last_slot: &str, last_slot_epoch: i64, last_start: i64) -> Entry {
    Entry {
        last_slot: last_slot.to_owned(),
        last_slot_epoch,
        last_start,
        pause_until: 0,
    }
}

fn facts<'a>(entry: Option<&'a Entry>, slot: Option<&'a Slot>, now: i64) -> Facts<'a> {
    Facts {
        entry,
        slot,
        every: false,
        catchup: Catchup::Hours(2),
        now,
        busy: false,
    }
}

const T: i64 = 1_800_000_000;

#[test]
fn an_off_job_does_nothing() {
    assert_eq!(decide(&facts(None, None, T)), Decision::None);
}

#[test]
fn the_first_sight_of_a_job_only_remembers_the_slot() {
    let s = slot("2026-12-10T03:00", T - 60);
    assert_eq!(decide(&facts(None, Some(&s), T)), Decision::First);
}

#[test]
fn an_already_processed_slot_does_nothing() {
    let s = slot("2026-12-10T03:00", T - 60);
    let e = entry("2026-12-10T03:00", T - 60, T - 60);
    assert_eq!(decide(&facts(Some(&e), Some(&s), T)), Decision::None);
}

#[test]
fn a_new_slot_in_time_is_due() {
    let s = slot("2026-12-11T03:00", T - 30);
    let e = entry("2026-12-10T03:00", T - 86_430, T - 86_430);
    assert_eq!(decide(&facts(Some(&e), Some(&s), T)), Decision::Due);
}

#[test]
fn a_new_slot_beyond_the_catch_up_window_is_missed() {
    let s = slot("2026-12-11T03:00", T - 3 * 3600);
    let e = entry("2026-12-10T03:00", T - 90_000, T - 90_000);
    assert_eq!(
        decide(&facts(Some(&e), Some(&s), T)),
        Decision::Missed {
            late: 3 * 3600,
            window: 2 * 3600
        }
    );
}

#[test]
fn catch_up_zero_allows_only_the_slots_own_minute() {
    let e = entry("2026-12-10T03:00", T - 90_000, T - 90_000);
    let in_minute = slot("2026-12-11T03:00", T - 59);
    let mut f = facts(Some(&e), Some(&in_minute), T);
    f.catchup = Catchup::Zero;
    assert_eq!(decide(&f), Decision::Due);
    let late = slot("2026-12-11T03:00", T - 60);
    let mut f = facts(Some(&e), Some(&late), T);
    f.catchup = Catchup::Zero;
    assert!(matches!(decide(&f), Decision::Missed { .. }));
}

#[test]
fn any_catch_up_window_never_misses() {
    let e = entry("2026-12-10T03:00", 0, 0);
    let s = slot("2026-12-11T03:00", 1);
    let mut f = facts(Some(&e), Some(&s), T);
    f.catchup = Catchup::Any;
    assert_eq!(decide(&f), Decision::Due);
}

#[test]
fn a_paused_job_is_not_started_but_the_slot_is_consumed() {
    let s = slot("2026-12-11T03:00", T - 10);
    let mut e = entry("2026-12-10T03:00", T - 86_400, T - 86_400);
    e.pause_until = T + 600;
    assert_eq!(decide(&facts(Some(&e), Some(&s), T)), Decision::Paused);
    e.pause_until = T;
    assert_eq!(
        decide(&facts(Some(&e), Some(&s), T)),
        Decision::Due,
        "pause is over at its end"
    );
}

#[test]
fn a_busy_job_is_skipped() {
    let s = slot("2026-12-11T03:00", T - 10);
    let e = entry("2026-12-10T03:00", T - 86_400, T - 86_400);
    let mut f = facts(Some(&e), Some(&s), T);
    f.busy = true;
    assert_eq!(decide(&f), Decision::Busy);
}

#[test]
fn pause_wins_over_missed_and_missed_wins_over_busy() {
    let s = slot("2026-12-11T03:00", T - 10 * 3600);
    let mut e = entry("2026-12-10T03:00", T - 86_400, T - 86_400);
    e.pause_until = T + 60;
    let mut f = facts(Some(&e), Some(&s), T);
    f.busy = true;
    assert_eq!(decide(&f), Decision::Paused);
    e.pause_until = 0;
    let mut f = facts(Some(&e), Some(&s), T);
    f.busy = true;
    assert!(matches!(decide(&f), Decision::Missed { .. }));
}

#[test]
fn stored_times_far_in_the_future_reset_the_clock() {
    let s = slot("2026-12-11T03:00", T - 10);
    let e = entry("2026-12-10T03:00", T, T + 2 * 86_400);
    assert_eq!(decide(&facts(Some(&e), Some(&s), T)), Decision::ClockReset);
    let e = entry("2026-12-10T03:00", T + 2 * 86_400, T);
    assert_eq!(decide(&facts(Some(&e), Some(&s), T)), Decision::ClockReset);
}

#[test]
fn a_last_start_slightly_in_the_future_starts_nothing() {
    let s = slot("2026-12-11T03:00", T - 10);
    let e = entry("2026-12-10T03:00", T - 3600, T + 3600);
    assert_eq!(
        decide(&facts(Some(&e), Some(&s), T)),
        Decision::ClockBackwards
    );
}

#[test]
fn a_daily_job_needs_a_later_slot_so_the_repeated_hour_runs_once() {
    let e = entry("2027-10-31T02:30", T - 3600, T - 3600);
    let earlier_text = slot("2027-10-31T02:15", T - 10);
    assert_eq!(
        decide(&facts(Some(&e), Some(&earlier_text), T)),
        Decision::None
    );
    let mut every = facts(Some(&e), Some(&earlier_text), T);
    every.every = true;
    assert_eq!(
        decide(&every),
        Decision::Due,
        "'every' jobs start at every slot change"
    );
}

#[test]
fn the_last_day_of_the_month_is_a_valid_day() {
    let e = expr("day last 03:00");
    assert_eq!(
        texts(&[next_slot(&e, local(2027, 2, 10, 0, 0)).unwrap()]),
        texts(&[local(2027, 2, 28, 3, 0)])
    );
    assert_eq!(
        texts(&[next_slot(&e, local(2028, 2, 10, 0, 0)).unwrap()]),
        texts(&[local(2028, 2, 29, 3, 0)])
    );
    assert_eq!(
        texts(&[next_slot(&e, local(2027, 4, 30, 4, 0)).unwrap()]),
        texts(&[local(2027, 5, 31, 3, 0)])
    );
}

#[test]
fn an_interval_that_does_not_divide_the_day_is_noted_not_refused() {
    assert!(expr("every 6h at :30").warnings().is_empty());
    assert!(expr("03:00").warnings().is_empty());
    assert_eq!(
        expr("every 5h").warnings(),
        [
            "Every 5 h does not divide the day: the count restarts at midnight, so the gap before midnight is 4 h instead."
        ]
    );
    assert_eq!(
        expr("every 7h; 03:00").warnings(),
        [
            "Every 7 h does not divide the day: the count restarts at midnight, so the gap before midnight is 3 h instead."
        ]
    );
}

#[test]
fn an_every_job_never_goes_back_in_the_repeated_hour() {
    for (text, ran, later) in [
        // 02:30 CEST ran; in the second pass 00:30 is the last local slot.
        (
            "every 2h at :30",
            "2026-10-25T00:30:00Z",
            "2026-10-25T01:10:00Z",
        ),
        ("every 45m", "2026-10-25T00:20:00Z", "2026-10-25T01:05:00Z"),
    ] {
        let expr = expr(text);
        let at = |now: &str| {
            current_slot(&expr, &berlin(), now.parse().unwrap())
                .unwrap()
                .unwrap()
        };
        let (last, slot) = (at(ran), at(later));
        let entry = entry(&last.text, last.epoch, last.epoch);
        let decision = decide(&Facts {
            entry: Some(&entry),
            slot: Some(&slot),
            every: true,
            catchup: Catchup::Any,
            now: later.parse::<Timestamp>().unwrap().as_second(),
            busy: false,
        });
        assert_eq!(decision, Decision::None, "{text}: {}", slot.text);
    }
}
