//! Schedule expressions, slots and the tick decision.
//!
//! Everything here is pure: expressions are parsed, slots are computed from
//! a time zone and a clock value, and [`decide`] turns the facts about one
//! job into one [`Decision`]. Reading and writing the schedule files and
//! starting jobs belong to the tick itself.

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Timestamp, civil::Weekday};

/// Accepted forms, shown in error messages.
pub const EXAMPLES: &str = "03:00 | sun 06:00 | mon,thu 22:15 | weekdays 07:30 | day 1,15 07:00 jan,jul | day last 03:00 | every 10m at :05 | every 6h at :30 | off (several times: 06:00; 18:00)";

/// How far back or forward slots are searched (covers "day 29-31 free"
/// monthly schedules and yearly gaps with margin).
const SEARCH_DAYS: i32 = 400;

/// A time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Clock {
    hour: i8,
    minute: i8,
}

/// One clause of an expression.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Clause {
    Daily(Clock),
    /// Bit 0 = Monday … bit 6 = Sunday.
    Weekly {
        days: u8,
        at: Clock,
    },
    /// `days`: bit n = day n (1–28), bit 0 = the last day of the month; `months`: bit 0 = January.
    Monthly {
        days: u32,
        months: u16,
        at: Clock,
    },
    /// Every `step` minutes from midnight plus `offset` minutes.
    Every {
        step: u32,
        offset: u32,
    },
}

/// A parsed schedule expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// The job never runs.
    Off,
    /// One or more clauses; the job runs at the union of their slots.
    Clauses(Vec<ClauseSet>),
}

/// Wrapper keeping [`Clause`] private.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClauseSet(Clause);

impl Expr {
    /// Notes on a valid expression that does not behave as one might
    /// expect: an interval that does not divide the day restarts at
    /// midnight, so one gap each day is shorter than the others.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        let Self::Clauses(clauses) = self else {
            return Vec::new();
        };
        let mut notes = Vec::new();
        for clause in clauses {
            if let Clause::Every { step, offset } = clause.0
                && (24 * 60) % step != 0
            {
                let last = (offset..24 * 60)
                    .step_by(step as usize)
                    .next_back()
                    .unwrap_or(offset);
                let gap = 24 * 60 - last + offset;
                notes.push(format!(
                    "Every {} does not divide the day: the count restarts at midnight, so the gap before midnight is {} instead.",
                    if step % 60 == 0 {
                        format!("{} h", step / 60)
                    } else {
                        format!("{step} min")
                    },
                    if gap % 60 == 0 {
                        format!("{} h", gap / 60)
                    } else {
                        format!("{gap} min")
                    }
                ));
            }
        }
        notes
    }

    /// True if all clauses are "every N" clauses (such jobs start at every
    /// slot change; others only at slots later than the last one).
    #[must_use]
    pub fn is_every(&self) -> bool {
        match self {
            Self::Off => false,
            Self::Clauses(clauses) => clauses.iter().all(|c| matches!(c.0, Clause::Every { .. })),
        }
    }
}

fn bad(what: &str) -> String {
    format!("{what}. Allowed: {EXAMPLES}")
}

/// Parses a schedule expression (case-insensitive).
///
/// # Errors
/// Returns a message that names the problem and lists the allowed forms.
pub fn parse(text: &str) -> Result<Expr, String> {
    let text = text.trim().to_ascii_lowercase();
    if text == "off" {
        return Ok(Expr::Off);
    }
    if text.is_empty() {
        return Err(bad("The schedule is empty"));
    }
    let mut clauses = Vec::new();
    for part in text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            return Err(bad("A clause is empty"));
        }
        if part == "off" {
            return Err(bad("'off' must stand alone"));
        }
        clauses.push(ClauseSet(parse_clause(part)?));
    }
    Ok(Expr::Clauses(clauses))
}

fn parse_clause(part: &str) -> Result<Clause, String> {
    let words: Vec<&str> = part.split_whitespace().collect();
    match words.as_slice() {
        ["every", rest @ ..] => parse_every(rest),
        ["day", days, time] => Ok(Clause::Monthly {
            days: parse_month_days(days)?,
            months: 0x0FFF,
            at: parse_clock(time)?,
        }),
        ["day", days, time, months] => Ok(Clause::Monthly {
            days: parse_month_days(days)?,
            months: parse_months(months)?,
            at: parse_clock(time)?,
        }),
        [time] => Ok(Clause::Daily(parse_clock(time)?)),
        [days, time] => Ok(Clause::Weekly {
            days: parse_weekdays(days)?,
            at: parse_clock(time)?,
        }),
        _ => Err(bad(&format!("Cannot understand '{part}'"))),
    }
}

