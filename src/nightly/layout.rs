//! The look of the nightly message: text and
//! Matrix HTML built from the facts the steps recorded and the step results.
//! Pure: no state, no commands, no network.

use crate::backup::borg_size;
use std::fmt::Write as _;

pub(crate) const GREEN: &str = "#3fb950";
pub(crate) const RED: &str = "#f85149";
pub(crate) const BLUE: &str = "#58a6ff";
pub(crate) const GREY: &str = "#8b949e";
pub(crate) const YELLOW: &str = "#d29922";

/// AIO's own helper containers say nothing to a reader; the fact stays
/// recorded, the message omits it.
const AIO_HELPERS: [&str; 2] = ["nextcloud-aio-borgbackup", "nextcloud-aio-watchtower"];

/// Message titles that have a section of their own; all other titles are
/// listed under "Also:".
const KNOWN_TITLES: [&str; 6] = [
    "AXIOM backup completed",
    "AXIOM container update report",
    "AXIOM apt updates completed",
    "AXIOM update checks completed",
    "AXIOM Docker updates completed",
    "AXIOM Nextcloud apps updated",
];

/// How the night went, for the headline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Warning,
    Failed,
    /// The announcement before the restart of the night.
    Reboot,
}

/// What the layout needs besides the facts.
#[derive(Clone, Debug)]
pub struct Input<'a> {
    /// The facts file content: lines `KEY<TAB>VALUE`.
    pub facts: &'a str,
    pub outcome: Outcome,
    /// The summary line shown below the sections.
    pub summary: &'a str,
    /// For example `took 12m 35s`.
    pub duration_text: &'a str,
    pub failed_steps: u32,
    /// The note before a restart (`Outcome::Reboot` only).
    pub note: Option<&'a str>,
    pub hostname: &'a str,
    /// `YYYY-MM-DD HH:MM` in local time.
    pub stamp: &'a str,
}

/// The built message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub html: String,
}

/// The layout cannot be built (a malformed count): the caller sends the
/// plain summary instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutError(pub String);

/// `1h 02m 05s`, `3m 07s` or `42s`.
#[must_use]
pub fn format_duration(total: u64) -> String {
    if total >= 3600 {
        format!(
            "{}h {:02}m {:02}s",
            total / 3600,
            total % 3600 / 60,
            total % 60
        )
    } else if total >= 60 {
        format!("{}m {:02}s", total / 60, total % 60)
    } else {
        format!("{total}s")
    }
}

/// The time of a snapshot as people read it: `2026-12-10_03-04-23` becomes
/// `2026-12-10 03:04`; any other name stays as it is (V-099: no internal names).
fn snapshot_time(name: &str) -> String {
    let b = name.as_bytes();
    let shape = b.len() == 19
        && name.bytes().enumerate().all(|(i, c)| match i {
            4 | 7 | 13 | 16 => c == b'-',
            10 => c == b'_',
            _ => c.is_ascii_digit(),
        });
    if shape {
        format!("{} {}:{}", &name[..10], &name[11..13], &name[14..16])
    } else {
        name.to_owned()
    }
}

pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("<br/>"),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn font(color: &str, inner: &str) -> String {
    format!("<font data-mx-color=\"{color}\">{inner}</font>")
}

/// `^[0-9][0-9A-Za-z.+~-]{0,40}$`: only a real version counts.
fn is_version(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_digit())
        && text.len() <= 41
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~' | '-'))
}

/// `^[A-Za-z0-9][A-Za-z0-9_.-]*$` (container names).
fn is_container_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `^[A-Za-z0-9_.-]+$` (app names).
fn is_app_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Container counts: scanned, updated, failed, kept as rollback.
#[derive(Clone, Copy, Debug)]
struct Counts {
    scanned: u64,
    updated: u64,
    failed: u64,
    kept: u64,
}

