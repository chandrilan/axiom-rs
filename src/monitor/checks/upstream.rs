//! Upstream release files (V-093): once a day the release file of a
//! project is fetched and compared with our compose file; a differing
//! `image:` line of the watched service and a new major version are
//! reported. A failed fetch is no alarm; three weeks without a success are.

use super::Ctx;
use crate::exec::Command;
use crate::monitor::state::{read_epoch, read_value, state_file};
use crate::monitor::{CheckResult, UpstreamWatch};
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

const DAY: i64 = 86_400;
const SILENT_LIMIT: i64 = 21 * DAY;
/// Size limit of a fetched file.
const MAX_BYTES: usize = 1 << 20;
const MARK: &str = "@@axiom-url@@";

/// The `image:` of a service in a compose text (without digest and quotes).
#[must_use]
pub fn service_image(text: &str, service: &str) -> Option<String> {
    let mut inside = false;
    let mut in_services = false;
    for line in text.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() || trimmed.trim_start().starts_with('#') {
            continue;
        }
        let indent = trimmed.len() - trimmed.trim_start().len();
        if indent == 0 {
            in_services = trimmed.starts_with("services:");
            inside = false;
        } else if in_services && indent <= 4 && trimmed.trim_start().ends_with(':') {
            inside = trimmed.trim_start().trim_end_matches(':') == service;
        } else if inside && let Some(value) = trimmed.trim_start().strip_prefix("image:") {
            let value = value.split('#').next().unwrap_or("").trim();
            let value = value.trim_matches(|c| c == '"' || c == '\'');
            let value = value.split('@').next().unwrap_or("");
            return (!value.is_empty()).then(|| value.to_owned());
        }
    }
    None
}

/// The major version of a tag (`v3` and `3.1.2` give 3).
fn major(tag: &str) -> Option<u64> {
    let digits: String = tag
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// The release tag in the final URL `.../download/<tag>/<asset>`.
fn release_tag(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("/releases/download/")?;
    let tag = rest.split('/').next()?;
    (!tag.is_empty()
        && tag.len() <= 40
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+')))
    .then(|| tag.to_owned())
}

/// Fetches the release file once a day into the cache.
fn refresh(ctx: &Ctx, watch: &UpstreamWatch, cache: &std::path::Path) {
    if read_epoch(cache, "checked_at").is_some_and(|t| ctx.now - t < DAY && t <= ctx.now) {
        return;
    }
    let url = format!(
        "https://github.com/{}/releases/latest/download/{}",
        watch.repo, watch.asset
    );
    let format = format!("{MARK}%{{url_effective}}");
    let args = [
        "-fsSL",
        "--max-time",
        "30",
        "--max-filesize",
        "1048576",
        "-w",
        &format,
        &url,
    ];
    let fetched = ctx
        .runner
        .run(&Command::new("curl", &args, Duration::from_secs(40)))
        .ok()
        .filter(crate::exec::Output::success)
        .and_then(|o| {
            let (body, final_url) = o.stdout.rsplit_once(MARK)?;
            (body.len() <= MAX_BYTES).then(|| (body.to_owned(), final_url.trim().to_owned()))
        });
    let old_ok = read_epoch(cache, "ok_at");
    let since = read_epoch(cache, "since").unwrap_or(ctx.now);
    let mut text = format!("format=1\nchecked_at={}\nsince={since}\n", ctx.now);
    let found = fetched.and_then(|(body, final_url)| {
        Some((
            service_image(&body, &watch.service)?,
            release_tag(&final_url)?,
        ))
    });
    if let Some((image, tag)) = found {
        let _ = write!(text, "ok_at={}\nimage={image}\ntag={tag}\n", ctx.now);
    } else {
        if let Some(ok) = old_ok {
            let _ = writeln!(text, "ok_at={ok}");
        }
        for key in ["image", "tag"] {
            if let Some(value) = read_value(cache, key) {
                let _ = writeln!(text, "{key}={value}");
            }
        }
    }
    let _ = crate::fsutil::write_atomic(cache, text.as_bytes(), 0o600);
}

/// The findings of all `[[monitor.upstream]]` entries.
pub(super) fn upstream(ctx: &Ctx) -> Vec<CheckResult> {
    let mut out = Vec::new();
    for watch in &ctx.list.upstream {
        out.extend(one(ctx, watch));
    }
    out
}

fn one(ctx: &Ctx, watch: &UpstreamWatch) -> Vec<CheckResult> {
    let name = &watch.name;
    let cache = state_file(&ctx.paths, &format!("upstream-{name}"));
    refresh(ctx, watch, &cache);
    let mut out = Vec::new();
    let fetch_key = format!("upstream:{name}:fetch");
    // Three weeks without a success, counted from the last success or the first try.
    let silent = read_epoch(&cache, "ok_at")
        .or_else(|| read_epoch(&cache, "since"))
        .is_some_and(|t| ctx.now - t > SILENT_LIMIT);
    out.push(if silent {
        CheckResult::fail_now(
            &fetch_key,
            &format!(
                "the release file of {} could not be fetched for three weeks (GitHub unreachable?)",
                watch.repo
            ),
        )
    } else {
        CheckResult::ok(&fetch_key)
    });
    let (Some(image), Some(tag)) = (read_value(&cache, "image"), read_value(&cache, "tag")) else {
        return out;
    };
    let local = fs::read_to_string(ctx.paths.root().join(watch.compose.trim_start_matches('/')))
        .ok()
        .and_then(|text| service_image(&text, &watch.service));
    let key = format!("upstream:{name}:image");
    out.push(match local {
        Some(ours) if ours == image => CheckResult::ok(&key),
        Some(ours) => CheckResult::fail_now(
            &key,
            &format!(
                "the image of {} differs from release {tag} of {}: ours {ours}, theirs {image} (https://github.com/{}/releases/tag/{tag})",
                watch.service, watch.repo, watch.repo
            ),
        ),
        None => CheckResult::fail_now(
            &key,
            &format!(
                "the service {} was not found in {}",
                watch.service, watch.compose
            ),
        ),
    });
    let key = format!("upstream:{name}:major");
    let running = ctx
        .runner
        .run(&Command::new(
            "docker",
            &[
                "inspect",
                "--format",
                "{{.Config.Image}}",
                watch.container.as_str(),
            ],
            Duration::from_secs(20),
        ))
        .ok()
        .filter(crate::exec::Output::success)
        .map(|o| o.stdout.trim().to_owned());
    let running_tag = running
        .as_deref()
        .and_then(|i| i.rsplit_once(':'))
        .map(|(_, t)| t);
    match (running_tag.and_then(major), major(&tag)) {
        (Some(have), Some(latest)) if latest > have => out.push(CheckResult::fail_now(
            &key,
            &format!(
                "{} {tag} is out: a new major version (running v{have}); read the release notes before the jump (https://github.com/{}/releases/tag/{tag})",
                watch.repo, watch.repo
            ),
        )),
        _ => out.push(CheckResult::ok(&key)),
    }
    out
}