fn parse_clock(text: &str) -> Result<Clock, String> {
    let (hour, minute) = text
        .split_once(':')
        .ok_or_else(|| bad(&format!("'{text}' is not a time")))?;
    let all_digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if !all_digits(hour) || hour.len() > 2 || !all_digits(minute) || minute.len() != 2 {
        return Err(bad(&format!("'{text}' is not a time (HH:MM)")));
    }
    let hour: i8 = hour.parse().map_err(|_| bad("Invalid hour"))?;
    let minute: i8 = minute.parse().map_err(|_| bad("Invalid minute"))?;
    if hour > 23 || minute > 59 {
        return Err(bad(&format!("'{text}' is out of range (00:00-23:59)")));
    }
    Ok(Clock { hour, minute })
}

fn parse_weekdays(text: &str) -> Result<u8, String> {
    let mut mask = 0u8;
    for word in text.split(',') {
        mask |= match word {
            "mon" => 0b000_0001,
            "tue" => 0b000_0010,
            "wed" => 0b000_0100,
            "thu" => 0b000_1000,
            "fri" => 0b001_0000,
            "sat" => 0b010_0000,
            "sun" => 0b100_0000,
            "weekdays" => 0b001_1111,
            "weekends" => 0b110_0000,
            _ => return Err(bad(&format!("'{word}' is not a weekday"))),
        };
    }
    Ok(mask)
}

fn parse_month_days(text: &str) -> Result<u32, String> {
    let mut mask = 0u32;
    for word in text.split(',') {
        if word == "last" {
            mask |= 1;
            continue;
        }
        let day: u32 = word
            .parse()
            .ok()
            .filter(|d| (1..=28).contains(d))
            .ok_or_else(|| {
                bad(&format!(
                    "'{word}' is not a day of the month (1-28 or last)"
                ))
            })?;
        mask |= 1 << day;
    }
    Ok(mask)
}

fn parse_months(text: &str) -> Result<u16, String> {
    const NAMES: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let mut mask = 0u16;
    for word in text.split(',') {
        let index = NAMES
            .iter()
            .position(|name| name == &word)
            .ok_or_else(|| bad(&format!("'{word}' is not a month")))?;
        mask |= 1 << index;
    }
    Ok(mask)
}

fn parse_every(words: &[&str]) -> Result<Clause, String> {
    let (interval, at) = match words {
        [interval] => (*interval, None),
        [interval, "at", at] => (*interval, Some(*at)),
        _ => return Err(bad("'every' needs N[m|h] and optionally 'at :MM'")),
    };
    let (digits, unit) = crate::plain::split_last(interval);
    let count: u32 = digits
        .parse()
        .map_err(|_| bad(&format!("'{interval}' is not an interval (e.g. 10m or 6h)")))?;
    let (step, offset_limit) = match unit {
        "m" if (1..=720).contains(&count) => (count, count),
        "h" if (1..=24).contains(&count) => (count * 60, 60),
        "m" => return Err(bad("Minute intervals must be 1-720")),
        "h" => return Err(bad("Hour intervals must be 1-24")),
        _ => return Err(bad(&format!("'{interval}' needs the unit m or h"))),
    };
    let offset = match at {
        None => 0,
        Some(at) => {
            let minutes = at
                .strip_prefix(':')
                .filter(|m| m.len() == 2 && m.chars().all(|c| c.is_ascii_digit()))
                .and_then(|m| m.parse::<u32>().ok())
                .ok_or_else(|| bad(&format!("'{at}' is not a minute offset (:MM)")))?;
            if minutes >= offset_limit {
                return Err(bad(&format!(
                    "The offset '{at}' must be smaller than the interval"
                )));
            }
            minutes
        }
    };
    Ok(Clause::Every { step, offset })
}

/// How late a missed slot may still be started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Catchup {
    /// Only within its own minute.
    Zero,
    Hours(u32),
    Days(u32),
    Any,
}

impl Catchup {
    /// Parses `0`, `<N>h`, `<N>d` (1–999) or `any`.
    ///
    /// # Errors
    /// Returns a message naming the allowed forms.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim().to_ascii_lowercase();
        let err = || "The catch-up window must be 0, <N>h, <N>d (1-999) or any".to_owned();
        match text.as_str() {
            "0" => return Ok(Self::Zero),
            "any" => return Ok(Self::Any),
            _ => {}
        }
        let (digits, unit) = crate::plain::split_last(&text);
        // `[1-9][0-9]{0,2}` as in the Bash version: no sign, no leading zero.
        let n = crate::plain::positive(digits, 3)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(err)?;
        match unit {
            "h" => Ok(Self::Hours(n)),
            "d" => Ok(Self::Days(n)),
            _ => Err(err()),
        }
    }

    /// The window in seconds; `None` means unlimited.
    #[must_use]
    pub fn seconds(self) -> Option<i64> {
        match self {
            Self::Zero => Some(59),
            Self::Hours(n) => Some(i64::from(n) * 3600),
            Self::Days(n) => Some(i64::from(n) * 86_400),
            Self::Any => None,
        }
    }
}