#[derive(Default)]
struct Collected {
    nextcloud_old: String,
    nextcloud_new: String,
    aio_html: String,
    aio_text: String,
    aio_backup_seen: bool,
    wp_html: String,
    wp_text: String,
    hints: Vec<String>,
    /// `(component, old, new)` of installed versions that changed (V-136).
    installed: Vec<(String, String, String)>,
    app_names: Vec<String>,
    counts: Option<Counts>,
    db_count: u64,
    /// `container_update` lines of the night, from the update stage and from
    /// a night found unfinished.
    listed: u64,
    wt_html: String,
    wt_text: String,
    apt_names: Vec<String>,
    apt_libs: Vec<String>,
    backup_archive: String,
    backup_size: String,
    backup_seconds: String,
    backup_bytes: String,
    /// How many archives the night's backup made (own, without AIO).
    backup_count: u64,
    backup_repository: String,
    aio_stats: String,
    snapshot: String,
    snapshot_warning: String,
    /// `ok|AGE`, `late|AGE` or `failed|AGE` (V-082).
    offsite: String,
    other: String,
    /// Alerts of the steps: subject and text (V-234).
    alerts: Vec<(String, String)>,
    updated_any: bool,
    /// AIO replaced containers itself (`aio_update`), whatever AXIOM's step did.
    aio_updated: bool,
    /// Why the Docker updates were postponed (V-172); empty when they were not.
    docker_postponed: String,
    /// Projects whose images could not be pulled, with the reason (V-220).
    pull_failed: String,
}

/// The part of `text` before the first `|` and the rest.
fn split_bar(text: &str) -> (&str, &str) {
    text.split_once('|').unwrap_or((text, ""))
}

