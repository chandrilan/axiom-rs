//! How a message of the monitor reads (V-477): one block per problem with a
//! title, what happened, the commands to run and since when. Plain text for
//! mail and files, HTML for Matrix.

use std::fmt::Write as _;

/// One problem.
pub(crate) struct Item {
    pub key: String,
    pub detail: String,
    /// `since 10.12. 11:38`, `open for 1 d 1 h`; may be empty.
    pub when: String,
    /// What only follows from this cause.
    pub also: String,
}

/// One part of a message.
pub(crate) struct Section {
    pub heading: &'static str,
    pub items: Vec<Item>,
    /// One line each: said before, here only as a reminder that it is open.
    pub brief: bool,
}

/// The first words of what can be typed as it stands.
const PROGRAMS: [&str; 6] = [
    "axiom",
    "sudo",
    "btrfs",
    "systemctl",
    "docker",
    "journalctl",
];

/// What a check is about, in words.
pub(crate) fn title(key: &str) -> String {
    let (kind, rest) = key.split_once(':').unwrap_or((key, ""));
    let name = match kind {
        "container" => "Container",
        "stack" => "Stack",
        "http" => "Website",
        "tls" => "Certificate",
        "disk" => "Space on",
        "inodes" => "File count on",
        "mount" => "Mount",
        "raid" => "Mirror",
        "health" => "Disk health",
        "btrfs" => "Btrfs",
        "backup" => "Backup",
        "borgcheck" => "Borg check",
        "run" => "Run",
        "offsite" => "Off-site copy",
        "pi" => "Pi",
        "res" => "Resources",
        "restarts" => "Restarts of",
        "oom" => "Out of memory:",
        "ports" => "Open port",
        "systemd" => "Unit",
        "service" => "Service",
        "job" => "Job",
        "tick" => "Scheduler",
        "script" => "Script",
        "monitor" => "Monitor",
        "notify" => "Messages",
        "hang" => "Hanging run",
        "docker" => "Docker",
        other => other,
    };
    // The scheduler has one thing to say: the name of the check adds nothing.
    let rest = if kind == "tick" { "" } else { rest };
    format!("{name} {}", rest.replace(':', " "))
        .trim_end()
        .to_owned()
}

/// The commands a detail names in quotes, and the detail without the
/// parenthesis that only says them.
pub(crate) fn split(detail: &str) -> (String, Vec<String>) {
    let mut commands = Vec::new();
    for quote in ['"', '\''] {
        for (n, part) in detail.split(quote).enumerate() {
            let first = part.split_whitespace().next().unwrap_or_default();
            if n % 2 == 1 && PROGRAMS.contains(&first) && part.contains(' ') {
                commands.push(part.to_owned());
            }
        }
    }
    let mut what = detail.trim();
    if !commands.is_empty()
        && what.ends_with(')')
        && let Some(open) = what.rfind(" (")
        && commands.iter().any(|c| what[open..].contains(c.as_str()))
        && !what[..open].contains('(')
    {
        what = &what[..open];
    }
    let mut letters = what.chars();
    let what = letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    });
    (what, commands)
}

/// The message that problems are over: title and how long each lasted.
pub(crate) fn solved(host: &str, lines: &[(String, String)]) -> (String, String) {
    let mut text = format!("{host}\n\n✅ Solved\n");
    let mut html = format!("<b>{}</b><br/><br/>✅ Solved", escape(host));
    for (title, lasted) in lines {
        let _ = writeln!(text, "• {title} ({lasted})");
        let _ = write!(html, "<br/>• <b>{}</b> <i>({lasted})</i>", escape(title));
    }
    (text, html)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The message as plain text and as HTML; empty parts are left out.
pub(crate) fn render(host: &str, sections: &[Section], tail: &str) -> (String, String) {
    let mut text = format!("{host}\n");
    let mut html = format!("<b>{}</b>", escape(host));
    for section in sections.iter().filter(|s| !s.items.is_empty()) {
        let _ = writeln!(text, "\n{}", section.heading);
        let _ = write!(html, "<br/><br/>{}", escape(section.heading));
        for item in &section.items {
            let title = title(&item.key);
            let (what, commands) = split(&item.detail);
            if section.brief {
                let _ = writeln!(text, "• {title}: {what}");
                let _ = write!(html, "<br/>• <b>{}</b>: {}", escape(&title), escape(&what));
                continue;
            }
            let _ = writeln!(text, "• {title}");
            let _ = write!(html, "<br/>• <b>{}</b>", escape(&title));
            if !what.is_empty() {
                let _ = writeln!(text, "  {what}");
                let _ = write!(html, "<br/>{}", escape(&what));
            }
            for command in commands {
                let _ = writeln!(text, "  $ {command}");
                let _ = write!(html, "<br/><code>{}</code>", escape(&command));
            }
            if !item.when.is_empty() {
                let _ = writeln!(text, "  {}", item.when);
                let _ = write!(html, "<br/><i>{}</i>", escape(&item.when));
            }
            if !item.also.is_empty() {
                let _ = writeln!(text, "  {}", item.also);
                let _ = write!(html, "<br/>{}", escape(&item.also));
            }
        }
    }
    if !tail.is_empty() {
        let _ = writeln!(text, "\n{tail}");
        let _ = write!(html, "<br/><br/>{}", escape(tail));
    }
    (text, html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_reads_as_title_text_command_and_time() {
        let detail = "the error counters of the Btrfs at /mnt/data rose from 0 to 375 (see \"btrfs device stats /mnt/data\"; accept the new value with \"axiom health accept\")";
        let item = Item {
            key: "btrfs:/mnt/data:errors".to_owned(),
            detail: detail.to_owned(),
            when: "since 27.12. 13:20".to_owned(),
            also: String::new(),
        };
        let section = Section {
            heading: "⚠️ New",
            items: vec![item],
            brief: false,
        };
        let (text, html) = render("srv", &[section], "");
        assert_eq!(
            text,
            "srv\n\n⚠️ New\n• Btrfs /mnt/data errors\n  The error counters of the Btrfs at /mnt/data rose from 0 to 375\n  $ btrfs device stats /mnt/data\n  $ axiom health accept\n  since 27.12. 13:20\n"
        );
        assert!(
            html.contains("<b>Btrfs /mnt/data errors</b><br/>"),
            "{html}"
        );
        assert!(html.contains("<code>axiom health accept</code>"), "{html}");
    }

    #[test]
    fn a_detail_without_commands_stays_whole() {
        let (what, commands) = split("the systemd unit is not active (since the boot)");
        assert_eq!(what, "The systemd unit is not active (since the boot)");
        assert!(commands.is_empty());
        assert_eq!(title("tick:state"), "Scheduler");
    }
}