fn clause_slots(clause: &Clause, date: Date) -> Vec<DateTime> {
    let at = |hour: i8, minute: i8| date.at(hour, minute, 0, 0);
    match clause {
        Clause::Daily(clock) => vec![at(clock.hour, clock.minute)],
        Clause::Weekly { days, at: clock } => {
            let weekday: Weekday = date.weekday();
            let bit = 1u8 << (weekday.to_monday_zero_offset());
            if days & bit != 0 {
                vec![at(clock.hour, clock.minute)]
            } else {
                Vec::new()
            }
        }
        Clause::Monthly {
            days,
            months,
            at: clock,
        } => {
            let last = date.day() == date.days_in_month();
            let day_ok = days & (1 << u32::try_from(date.day()).unwrap_or(0)) != 0
                || (last && days & 1 != 0);
            let month_ok = months & (1 << (date.month() - 1)) != 0;
            if day_ok && month_ok {
                vec![at(clock.hour, clock.minute)]
            } else {
                Vec::new()
            }
        }
        Clause::Every { step, offset } => {
            let mut slots = Vec::new();
            let mut minute = *offset;
            while minute < 24 * 60 {
                let hour = i8::try_from(minute / 60).unwrap_or(0);
                let min = i8::try_from(minute % 60).unwrap_or(0);
                slots.push(at(hour, min));
                minute += step;
            }
            slots
        }
    }
}

fn slots_on(expr: &Expr, date: Date) -> Vec<DateTime> {
    let Expr::Clauses(clauses) = expr else {
        return Vec::new();
    };
    let mut slots: Vec<DateTime> = clauses
        .iter()
        .flat_map(|c| clause_slots(&c.0, date))
        .collect();
    slots.sort();
    slots.dedup();
    slots
}

/// The latest slot at or before `now` (local civil time).
#[must_use]
pub fn previous_slot(expr: &Expr, now: DateTime) -> Option<DateTime> {
    let mut date = now.date();
    for _ in 0..SEARCH_DAYS {
        if let Some(found) = slots_on(expr, date).into_iter().rev().find(|s| *s <= now) {
            return Some(found);
        }
        date = date.yesterday().ok()?;
    }
    None
}

/// The earliest slot after `now` (local civil time).
#[must_use]
pub fn next_slot(expr: &Expr, now: DateTime) -> Option<DateTime> {
    let mut date = now.date();
    for _ in 0..SEARCH_DAYS {
        if let Some(found) = slots_on(expr, date).into_iter().find(|s| *s > now) {
            return Some(found);
        }
        date = date.tomorrow().ok()?;
    }
    None
}

/// A slot as stored: text `YYYY-MM-DDTHH:MM` and its instant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub text: String,
    /// Seconds since the Unix epoch.
    pub epoch: i64,
}

/// Suffix of the slot text in the second pass of a repeated local hour
/// (autumn): `2026-10-25T02:00#2`. Without it the same text would name two
/// different instants.
const SECOND_PASS: &str = "#2";

/// The slot text without the second-pass suffix: the local time alone.
#[must_use]
pub fn base_text(text: &str) -> &str {
    text.strip_suffix(SECOND_PASS).unwrap_or(text)
}

impl Slot {
    /// Builds a slot from a local time, with the first occurrence of a
    /// repeated time. A time that does not exist (DST gap) counts from the
    /// first local minute after the gap.
    ///
    /// # Errors
    /// Fails if the time zone cannot convert the time at all.
    pub fn from_local(tz: &TimeZone, local: DateTime) -> Result<Self, String> {
        Self::build(tz, local, None)
    }

    /// Like [`Slot::from_local`], but a repeated local time counts at the
    /// pass that `now` is in: once the second pass has begun, the slot is
    /// the second one (text with the suffix `#2`, instant an hour later).
    ///
    /// # Errors
    /// Fails if the time zone cannot convert the time at all.
    pub fn from_local_at(tz: &TimeZone, local: DateTime, now: Timestamp) -> Result<Self, String> {
        Self::build(tz, local, Some(now))
    }