#[allow(clippy::too_many_lines)]
fn collect(facts: &str) -> Result<Collected, LayoutError> {
    let mut c = Collected::default();
    for line in facts.lines() {
        let (key, value) = match line.split_once('\t') {
            Some((key, value)) => (key, value.trim_start_matches('\t').trim_end_matches('\t')),
            None => (line, ""),
        };
        match key {
            "nextcloud_version" => {
                let (old, new) = split_bar(value);
                old.clone_into(&mut c.nextcloud_old);
                new.clone_into(&mut c.nextcloud_new);
            }
            "aio_update" => {
                let name = split_bar(value).0;
                if AIO_HELPERS.contains(&name) {
                    continue;
                }
                c.updated_any = true;
                c.aio_updated = true;
                // `name|new id|old label|new label|old id` (V-173); older
                // records carry only the first two fields.
                let mut parts = value.split('|').skip(1);
                let new_id = parts.next().unwrap_or("").trim();
                let (old_label, new_label) = (
                    parts.next().unwrap_or("").trim(),
                    parts.next().unwrap_or("").trim(),
                );
                let old_id = parts.next().unwrap_or("").trim();
                let mut detail = version_change(old_label, new_label);
                if detail.is_empty() && !old_id.is_empty() && !new_id.is_empty() {
                    let short: String = new_id.chars().take(12).collect();
                    detail = format!("image {old_id} → {short}");
                }
                let tail = if detail.is_empty() {
                    "updated".to_owned()
                } else {
                    format!("· {detail}")
                };
                let _ = write!(
                    c.aio_html,
                    "{} <b>{}</b> {}<br/>",
                    font(GREY, "▸"),
                    font(GREEN, &escape(name)),
                    font(GREY, &escape(&tail))
                );
                let _ = write!(c.aio_text, "\n■ {name} {tail}");
            }
            "aio_backup" => c.aio_backup_seen = true,
            "docker_postponed" if !value.is_empty() => value.clone_into(&mut c.docker_postponed),
            "pull_failed" if !value.is_empty() => value.clone_into(&mut c.pull_failed),
            "wordpress_version" => {
                let mut parts = value.splitn(3, '|');
                let (name, old, new) = (
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or(""),
                );
                if !is_container_name(name) || !is_version(old) || !is_version(new) {
                    continue;
                }
                let _ = write!(c.wp_text, "\nWordPress {old} → {new} ({name})");
                let _ = write!(
                    c.wp_html,
                    "{} <b>{}</b> {} → <b>{}</b> {}<br/>",
                    font(GREEN, "▲"),
                    font(BLUE, "WordPress"),
                    escape(old),
                    escape(new),
                    font(GREY, &format!("({})", escape(name)))
                );
            }
            "version_hint" if !value.is_empty() => c.hints.push(value.to_owned()),
            "monitor_recovered" if !value.is_empty() => c.hints.push(format!(
                "Monitoring recovered since the last report: {value}"
            )),
            "monitor_open" if !value.is_empty() => {
                c.hints.push(format!("Still open: {value}"));
            }
            "alerts_suppressed" if !value.is_empty() => {
                c.hints.push(format!("Alerts not repeated: {value}"));
            }
            "installed_version" => {
                let mut parts = value.splitn(3, '|');
                if let (Some(name), Some(old), Some(new)) =
                    (parts.next(), parts.next(), parts.next())
                    && !name.is_empty()
                    && !old.is_empty()
                    && !new.is_empty()
                    && old != new
                {
                    c.installed
                        .push((name.to_owned(), old.to_owned(), new.to_owned()));
                }
            }
            "app_update" => {
                let (name, version) = split_bar(value);
                if !is_app_name(name) {
                    continue;
                }
                c.updated_any = true;
                // V-209: the new version stands with the name
                let shown = if version.is_empty() || !is_version(version) {
                    name.to_owned()
                } else {
                    format!("{name} {version}")
                };
                c.app_names.push(shown);
            }
            "container_counts" => {
                let parts: Vec<&str> = value.split('|').collect();
                if parts.len() == 4 {
                    let number = |text: &str| {
                        text.trim().parse::<u64>().map_err(|_| {
                            LayoutError(format!("the container count '{text}' is not a number"))
                        })
                    };
                    c.counts = Some(Counts {
                        scanned: number(parts[0])?,
                        updated: number(parts[1])?,
                        failed: number(parts[2])?,
                        kept: number(parts[3])?,
                    });
                } else {
                    c.counts = None;
                }
            }
            "container_update" | "container_database" => {
                let mut parts = value.splitn(7, '|');
                let name = parts.next().unwrap_or("");
                let image = parts.next().unwrap_or("");
                let _id = parts.next();
                let mut version = version_change(
                    parts.next().unwrap_or("").trim(),
                    parts.next().unwrap_or("").trim(),
                );
                // V-209: without a version label the build date says more
                // than the image id
                let old_built = parts.next().unwrap_or("").trim();
                let new_built = parts.next().unwrap_or("").trim();
                if version.is_empty() && is_day(new_built) {
                    version = if is_day(old_built) && old_built != new_built {
                        format!("built {old_built} → {new_built}")
                    } else {
                        format!("built {new_built}")
                    };
                }
                let database = key == "container_database";
                c.updated_any = true;
                if database {
                    c.db_count += 1;
                } else {
                    c.listed += 1;
                }
                let mut line = name.to_owned();
                if !image.is_empty() {
                    let _ = write!(line, " · {image}");
                }
                if !version.is_empty() {
                    let _ = write!(line, " · {version}");
                }
                if database {
                    line.push_str(" (database)");
                }
                let _ = write!(c.wt_text, "\n■ {line}");
                let _ = write!(
                    c.wt_html,
                    "{} <b>{}</b> ",
                    font(GREY, "▸"),
                    font(GREEN, &escape(name))
                );
                if !image.is_empty() {
                    c.wt_html.push_str(&font(GREY, &escape(image)));
                }
                if !version.is_empty() {
                    let _ = write!(c.wt_html, " {}", font(GREY, &escape(&version)));
                }
                if database {
                    let _ = write!(c.wt_html, " {}", font(GREY, "(database)"));
                }
                c.wt_html.push_str("<br/>");
            }
            "apt_package" => {
                let name = split_bar(value).0;
                c.updated_any = true;
                if name.starts_with("lib") {
                    c.apt_libs.push(name.to_owned());
                } else {
                    c.apt_names.push(name.to_owned());
                }
            }
            "backup_archive" => value.clone_into(&mut c.backup_archive),
            "backup_size" => value.clone_into(&mut c.backup_size),
            "backup_duration" => value.clone_into(&mut c.backup_seconds),
            "backup_bytes" => value.clone_into(&mut c.backup_bytes),
            "backup_count" => c.backup_count = value.trim().parse().unwrap_or(0),
            "backup_repository" => value.clone_into(&mut c.backup_repository),
            "aio_backup_stats" => value.clone_into(&mut c.aio_stats),
            "offsite_state" => value.clone_into(&mut c.offsite),
            "timeshift_snapshot" => value.clone_into(&mut c.snapshot),
            "timeshift_warning" => value.clone_into(&mut c.snapshot_warning),
            "alert" => {
                let (subject, text) = value.split_once('|').unwrap_or((value, ""));
                c.alerts.push((subject.to_owned(), text.to_owned()));
            }
            "message" => {
                let title = value.split_once(": ").map_or(value, |(title, _)| title);
                if !KNOWN_TITLES.contains(&title) {
                    if !c.other.is_empty() {
                        c.other.push_str(", ");
                    }
                    c.other.push_str(title);
                }
            }
            _ => {}
        }
    }
    Ok(c)
}

