//! Upstream release files (V-093): once a day the release file of a
//! project is fetched and compared with our compose file; a differing
//! `image:` line of the watched service is reported. (New versions of the
//! software itself are the job of `versions.d`.) A failed fetch is no
//! alarm; three weeks without a success are.

use super::Ctx;
use crate::exec::Command;
use crate::monitor::state::state_file;
use crate::monitor::{CheckResult, UpstreamWatch};
use crate::versions::source::service_image;
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

const DAY: i64 = 86_400;
const SILENT_LIMIT: i64 = 21 * DAY;
/// Size limit of a fetched file.
const MAX_BYTES: usize = 1 << 20;

/// Fetches the release file once a day into the cache.
fn refresh(ctx: &Ctx, watch: &UpstreamWatch, cache: &std::path::Path) {
    if crate::kv::epoch(cache, "checked_at").is_some_and(|t| ctx.now - t < DAY && t <= ctx.now) {
        return;
    }
    let url = format!(
        "https://github.com/{}/releases/latest/download/{}",
        watch.repo, watch.asset
    );
    let args = [
        "-fsSL",
        "--max-time",
        "30",
        "--max-filesize",
        "1048576",
        &url,
    ];
    let fetched = ctx
        .runner
        .run(&Command::new("curl", &args, Duration::from_secs(40)))
        .ok()
        .filter(crate::exec::Output::success)
        .map(|o| o.stdout)
        .filter(|body| body.len() <= MAX_BYTES);
    let old_ok = crate::kv::epoch(cache, "ok_at");
    let since = crate::kv::epoch(cache, "since").unwrap_or(ctx.now);
    let mut text = format!("format=1\nchecked_at={}\nsince={since}\n", ctx.now);
    // The tag of the release is not asked for: GitHub redirects the file to
    // an address without it (server, 2026-12-22: nothing was ever compared).
    let found = fetched.and_then(|body| service_image(&body, &watch.service));
    if let Some(image) = found {
        let _ = write!(text, "ok_at={}\nimage={image}\n", ctx.now);
    } else {
        if let Some(ok) = old_ok {
            let _ = writeln!(text, "ok_at={ok}");
        }
        if let Some(image) = crate::kv::value(cache, "image") {
            let _ = writeln!(text, "image={image}");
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
    let silent = crate::kv::epoch(&cache, "ok_at")
        .or_else(|| crate::kv::epoch(&cache, "since"))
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
    let Some(image) = crate::kv::value(&cache, "image") else {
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
                "the image of {} differs from the latest release of {}: ours {ours}, theirs {image} (https://github.com/{}/releases/latest)",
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
    out
}
