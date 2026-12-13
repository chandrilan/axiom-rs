//! The small jokes of the command line (V-079).
//!
//! Rules, all enforced in one place: a joke appears only where a person is
//! looking at an interactive terminal with colour ([`Style::playful`]), so
//! `NO_COLOR`, pipes, files, timers, JSON, messages to Matrix and mail and
//! the log never see one. Everything here is original text; nothing quotes
//! anything.

use crate::ui::Style;

/// The two lines beside the crab of `axiom --version`, one pair per day.
const TAGLINES: [(&str, &str); 10] = [
    ("Fearless concurrency.", "Fearful uptime."),
    (
        "The borrow checker approved this.",
        "Your crontab never did.",
    ),
    ("No unsafe code.", "Only unsafe optimism about disk space."),
    ("Zero-cost abstractions.", "Very costly mistakes avoided."),
    ("Panics are for libraries.", "Servers get a calm exit code."),
    (
        "Boring is the feature.",
        "Nothing happened last night. Again.",
    ),
    ("Ownership: moved to AXIOM.", "Worries: dropped at 03:16."),
    (
        "Compiled once, sleeps never.",
        "(That is the whole job description.)",
    ),
    ("Lifetimes: 'static.", "Uptime: working on it."),
    ("Clippy is happy.", "Unlike the disk at 97 percent."),
];

/// The fixed pair that stays when the jokes are off.
pub const PLAIN_TAGLINE: (&str, &str) = ("Rust never sleeps.", "Neither do your backups.");

/// The pair for a day (`days` since the Unix epoch); fixed when the jokes
/// are off.
#[must_use]
pub fn tagline(style: Style, days: i64) -> (&'static str, &'static str) {
    if !style.playful() {
        return PLAIN_TAGLINE;
    }
    let index =
        usize::try_from(days.rem_euclid(i64::try_from(TAGLINES.len()).unwrap_or(1))).unwrap_or(0);
    TAGLINES[index]
}

const UNKNOWN: [&str; 4] = [
    "No such command. Even the crab checked twice.",
    "Not a command. The server keeps its own counsel.",
    "Unknown command. 'axiom help' knows more than it admits.",
    "Nothing by that name. Try something that exists; it is the whole trick.",
];

/// A dry remark after an unknown command, or `None`.
#[must_use]
pub fn unknown_command(style: Style, days: i64) -> Option<&'static str> {
    style.playful().then(|| {
        let index = usize::try_from(days.rem_euclid(i64::try_from(UNKNOWN.len()).unwrap_or(1)))
            .unwrap_or(0);
        UNKNOWN[index]
    })
}

/// The hidden commands (`axiom crab`, `axiom hausmeister`, `axiom nap`):
/// their text, or `None` if the word is not one of them or the jokes are
/// off (then it is an unknown command like any other).
#[must_use]
pub fn hidden(word: &str, style: Style, days: i64) -> Option<String> {
    if !style.playful() {
        return None;
    }
    match word {
        "crab" => {
            let (first, second) = tagline(style, days);
            Some(format!(
                "{}\n{first}\n{second}\n",
                crate::banner::render(crate::version(), true, (first, second)).trim_end()
            ))
        }
        "hausmeister" => Some(
            "Formerly known as hausmeister. Same keys, same bin day, now with a type system.\n"
                .to_owned(),
        ),
        "nap" => Some(
            "AXIOM does not nap. It waits, quietly, with a lock held.\nFor a nap of your own: sleep 8h.\n"
                .to_owned(),
        ),
        _ => None,
    }
}

/// A line after `axiom status` on a special day or hour (`weekday`: 1 =
/// Monday … 7 = Sunday), or `None`.
#[must_use]
pub fn status_line(
    style: Style,
    month: i8,
    day: i8,
    weekday: i8,
    hour: i8,
) -> Option<&'static str> {
    if !style.playful() {
        return None;
    }
    match (month, day) {
        (12, 24..=26) => return Some("Season's greetings from the maintenance window."),
        (12, 31) | (1, 1) => return Some("New year, same cron. Happy new schedule."),
        (3, 14) => return Some("Pi day. The Pi is fine, thanks for asking."),
        (4, 1) => return Some("No pranks here. The logs are serious. Mostly."),
        (10, 31) => return Some("Spooky season: may your units never fail."),
        _ => {}
    }
    if weekday == 5 && day == 13 {
        return Some("Friday the 13th. The backups are not superstitious; the operator may be.");
    }
    if hour == 3 {
        return Some("It is past three at night. The night run is up; you probably should not be.");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYFUL: Style = Style {
        pretty: true,
        color: true,
    };
    const NO_COLOR: Style = Style {
        pretty: true,
        color: false,
    };

    #[test]
    fn nothing_appears_without_an_interactive_coloured_terminal() {
        for style in [Style::PLAIN, NO_COLOR] {
            assert_eq!(tagline(style, 3), PLAIN_TAGLINE);
            assert_eq!(unknown_command(style, 1), None);
            for word in ["crab", "hausmeister", "nap"] {
                assert_eq!(hidden(word, style, 1), None, "{word}");
            }
            assert_eq!(status_line(style, 12, 24, 4, 3), None);
        }
    }

    #[test]
    fn the_taglines_rotate_by_day_and_never_run_out() {
        let first = tagline(PLAYFUL, 0);
        assert_ne!(first, PLAIN_TAGLINE);
        assert_ne!(tagline(PLAYFUL, 1), first);
        assert_eq!(
            tagline(PLAYFUL, i64::try_from(TAGLINES.len()).unwrap_or(1)),
            first
        );
        assert_eq!(tagline(PLAYFUL, -1), TAGLINES[TAGLINES.len() - 1]);
        for (a, b) in TAGLINES {
            assert!(a.len() < 40 && b.len() < 40, "{a} / {b}");
        }
    }

    #[test]
    fn the_hidden_commands_answer_only_when_playful() {
        let crab = hidden("crab", PLAYFUL, 2).unwrap();
        assert!(crab.contains(&format!("axiom {}", crate::version())));
        assert!(hidden("nap", PLAYFUL, 0).unwrap().contains("sleep 8h"));
        assert_eq!(hidden("frobnicate", PLAYFUL, 0), None);
    }

    #[test]
    fn special_days_and_the_small_hours_have_a_line() {
        assert!(
            status_line(PLAYFUL, 12, 25, 5, 12)
                .unwrap()
                .contains("Season")
        );
        assert!(
            status_line(PLAYFUL, 11, 13, 5, 12)
                .unwrap()
                .contains("13th")
        );
        assert!(status_line(PLAYFUL, 6, 2, 2, 3).unwrap().contains("three"));
        assert_eq!(status_line(PLAYFUL, 6, 2, 2, 12), None);
    }
}