/// Builds the message.
///
/// # Errors
/// A malformed container count; the caller then sends the plain summary.
#[allow(clippy::too_many_lines)]
pub fn compose(input: &Input<'_>) -> Result<Message, LayoutError> {
    let mut c = collect(input.facts)?;
    if !is_version(&c.nextcloud_old) {
        c.nextcloud_old.clear();
    }
    if !is_version(&c.nextcloud_new) {
        c.nextcloud_new.clear();
    }
    if !c.nextcloud_old.is_empty() && c.nextcloud_old != c.nextcloud_new {
        c.updated_any = true;
        let major = |v: &str| v.split('.').next().map(str::to_owned);
        if major(&c.nextcloud_old) != major(&c.nextcloud_new) {
            c.hints.push(format!(
                "Nextcloud {} → {} (major jump; 'axiom upgrade-notes nextcloud')",
                c.nextcloud_old, c.nextcloud_new
            ));
        }
    }

    let (accent, word) = match input.outcome {
        Outcome::Failed => (RED, format!("{} failed step(s)", input.failed_steps)),
        Outcome::Warning => (YELLOW, "completed with a warning".to_owned()),
        Outcome::Reboot => (BLUE, "restarting the server".to_owned()),
        Outcome::Ok if c.updated_any => {
            let word = match c.counts {
                Some(counts) if counts.updated + c.db_count > 0 => {
                    format!("{} container update(s)", counts.updated + c.db_count)
                }
                _ => "updates installed".to_owned(),
            };
            (GREEN, word)
        }
        Outcome::Ok => match c.counts {
            // The container update failed: not "all up to date".
            Some(counts) if counts.failed > 0 => {
                (RED, format!("{} container failure(s)", counts.failed))
            }
            _ => (BLUE, "all up to date".to_owned()),
        },
    };

    let mut meta = input.hostname.to_owned();
    if !meta.is_empty() {
        meta.push_str(" · ");
    }
    meta.push_str(input.stamp);
    if !input.duration_text.is_empty() {
        let _ = write!(meta, " · {}", input.duration_text);
    }

    let mut html = format!("<h3>{} AXIOM nightly run · {word}</h3>", font(accent, "●"));
    let mut text = format!("AXIOM nightly run · {word}");
    if input.outcome == Outcome::Reboot
        && let Some(note) = input.note.filter(|n| !n.is_empty())
    {
        let _ = write!(
            html,
            "{}<br/><br/>",
            font(GREY, &format!("<i>{}</i>", escape(note)))
        );
        let _ = write!(text, "\n{note}");
    }

    // V-234: why it is an alert comes first.
    for (subject, what) in &c.alerts {
        let _ = write!(
            html,
            "{} <b>{}</b><br/>{}<br/>",
            font(RED, "■"),
            escape(subject),
            escape(what)
        );
        let _ = write!(text, "\n\n■ {subject}\n{what}");
    }

    // Containers first, then Nextcloud, WordPress, Timeshift, apt, apps.
    if let Some(counts) = c.counts {
        let kept = format!(
            "{} old image{} kept",
            counts.kept,
            if counts.kept == 1 { "" } else { "s" }
        );
        // The number says what the lines below list: containers found
        // changed from an unfinished night are named there as well.
        let updated = counts.updated.max(c.listed);
        let mut line = if updated > 0 {
            format!("{} of {} updated", updated, counts.scanned)
        } else if counts.failed == 0 {
            format!("all {} up to date", counts.scanned)
        } else {
            format!("{} scanned, none updated", counts.scanned)
        };
        if c.db_count > 0 {
            let noun = if c.db_count == 1 {
                "database"
            } else {
                "databases"
            };
            if updated > 0 {
                let _ = write!(line, " + {} {noun}", c.db_count);
            } else {
                line = format!("{} {noun} updated, {line}", c.db_count);
            }
        }
        if c.wt_html.is_empty() {
            let _ = write!(
                html,
                "<b>{}</b> <b>{}</b> {}<br/>",
                font(BLUE, "Containers"),
                escape(&line),
                font(GREY, &format!("· {} failed · {kept}", counts.failed))
            );
        } else {
            let _ = write!(
                html,
                "{} <b>{}</b> <b>{}</b><br/>{}",
                font(GREEN, "▲"),
                font(BLUE, "Containers"),
                escape(&line),
                c.wt_html
            );
            let _ = write!(
                html,
                "{}<br/>",
                font(GREY, &format!("{} failed · {kept}", counts.failed))
            );
        }
        let _ = write!(
            text,
            "\n\nContainers · {line}{}\n{} failed · {kept}",
            c.wt_text, counts.failed
        );
    } else if !c.wt_text.is_empty() {
        // Containers were changed, but the update step left no summary
        // (an aborted night): never "no report" when something changed.
        let _ = write!(
            html,
            "{} <b>{}</b> {}<br/>{}",
            font(GREEN, "▲"),
            font(BLUE, "Containers"),
            font(GREY, "changed (no summary reported)"),
            c.wt_html
        );
        let _ = write!(
            text,
            "\n\nContainers · changed (no summary reported){}",
            c.wt_text
        );
    } else {
        // A failed run usually stopped before the containers were updated; say so.
        let note: String = if !c.docker_postponed.is_empty() {
            // V-172: the reason, not "no summary".
            format!("Docker updates postponed: {}", c.docker_postponed)
        } else if !c.pull_failed.is_empty() {
            // V-220: the reason, not "an earlier step failed".
            format!("pull failed: {}; no container was updated", c.pull_failed)
        } else if c.aio_updated {
            // AIO changed its containers; only AXIOM's summary is missing (V-169).
            "no summary (the update step failed; AIO updated its containers, see below)".to_owned()
        } else if input.outcome == Outcome::Failed {
            "no report (an earlier step failed; the containers may not have been updated)"
                .to_owned()
        } else {
            "no report".to_owned()
        };
        let _ = write!(
            html,
            "<b>{}</b> {}<br/>",
            font(BLUE, "Containers"),
            font(GREY, &escape(&note))
        );
        let _ = write!(text, "\n\nContainers · {note}");
    }
    if !c.pull_failed.is_empty() && (c.counts.is_some() || !c.wt_text.is_empty()) {
        // V-221: the other projects were updated; these stayed as they were.
        let note = format!("Not pulled, left as they were: {}", c.pull_failed);
        let _ = write!(html, "{}<br/>", font(GREY, &escape(&note)));
        let _ = write!(text, "\n{note}");
    }
    if !c.docker_postponed.is_empty() && (c.counts.is_some() || !c.wt_text.is_empty()) {
        // V-172: images were checked or restored, the Docker packages still wait.
        let note = format!("Docker updates postponed: {}", c.docker_postponed);
        let _ = write!(html, "{}<br/>", font(GREY, &escape(&note)));
        let _ = write!(text, "\n{note}");
    }

    let mut footer = Footer::default();
    if !c.nextcloud_new.is_empty() || !c.aio_html.is_empty() || c.aio_backup_seen {
        if !c.nextcloud_old.is_empty()
            && !c.nextcloud_new.is_empty()
            && c.nextcloud_old != c.nextcloud_new
        {
            let _ = write!(
                html,
                "{} <b>{}</b> {} → <b>{}</b><br/>",
                font(GREEN, "▲"),
                font(BLUE, "Nextcloud"),
                escape(&c.nextcloud_old),
                escape(&c.nextcloud_new)
            );
            let _ = write!(
                text,
                "\nNextcloud {} → {}",
                c.nextcloud_old, c.nextcloud_new
            );
        } else if !c.nextcloud_new.is_empty() {
            let _ = write!(text, "\nNextcloud {} · unchanged", c.nextcloud_new);
        }
        // What was kept safe goes to the footer (V-099): the Borg line adds
        // up every archive of the night, AIO's included.
        html.push_str(&c.aio_html);
        text.push_str(&c.aio_text);
    }

    html.push_str(&c.wp_html);
    text.push_str(&c.wp_text);
    for (name, old, new) in &c.installed {
        let _ = write!(
            html,
            "{} <b>{}</b> {} → <b>{}</b><br/>",
            font(GREEN, "▲"),
            font(BLUE, &escape(name)),
            escape(old),
            escape(new)
        );
        let _ = write!(text, "\n{name} {old} → {new}");
    }
    for hint in &c.hints {
        let _ = write!(html, "{} {}<br/>", font(BLUE, "ⓘ"), escape(hint));
        let _ = write!(text, "\nⓘ {hint}");
    }

    if !c.snapshot_warning.is_empty() {
        // With a snapshot of the night only the cleanup failed.
        let line = if c.snapshot.is_empty() {
            format!(
                "Timeshift snapshot failed: {}. The updates ran without a fresh way back.",
                c.snapshot_warning
            )
        } else {
            format!(
                "Timeshift cleanup failed: {}. The snapshot of this night exists.",
                c.snapshot_warning
            )
        };
        let _ = write!(html, "{} <b>{}</b><br/>", font(YELLOW, "■"), escape(&line));
        let _ = write!(text, "\n\n{line}");
    }

    let mut apt_shown = c.apt_names.clone();
    apt_shown.extend(c.apt_libs.iter().cloned());
    if !apt_shown.is_empty() {
        let plural = if apt_shown.len() == 1 { "" } else { "s" };
        let list = apt_shown.join(", ");
        let _ = write!(text, "\napt: {} package{plural} ({list})", apt_shown.len());
        let _ = write!(
            html,
            "{} <b>{}</b> <b>{} package{plural}</b> {}<br/>",
            font(GREEN, "▲"),
            font(BLUE, "apt"),
            apt_shown.len(),
            font(GREY, &format!("({})", escape(&list)))
        );
    }

    if !c.app_names.is_empty() {
        let plural = if c.app_names.len() == 1 { "" } else { "s" };
        let line = format!("{} app{plural}", c.app_names.len());
        let list = c.app_names.join(", ");
        let _ = write!(text, "\nNextcloud apps: {line} ({list})");
        let _ = write!(
            html,
            "{} <b>{}</b> <b>{line}</b> {}<br/>",
            font(GREEN, "▲"),
            font(BLUE, "Nextcloud apps"),
            font(GREY, &format!("({})", escape(&list)))
        );
    }

    if let Some((big, small)) = borg_summary(&c) {
        let line = match (big.is_empty(), small.is_empty()) {
            (false, false) => format!("{big} {small}"),
            (false, true) => big,
            (true, _) => small,
        };
        footer.backup.push(line);
    }

    if !c.snapshot.is_empty() {
        footer
            .copies
            .push(format!("Timeshift {}", snapshot_time(&c.snapshot)));
    }

    if let Some((state, value)) = c.offsite.split_once('|') {
        let hours = value.parse::<u64>().unwrap_or(0) / 3600;
        // A deviation is not footer: it gets a line of its own.
        let mut own_line = |color: &str, line: &str| {
            let _ = write!(html, "{} <b>{}</b><br/>", font(color, "■"), escape(line));
            let _ = write!(text, "\n\n{line}");
        };
        match state {
            "pulled" => footer.offsite.push(value.to_owned()),
            "stale" => {
                footer.offsite.push(value.to_owned());
                own_line(YELLOW, &format!("Offsite: {STALE_COPY}"));
            }
            "ok" => footer.copies.push(format!("Offsite ✔ {hours} h ago")),
            "running" => footer
                .copies
                .push(format!("Offsite: still running, last copy {hours} h ago")),
            // Normal once in a while (the router reconnects every morning);
            // the Pi tries again and alerts by itself (V-188).
            "retry" => footer.copies.push(format!(
                "Offsite: the last try broke off, last copy {hours} h ago"
            )),
            "late" => own_line(YELLOW, &format!("Offsite: no pull for {hours} h")),
            _ => own_line(
                RED,
                &format!("Offsite: the last session failed {hours} h ago"),
            ),
        }
    }

    let steps = steps_line(input.summary);
    let _ = write!(html, "<hr/><font data-mx-color=\"{GREY}\">");
    text.push('\n');
    for (label, items) in [
        ("Backup", &footer.backup),
        ("Offsite", &footer.offsite),
        ("Copies", &footer.copies),
    ] {
        if !items.is_empty() {
            let line = format!("{label}: {}", items.join(" · "));
            let _ = write!(html, "{}<br/>", escape(&line));
            let _ = write!(text, "\n{line}");
        }
    }
    let _ = write!(html, "{}<br/>", escape(&steps.line));
    let _ = write!(text, "\n{}", steps.line);
    if let Some(note) = &steps.note {
        let _ = write!(html, "{}<br/>", escape(note));
        let _ = write!(text, "\n{note}");
    }
    if !c.other.is_empty() {
        let also = format!("Also: {}", c.other);
        let _ = write!(html, "{}<br/>", escape(&also));
        let _ = write!(text, "\n{also}");
    }
    let _ = write!(html, "{}</font>", escape(&meta));
    let _ = write!(text, "\n{meta}");
    Ok(Message { text, html })
}