    fn build(tz: &TimeZone, local: DateTime, now: Option<Timestamp>) -> Result<Self, String> {
        let mut text = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}",
            local.year(),
            local.month(),
            local.day(),
            local.hour(),
            local.minute()
        );
        let ambiguous = tz.to_ambiguous_timestamp(local);
        let timestamp = match ambiguous.offset() {
            jiff::tz::AmbiguousOffset::Gap { .. } => {
                let shifted = ambiguous.compatible().map_err(|e| e.to_string())?;
                // `compatible` moves forward by the gap length; the slot
                // counts from the transition itself.
                tz.preceding(shifted)
                    .next()
                    .map_or(shifted, |t| t.timestamp())
            }
            jiff::tz::AmbiguousOffset::Fold { .. } => {
                let later = ambiguous.later().map_err(|e| e.to_string())?;
                if now.is_some_and(|now| later <= now) {
                    text.push_str(SECOND_PASS);
                    later
                } else {
                    ambiguous.earlier().map_err(|e| e.to_string())?
                }
            }
            jiff::tz::AmbiguousOffset::Unambiguous { .. } => {
                ambiguous.earlier().map_err(|e| e.to_string())?
            }
        };
        Ok(Self {
            text,
            epoch: timestamp.as_second(),
        })
    }
}

/// The slot that is current at `now` (the latest one not after it).
///
/// # Errors
/// Fails if a slot cannot be converted to an instant.
pub fn current_slot(expr: &Expr, tz: &TimeZone, now: Timestamp) -> Result<Option<Slot>, String> {
    let local = tz.to_datetime(now);
    previous_slot(expr, local)
        .map(|slot| Slot::from_local_at(tz, slot, now))
        .transpose()
}

/// What is stored about a job's last processing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Text of the last processed slot.
    pub last_slot: String,
    /// Epoch of that slot.
    pub last_slot_epoch: i64,
    /// Epoch of the last start.
    pub last_start: i64,
    /// Epoch until which the job is paused (0 = not paused).
    pub pause_until: i64,
}

/// Everything [`decide`] needs for one job.
#[derive(Clone, Debug)]
pub struct Facts<'a> {
    pub entry: Option<&'a Entry>,
    /// The current slot, `None` if the job is off or has no slot yet.
    pub slot: Option<&'a Slot>,
    /// "every" jobs start at every slot change; others only at a later slot.
    pub every: bool,
    pub catchup: Catchup,
    pub now: i64,
    /// The job's own lock is held (it is still running).
    pub busy: bool,
}

/// The tick's decision for one job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to do (off, or the slot was already processed).
    None,
    /// No entry yet: remember the slot, start nothing.
    First,
    /// The stored times are far in the future: warn, start counting anew.
    ClockReset,
    /// The last start lies in the future: start nothing.
    ClockBackwards,
    /// A new slot, but the job is paused.
    Paused,
    /// A new slot that is too late to be started.
    Missed { late: i64, window: i64 },
    /// A new slot while the previous run is still going.
    Busy,
    /// Start the job.
    Due,
}

/// One day in seconds, the tolerance for clock jumps.
const DAY: i64 = 86_400;

/// Decides what the tick does for one job.
#[must_use]
pub fn decide(facts: &Facts<'_>) -> Decision {
    let Some(slot) = facts.slot else {
        return Decision::None;
    };
    let Some(entry) = facts.entry else {
        return Decision::First;
    };
    if slot.text == entry.last_slot {
        return Decision::None;
    }
    if entry.last_slot_epoch > facts.now + DAY || entry.last_start > facts.now + DAY {
        return Decision::ClockReset;
    }
    if entry.last_start > facts.now {
        return Decision::ClockBackwards;
    }
    // Daily and weekly jobs need a *later* local time, so a repeated hour in
    // autumn runs them only once; "every" jobs start at every change, the
    // second pass of the repeated hour included (its text ends in `#2`).
    if !facts.every && base_text(&slot.text) <= base_text(&entry.last_slot) {
        return Decision::None;
    }
    // V-561: an earlier instant was dealt with already. In the second pass the
    // current local slot can lie before the last one of the first pass.
    if facts.every && slot.epoch <= entry.last_slot_epoch {
        return Decision::None;
    }
    if entry.pause_until > facts.now {
        return Decision::Paused;
    }
    let late = facts.now - slot.epoch;
    if let Some(window) = facts.catchup.seconds()
        && late > window
    {
        return Decision::Missed { late, window };
    }
    if facts.busy {
        return Decision::Busy;
    }
    Decision::Due
}

#[cfg(test)]
mod tests;
