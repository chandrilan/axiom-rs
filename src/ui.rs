//! The look of the terminal output (V-079): what is shown on an interactive
//! terminal and what stays plain.
//!
//! Three situations, decided once from the facts of the environment:
//!
//! - **plain** (pipe, file, timer run, `TERM=dumb`): one line per message,
//!   the documented `axiom: LEVEL: text` format, no colour, no animation;
//! - **pretty** (an interactive terminal): symbols, a run clock and, while a
//!   step runs, one live line with a spinner and the elapsed time;
//! - **colour** is pretty plus colour; `NO_COLOR` keeps the layout and the
//!   live line but drops the colours (and with them the playful extras).
//!
//! Log files, messages to Matrix and mail, JSON and everything a timer
//! starts never see any of this.

use std::time::Duration;

const RESET: &str = "\x1b[0m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[31m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";

/// The spinner frames (braille dots), one per tick of the live line.
pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// How output looks on one stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    /// Interactive layout: symbols, run clock, live line.
    pub pretty: bool,
    /// Colours in the pretty layout.
    pub color: bool,
}

impl Style {
    /// Plain lines, no colour (files, pipes, timers, tests).
    pub const PLAIN: Self = Self {
        pretty: false,
        color: false,
    };

    /// Decides from the facts: is the stream a terminal, is `NO_COLOR` set,
    /// what does `TERM` say.
    #[must_use]
    pub fn detect(is_terminal: bool, no_color: bool, term: Option<&str>) -> Self {
        let pretty = is_terminal && term != Some("dumb");
        Self {
            pretty,
            color: pretty && !no_color,
        }
    }

    /// The style of the real standard error stream.
    #[must_use]
    pub fn stderr() -> Self {
        use std::io::IsTerminal;
        if cfg!(test) {
            return Self::PLAIN;
        }
        Self::detect(
            std::io::stderr().is_terminal(),
            std::env::var_os("NO_COLOR").is_some(),
            std::env::var("TERM").ok().as_deref(),
        )
    }

    /// The style of the real standard output stream.
    #[must_use]
    pub fn stdout() -> Self {
        use std::io::IsTerminal;
        if cfg!(test) {
            return Self::PLAIN;
        }
        Self::detect(
            std::io::stdout().is_terminal(),
            std::env::var_os("NO_COLOR").is_some(),
            std::env::var("TERM").ok().as_deref(),
        )
    }

    /// True where the small jokes may appear: an interactive terminal with
    /// colour (`NO_COLOR` switches them off).
    #[must_use]
    pub const fn playful(self) -> bool {
        self.pretty && self.color
    }

    /// `text` in the colour `code`, or unchanged without colour.
    fn paint(self, code: &str, text: &str) -> String {
        if self.color {
            format!("{code}{text}{RESET}")
        } else {
            text.to_owned()
        }
    }

    /// Dimmed text (clock, tool output).
    #[must_use]
    pub fn dim(self, text: &str) -> String {
        self.paint(DIM, text)
    }

    /// Bold text.
    #[must_use]
    pub fn bold(self, text: &str) -> String {
        self.paint(BOLD, text)
    }

    /// A green success mark.
    #[must_use]
    pub fn ok_mark(self) -> String {
        self.paint(GREEN, "✔")
    }

    /// A red failure mark.
    #[must_use]
    pub fn fail_mark(self) -> String {
        self.paint(RED, "✖")
    }

    /// The mark in front of an INFO line.
    #[must_use]
    pub fn info_mark(self) -> String {
        self.paint(CYAN, "•")
    }

    /// A cyan mark of the caller's choice (the spinner frame).
    #[must_use]
    pub fn info_mark_with(self, mark: &str) -> String {
        self.paint(CYAN, mark)
    }

    /// The mark in front of a warning.
    #[must_use]
    pub fn warn_mark(self) -> String {
        self.paint(YELLOW, "▲")
    }

    /// The mark in front of a DEBUG line.
    #[must_use]
    pub fn debug_mark(self) -> String {
        self.paint(DIM, "·")
    }

    /// Yellow text (a warning in a sentence).
    #[must_use]
    pub fn yellow(self, text: &str) -> String {
        self.paint(YELLOW, text)
    }

    /// Red text (an error in a sentence).
    #[must_use]
    pub fn red(self, text: &str) -> String {
        self.paint(RED, text)
    }
}

/// `0.4s`, `12s`, `3m05s`, `1h02m`: short enough for a margin.
#[must_use]
pub fn elapsed(time: Duration) -> String {
    let secs = time.as_secs();
    if secs == 0 {
        format!("{:.1}s", time.as_secs_f64())
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, secs % 3600 / 60)
    }
}

/// `mm:ss` (or `h:mm:ss`) of the run clock in the margin.
#[must_use]
pub fn clock(time: Duration) -> String {
    let secs = time.as_secs();
    if secs < 3600 {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    } else {
        format!("{}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
    }
}

/// Erases the live line and puts the cursor at its start.
pub const CLEAR_LINE: &str = "\r\x1b[2K";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_style_follows_the_terminal_no_color_and_dumb() {
        assert_eq!(Style::detect(false, false, Some("xterm")), Style::PLAIN);
        let pretty = Style::detect(true, false, Some("xterm-256color"));
        assert!(pretty.pretty && pretty.color && pretty.playful());
        let no_color = Style::detect(true, true, Some("xterm"));
        assert!(no_color.pretty && !no_color.color && !no_color.playful());
        assert_eq!(Style::detect(true, false, Some("dumb")), Style::PLAIN);
        assert!(Style::detect(true, false, None).pretty);
    }

    #[test]
    fn colour_marks_are_plain_text_without_colour() {
        let plain = Style::detect(true, true, Some("xterm"));
        assert_eq!(plain.ok_mark(), "✔");
        assert_eq!(plain.dim("x"), "x");
        let colour = Style::detect(true, false, Some("xterm"));
        assert!(colour.ok_mark().contains("\x1b[32m"));
        assert!(colour.dim("x").ends_with(RESET));
    }

    #[test]
    fn durations_are_short() {
        assert_eq!(elapsed(Duration::from_millis(400)), "0.4s");
        assert_eq!(elapsed(Duration::from_secs(12)), "12s");
        assert_eq!(elapsed(Duration::from_secs(185)), "3m05s");
        assert_eq!(elapsed(Duration::from_secs(3725)), "1h02m");
        assert_eq!(clock(Duration::from_secs(65)), "01:05");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
    }
}