/// The footer lines of the message (V-099): what is safe, then the steps.
#[derive(Default)]
struct Footer {
    /// AIO and Borg, one line.
    backup: Vec<String>,
    /// Timeshift and the second copy, one line.
    copies: Vec<String>,
    /// The copy the Pi fetched after this night (V-189).
    offsite: Vec<String>,
}

const STALE_COPY: &str = "copied, but the backups of the server are older than allowed";

/// The message about a copy that came after the nightly message (V-189).
#[must_use]
pub fn copy_message(line: &str, stale: bool, hostname: &str, stamp: &str) -> Message {
    let meta = if hostname.is_empty() {
        stamp.to_owned()
    } else {
        format!("{hostname} · {stamp}")
    };
    let (color, note) = if stale {
        (YELLOW, format!("{STALE_COPY}\n"))
    } else {
        (GREEN, String::new())
    };
    let shown = if stale {
        format!("{}<br/>", escape(STALE_COPY))
    } else {
        String::new()
    };
    Message {
        html: format!(
            "<h3>{} AXIOM offsite copy completed</h3>{shown}{}<br/><hr/>{}",
            font(color, "●"),
            escape(line),
            font(GREY, &escape(&meta))
        ),
        text: format!("{note}{line}\n\n{meta}"),
    }
}

