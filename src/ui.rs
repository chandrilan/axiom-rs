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

/// The result of one line of a check list; every command that lists checks
/// writes its lines with [`mark_line`], so that they look the same
/// everywhere (V-099) and a terminal can colour them ([`decorate_line`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Ok,
    Fail,
    Warn,
    /// Neither good nor bad: a remark or a plan line.
    Note,
}

impl Mark {
    /// The mark as the fixed-width tag (`[ok]  `, `[fail]`).
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Ok => "[ok]  ",
            Self::Fail => "[fail]",
            Self::Warn => "[warn]",
            Self::Note => "[note]",
        }
    }
}

/// `[ok]   name: detail` (the detail may be empty): one line of a check
/// list, always the same width of mark.
#[must_use]
pub fn mark_line(mark: Mark, name: &str, detail: &str) -> String {
    let text = if detail.is_empty() {
        name.to_owned()
    } else if name.is_empty() {
        detail.to_owned()
    } else {
        format!("{name}: {detail}")
    };
    format!("{} {text}", mark.tag())
}

/// `a, b, c` for a short list, `a, b, c … and 190 more` for a long one: a
/// summary line stays one readable line (V-099).
#[must_use]
pub fn name_list(names: &[String], shown: usize) -> String {
    match names {
        [] => "none".to_owned(),
        _ if names.len() <= shown + 2 => names.join(", "),
        _ => format!(
            "{} … and {} more",
            names[..shown].join(", "),
            names.len() - shown
        ),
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

/// Erases the line and puts the cursor at its start.
pub const CLEAR_LINE: &str = "\r\x1b[2K";

/// How many columns the terminal on standard error has (100 if unknown).
#[must_use]
pub fn columns() -> usize {
    rustix::termios::tcgetwinsize(std::io::stderr())
        .ok()
        .map(|size| usize::from(size.ws_col))
        .filter(|cols| *cols >= 20)
        .unwrap_or(100)
}

/// `text` cut to `max` characters, with `…` where something was left out.
#[must_use]
pub fn fit(text: &str, max: usize) -> String {
    let max = max.max(8);
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        text.chars().take(max - 1).collect::<String>() + "…"
    }
}

/// A heading rule: `━━ title ━━━━━━━━` up to a sensible width.
#[must_use]
pub fn rule(style: Style, title: &str) -> String {
    let width = columns().min(72);
    let title = fit(title, width.saturating_sub(10));
    let fill = width.saturating_sub(title.chars().count() + 7);
    format!(
        "{} {} {}",
        style.dim("━━"),
        style.bold(&title),
        style.dim(&"━".repeat(fill))
    )
}

/// Standard output on an interactive terminal, line by line: `[ok]` and
/// `[fail]` become coloured marks, headings are bold, keys are dimmed. Where
/// the style is plain (pipe, file, timer) the bytes pass through untouched.
pub struct Decorate<W: std::io::Write> {
    inner: W,
    style: Style,
    pending: Vec<u8>,
}

impl<W: std::io::Write> Decorate<W> {
    /// Wraps `inner`.
    pub const fn new(inner: W, style: Style) -> Self {
        Self {
            inner,
            style,
            pending: Vec::new(),
        }
    }
}

impl<W: std::io::Write> std::io::Write for Decorate<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !self.style.pretty {
            return self.inner.write(buf);
        }
        self.pending.extend_from_slice(buf);
        while let Some(end) = self.pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
            writeln!(self.inner, "{}", decorate_line(self.style, &text))?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if !self.pending.is_empty() {
            self.inner.write_all(&std::mem::take(&mut self.pending))?;
        }
        self.inner.flush()
    }
}

impl<W: std::io::Write> Drop for Decorate<W> {
    fn drop(&mut self) {
        let _ = std::io::Write::flush(self);
    }
}

