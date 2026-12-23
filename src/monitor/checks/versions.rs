//! Versions (V-093): the findings of the files in `versions.d`. Every
//! newer version that a file asks to hear about is one finding; all new
//! findings of a run go out in one message. Fetching the newest versions
//! is silent when it fails; three weeks without a success is a finding.

use super::Ctx;
use crate::monitor::CheckResult;
use crate::versions::{self, Status, spec};

/// The findings of `versions.d`.
pub(super) fn versions(ctx: &Ctx) -> Vec<CheckResult> {
    let loaded = spec::load(&ctx.paths);
    let mut out = vec![if loaded.problems.is_empty() {
        CheckResult::ok("versions:files")
    } else {
        CheckResult::fail_now(
            "versions:files",
            &format!(
                "{}: {}",
                ctx.paths.versions_dir().display(),
                loaded.problems.join("; ")
            ),
        )
    }];
    if loaded.components.is_empty() {
        return out;
    }
    let database = ctx.paths.history_db();
    let history = database
        .is_file()
        .then(|| crate::history::History::open(&database).ok())
        .flatten();
    if versions::due(&ctx.paths, ctx.now) {
        versions::refresh(
            ctx.runner.as_ref(),
            &ctx.paths,
            &loaded.components,
            ctx.now,
            history.as_ref(),
        );
    }
    let rows = versions::rows(ctx.runner.as_ref(), &ctx.paths, &loaded.components, ctx.now);
    versions::record_unread(&ctx.paths, &rows, ctx.now);
    versions::record_installed(&ctx.paths, &rows, ctx.now, history.as_ref());
    for (row, status) in rows {
        let key = format!("versions:{}:update", row.id);
        out.push(match (status, &row.running, &row.latest) {
            (Status::Update, Some(running), Some(latest)) => CheckResult::fail_now(
                &key,
                &format!(
                    "{}: {} is out (running {}, reported at '{}'){}{}",
                    row.title,
                    latest.dotted(),
                    running.dotted(),
                    row.notify,
                    row.notes
                        .as_ref()
                        .map_or_else(String::new, |n| format!(": {n}")),
                    row.excerpt
                        .as_ref()
                        .map_or_else(String::new, |e| format!(" - {e}")),
                ),
            ),
            _ => CheckResult::ok(&key),
        });
        let key = format!("versions:{}:fetch", row.id);
        out.push(if row.silent {
            CheckResult::fail_now(
                &key,
                &format!(
                    "the newest version of {} could not be fetched for three weeks (source unreachable or changed?)",
                    row.title
                ),
            )
        } else {
            CheckResult::ok(&key)
        });
    }
    out
}
