//! The look of the Pi's messages (V-189): the same headline, coloured labels
//! and grey footer as the nightly message of the server.
//!
//! The jobs write a plain text: the first line is the headline with a sign
//! (`⚠️`, `❌`, `🟢`), every further line `Label: value`. This module turns it
//! into text and Matrix HTML.

use crate::nightly::layout::{BLUE, GREEN, GREY, RED, YELLOW, escape, font};
use crate::notify::{Level, Why};
use std::fmt::Write as _;

/// The sign of an all-clear: it goes to the info room, like the recoveries of
/// the monitor.
pub const ALL_CLEAR: &str = "🟢";

/// A message ready to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub level: Level,
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Builds the message; `None` for good news without a need to send it (`✅`,
/// `ℹ`): that belongs to the nightly message of the server (V-082).
#[must_use]
pub fn layout(raw: &str, hostname: &str, stamp: &str) -> Option<Message> {
    let (first, rest) = raw.split_once('\n').unwrap_or((raw, ""));
    if first.starts_with('✅') || first.starts_with('ℹ') {
        return None;
    }
    let all_clear = first.starts_with(ALL_CLEAR);
    let color = if all_clear {
        GREEN
    } else if first.starts_with('❌') {
        RED
    } else {
        YELLOW
    };
    let headline = first
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim();
    // "Offsite scrub FAILED: reason": the reason is a line of its own.
    let (subject, reason) = headline.split_once(": ").unwrap_or((headline, ""));
    let mut html = format!("<h3>{} {}</h3>", font(color, "●"), escape(subject));
    let mut text = String::new();
    let reason = (!reason.is_empty()).then(|| format!("Reason: {reason}"));
    for line in reason.iter().map(String::as_str).chain(rest.lines()) {
        if line.trim().is_empty() {
            continue;
        }
        let label = line.split_once(": ").filter(|(label, _)| {
            label.len() <= 20 && label.chars().all(|c| c.is_ascii_alphabetic() || c == ' ')
        });
        match label {
            Some((label, value)) => {
                let _ = write!(html, "<b>{}</b> {}<br/>", font(BLUE, label), escape(value));
            }
            None => {
                let _ = write!(html, "{}<br/>", escape(line));
            }
        }
        let _ = writeln!(text, "{line}");
    }
    let meta = if hostname.is_empty() {
        stamp.to_owned()
    } else {
        format!("{hostname} · {stamp}")
    };
    let _ = write!(html, "<hr/>{}", font(GREY, &escape(&meta)));
    let _ = write!(text, "\n{meta}");
    Some(Message {
        level: if all_clear {
            Level::Info
        } else {
            Level::Alert(Why::DataAtRisk)
        },
        subject: subject.to_owned(),
        text,
        html,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_gets_a_headline_labels_and_a_footer() {
        let m = layout(
            "⚠️ Offsite backup: 3 pulls in a row failed\nReason: <x> & y\nNext: tried again\nplain line",
            "pi",
            "2026-12-21 05:07",
        )
        .unwrap();
        assert_eq!(m.level, Level::Alert(crate::notify::Why::DataAtRisk));
        assert_eq!(m.subject, "Offsite backup");
        assert_eq!(
            m.text,
            "Reason: 3 pulls in a row failed\nReason: <x> & y\nNext: tried again\nplain line\n\npi · 2026-12-21 05:07"
        );
        assert!(
            m.html
                .starts_with("<h3><font data-mx-color=\"#d29922\">●</font> Offsite backup</h3>")
        );
        assert!(
            m.html.contains("</font></b> &lt;x&gt; &amp; y<br/>"),
            "{}",
            m.html
        );
        assert!(m.html.contains("<br/>plain line<br/>"), "{}", m.html);
    }

    #[test]
    fn errors_are_red_an_all_clear_is_info_and_good_news_stays_at_home() {
        let red = layout("❌ Offsite scrub FOUND ERRORS: read_errors=1", "", "t").unwrap();
        assert!(red.html.contains(RED));
        assert_eq!(red.subject, "Offsite scrub FOUND ERRORS");
        assert!(red.text.starts_with("Reason: read_errors=1\n"));
        let clear = layout("🟢 Offsite backup works again\nSnapshot: x", "pi", "t").unwrap();
        assert_eq!(clear.level, Level::Info);
        assert!(layout("✅ Offsite scrub OK\nx", "pi", "t").is_none());
        assert!(layout("ℹ️ The Pi started.", "pi", "t").is_none());
    }
}