/// The steps of the night in one short line.
struct Steps {
    line: String,
    /// Text that came after the last step (a note about the Pi, a hint).
    note: Option<String>,
}

/// `Steps: backup 1m 40s · updates 10m 43s`, a failed one marked
/// `✖ updates failed (exit 3) 1s`. The summary of the night is
/// `Nightly run took T. name: word, duration; …` (or `Nightly run: …`);
/// anything that does not look like that stays as it is.
fn steps_line(summary: &str) -> Steps {
    let plain = || Steps {
        line: summary.to_owned(),
        note: None,
    };
    let body = if let Some(rest) = summary.strip_prefix("Nightly run took ") {
        match rest.split_once(". ") {
            Some((_, body)) => body,
            None => return plain(),
        }
    } else if let Some(rest) = summary.strip_prefix("Nightly run: ") {
        rest
    } else {
        return plain();
    };
    let mut items = Vec::new();
    let mut note = None;
    let pieces: Vec<&str> = body.split("; ").collect();
    for (index, piece) in pieces.iter().enumerate() {
        let Some((name, rest)) = piece.split_once(": ") else {
            return plain();
        };
        let Some((word, tail)) = rest.split_once(", ") else {
            return plain();
        };
        let word_ok = word == "ok"
            || word.starts_with("postponed (night ")
            || (word.ends_with(')')
                && (word.starts_with("FAILED (exit status ")
                    || word.starts_with("WARNING (exit status ")));
        let duration_len = tail.split_inclusive('s').next().map_or(0, str::len);
        let (duration, after) = tail.split_at(duration_len);
        let duration_ok = !duration.is_empty()
            && duration
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == ' ' || matches!(ch, 'h' | 'm' | 's'));
        if !word_ok
            || !duration_ok
            || name.is_empty()
            || !name.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-')
        {
            return plain();
        }
        if !after.trim().is_empty() {
            if index + 1 != pieces.len() {
                return plain();
            }
            note = Some(after.trim().to_owned());
        }
        let code = word.rsplit(' ').next().unwrap_or("").trim_end_matches(')');
        items.push(if word == "ok" {
            format!("{name} {duration}")
        } else if let Some(nights) = word.strip_prefix("postponed (night ") {
            // V-204: nothing was done, and it says how often in a row
            format!(
                "⏸ {name} postponed (night {})",
                nights.trim_end_matches(')')
            )
        } else if word.starts_with("WARNING") {
            format!("⚠ {name} warning (exit {code}) {duration}")
        } else {
            format!("✖ {name} failed (exit {code}) {duration}")
        });
    }
    Steps {
        line: format!("Steps: {}", items.join(" · ")),
        note,
    }
}

