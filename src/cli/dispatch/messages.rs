//! Messages and the web page.

use super::{Call, Write, fail, finish, ops, require_root, with_root, wrong_usage};

/// notifications and the web page.
#[allow(clippy::too_many_lines)] // one arm per command
pub(super) fn messages(call: &Call<'_>, out: &mut dyn Write, err: &mut dyn Write) -> Option<u8> {
    let Call {
        words,
        paths,
        owner,
        debug,
        clock,
        ..
    } = *call;
    Some(match words {
        ["notify", "test", rest @ ..] => {
            let (level, text) = match rest {
                [] => (Some(crate::notify::Level::Info), None),
                ["info", text @ ..] => (Some(crate::notify::Level::Info), text.first()),
                ["alert", text @ ..] => (
                    Some(crate::notify::Level::Alert(crate::notify::Why::ServiceDown)),
                    text.first(),
                ),
                [text] => (Some(crate::notify::Level::Info), Some(text)),
                _ => (None, None),
            };
            let too_many = matches!(rest, ["info" | "alert", _, _, ..]);
            let Some(level) = level.filter(|_| !too_many) else {
                return Some(wrong_usage(err, "notify", &words[1..]));
            };
            let text = text.map_or("This is a test message. No action is required.", |t| *t);
            let result = (|| {
                let services = ops::services(paths, owner, debug, clock)?;
                ops::notify_test(&services, paths, level, text)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        [
            "notify",
            "send",
            level @ ("info" | "both" | "alert"),
            subject,
            text @ ..,
        ] if text.len() <= 1 => {
            let result = (|| {
                require_root(owner)?;
                let services = ops::services(paths, owner, debug, clock)?;
                let text = text.first().copied().unwrap_or("");
                ops::notify_send(&services, paths, clock, level, subject, text)
            })();
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["notify", "history", rest @ ..] => {
            let days = match rest {
                [] => Some(7),
                [word] => crate::sent::days(word),
                _ => None,
            };
            let Some(days) = days else {
                return Some(wrong_usage(err, "notify", &words[1..]));
            };
            let result = crate::history::History::open(&paths.history_db())
                .and_then(|history| crate::sent::report(&history, &clock.zone, clock.now, days))
                .and_then(|text| Ok(write!(out, "{text}")?));
            match result {
                Ok(()) => 0,
                Err(error) => fail(err, &error),
            }
        }
        ["notify", "nightly-sample"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::nightly_sample(services, paths, clock)
            }),
        ),
        ["web", "update"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::web_update(services, paths, clock)
            }),
        ),
        ["web", "space"] => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::web_space(services, paths, clock)
            }),
        ),
        ["web", "enroll", rest @ ..] if matches!(rest, [] | ["--new"]) => finish(
            err,
            with_root(paths, owner, debug, clock, |services| {
                ops::web_enroll(services, paths, !rest.is_empty(), out)
            }),
        ),
        ["web", "feed"] => finish(
            err,
            require_root(owner).and_then(|()| ops::web_feed(paths, clock)),
        ),
        ["web", "count"] => finish(
            err,
            require_root(owner).and_then(|()| ops::web_count(paths)),
        ),
        ["web", "gate"] => finish(err, crate::web::gate::run()),
        _ => return None,
    })
}