/// One line of standard output as an interactive terminal shows it.
#[must_use]
pub fn decorate_line(style: Style, line: &str) -> String {
    if !style.pretty {
        return line.to_owned();
    }
    let indent_len = line.len() - line.trim_start().len();
    let (indent, rest) = line.split_at(indent_len);
    for (token, mark, width) in [
        ("[ok]", style.ok_mark(), 4),
        ("[fail]", style.fail_mark(), 6),
    ] {
        if let Some(after) = rest.strip_prefix(token) {
            let pad = " ".repeat(width - 1);
            return format!("{indent}{mark}{pad}{after}");
        }
    }
    if let Some(after) = rest.strip_prefix("[warn]") {
        return format!("{indent}{}     {after}", style.warn_mark());
    }
    if let Some(after) = rest.strip_prefix("[note]") {
        return format!("{indent}{}     {after}", style.info_mark());
    }
    if indent.is_empty() {
        if rest == "All checks passed." {
            return format!("{} {}", style.ok_mark(), style.bold(rest));
        }
        let heading = rest.split(" (").next().unwrap_or(rest);
        if heading.len() > 3 && heading.chars().all(|c| c.is_ascii_uppercase() || c == ' ') {
            return style.bold(rest);
        }
        if rest == "AXIOM status" || (rest.ends_with(':') && !rest.contains(' ')) {
            return style.bold(rest);
        }
        if rest.starts_with("The real run would start.") {
            return style.dim(rest);
        }
        if let Some((key, value)) = rest.split_once(": ")
            && !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            let value = match value.split_once(',') {
                _ if value == "ok" => style.paint(GREEN, value),
                Some(("ok", tail)) => format!("{},{tail}", style.paint(GREEN, "ok")),
                _ => value.to_owned(),
            };
            return format!("{}{value}", style.dim(&format!("{key}: ")));
        }
    }
    // A numbered step of a plan: `  3. take the lock`.
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && rest[digits..].starts_with(". ") && !indent.is_empty() {
        let (number, text) = rest.split_at(digits + 1);
        return format!("{indent}{}{text}", style.paint(CYAN, number));
    }
    line.to_owned()
}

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
    fn static_lines_get_marks_headings_and_dim_keys() {
        let plain = Style::PLAIN;
        assert_eq!(decorate_line(plain, "  [ok]   docker"), "  [ok]   docker");
        let c = Style::detect(true, false, Some("xterm"));
        let ok = decorate_line(c, "  [ok]   docker: the daemon answers");
        assert!(
            ok.contains("✔") && ok.contains("docker: the daemon answers"),
            "{ok:?}"
        );
        assert!(!ok.contains("[ok]"), "{ok:?}");
        assert!(decorate_line(c, "  [fail] lock").contains("✖"));
        assert!(decorate_line(c, "Checks:").contains("\x1b[1m"));
        let key = decorate_line(c, "roles: service-node");
        assert!(key.contains("\x1b[2mroles: "), "{key:?}");
        let ok_value = decorate_line(c, "last-nightly: ok, finished 292s ago");
        assert!(ok_value.contains("\x1b[32mok"), "{ok_value:?}");
        assert!(decorate_line(c, "  3. pull ('updates pull')").contains("\x1b[36m3."));
        assert!(decorate_line(c, "All checks passed.").starts_with("\x1b[32m✔"));
        // Sentences and indented text stay as they are.
        assert_eq!(
            decorate_line(c, "Dry run of 'axiom x': nothing."),
            "Dry run of 'axiom x': nothing."
        );
    }

    #[test]
    fn the_writer_decorates_whole_lines_only_on_a_terminal() {
        use std::io::Write;
        let mut plain = Decorate::new(Vec::new(), Style::PLAIN);
        plain.write_all(b"  [ok] x\n").unwrap();
        assert_eq!(plain.inner, b"  [ok] x\n");
        let mut pretty = Decorate::new(Vec::new(), Style::detect(true, false, Some("xterm")));
        pretty.write_all(b"  [ok] a").unwrap();
        pretty.write_all(b"bc\nrest").unwrap();
        pretty.flush().unwrap();
        let text = String::from_utf8(pretty.inner.clone()).unwrap();
        assert!(
            text.contains("✔") && text.contains("abc\n") && text.ends_with("rest"),
            "{text:?}"
        );
    }

    #[test]
    fn long_titles_are_cut_and_rules_have_a_title() {
        assert_eq!(fit("short", 20), "short");
        assert_eq!(fit("abcdefghijklmnop", 10), "abcdefghi…");
        assert_eq!(fit("abc", 2), "abc");
        let rule = rule(Style::PLAIN, "Step 3/7: backup");
        assert!(rule.starts_with("━━ Step 3/7: backup ━"), "{rule}");
    }

    #[test]
    fn check_lines_share_one_form_and_a_terminal_colours_them() {
        assert_eq!(
            mark_line(Mark::Ok, "docker", "the daemon answers"),
            "[ok]   docker: the daemon answers"
        );
        assert_eq!(mark_line(Mark::Fail, "lock", ""), "[fail] lock");
        assert_eq!(mark_line(Mark::Warn, "", "stale"), "[warn] stale");
        assert_eq!(
            mark_line(Mark::Note, "backup", "later"),
            "[note] backup: later"
        );
        let c = Style::detect(true, false, Some("xterm"));
        for (mark, glyph) in [
            (Mark::Ok, "✔"),
            (Mark::Fail, "✖"),
            (Mark::Warn, "▲"),
            (Mark::Note, "•"),
        ] {
            let line = decorate_line(c, &mark_line(mark, "x", "y"));
            assert!(
                line.contains(glyph) && !line.contains(mark.tag().trim_end()),
                "{mark:?}: {line:?}"
            );
            assert!(line.ends_with("x: y"), "{line:?}");
        }
        assert_eq!(decorate_line(Style::PLAIN, "[note] x"), "[note] x");
    }

    #[test]
    fn a_long_list_of_names_is_cut_with_its_count() {
        let names: Vec<String> = (1..=20).map(|n| format!("p{n}")).collect();
        assert_eq!(name_list(&[], 3), "none");
        assert_eq!(name_list(&names[..5], 3), "p1, p2, p3, p4, p5");
        assert_eq!(name_list(&names, 3), "p1, p2, p3 … and 17 more");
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