/// The one backup line of the night (V-127, V-128): total size and the
/// rest. The archive of AXIOM and those of AIO are added up; names are
/// left out, size and time say enough.
fn borg_summary(c: &Collected) -> Option<(String, String)> {
    let numbers =
        |text: &str| -> Option<Vec<u64>> { text.split('|').map(|n| n.parse().ok()).collect() };
    let aio = numbers(&c.aio_stats).filter(|n| n.len() == 4);
    let own = numbers(&c.backup_bytes).filter(|n| n.len() == 2);
    let has_own = !c.backup_archive.is_empty() || !c.backup_size.is_empty();
    if !has_own && aio.is_none() {
        return None;
    }
    let mut seconds = c.backup_seconds.parse::<u64>().ok();
    let mut archives = if has_own { c.backup_count.max(1) } else { 0 };
    let mut sizes = c
        .backup_size
        .split_once('|')
        .map(|(total, new)| (total.to_owned(), new.to_owned()));
    let mut note = "";
    if let Some(aio) = &aio {
        archives += aio[3];
        seconds = Some(seconds.unwrap_or(0).saturating_add(aio[2]));
        let (original, new) = own.map_or((0, 0), |n| (n[0], n[1]));
        sizes = Some((
            borg_size(original.saturating_add(aio[0])),
            borg_size(new.saturating_add(aio[1])),
        ));
    } else if c.aio_backup_seen && !c.backup_repository.is_empty() {
        note = "without the AIO archive";
    }
    let big = sizes.as_ref().map_or(String::new(), |s| s.0.clone());
    let mut small = Vec::new();
    if let Some((_, new)) = &sizes {
        small.push(format!("({new} new)"));
    }
    if let Some(seconds) = seconds {
        small.push(format_duration(seconds));
    }
    if archives > 1 {
        small.push(format!("{archives} archives"));
    }
    if !note.is_empty() {
        small.push(note.to_owned());
    }
    Some((big, small.join(" · ")))
}

#[cfg(test)]
mod tests;

/// `YYYY-MM-DD`, as the build dates of images come.
fn is_day(text: &str) -> bool {
    text.len() == 10
        && text.char_indices().all(|(i, c)| match i {
            4 | 7 => c == '-',
            _ => c.is_ascii_digit(),
        })
}

/// "v1.2 → v1.3" (or just the new one) from the image labels, empty if
/// the new version is unknown or the same as the old one.
fn version_change(old: &str, new: &str) -> String {
    if new.is_empty() || old == new {
        String::new()
    } else if old.is_empty() {
        new.to_owned()
    } else {
        format!("{old} → {new}")
    }
}

#[cfg(test)]
mod version_tests {
    use super::version_change;

    #[test]
    fn a_version_change_is_shown_only_when_it_tells_something() {
        assert_eq!(version_change("v1.0", "v1.1"), "v1.0 → v1.1");
        assert_eq!(version_change("", "v1.1"), "v1.1");
        assert_eq!(version_change("v1.1", "v1.1"), "");
        assert_eq!(version_change("v1.0", ""), "");
    }
}
