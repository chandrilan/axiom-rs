//! Checks of running things: Docker, stacks, systemd, storage, RAID,
//! resources, HTTP and TLS.

use super::{AIO_CORE_CONTAINERS, Ctx, LOAD_FACTOR, default_services};
use crate::exec::{Command, Output, Status};
use crate::fsutil;
use crate::monitor::state::state_file;
use crate::monitor::{CheckResult, HttpEntry};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::time::Duration;

/// What the keys of these checks begin with; the grouping by cause in
/// `monitor::state` reads the same names (V-245).
pub(crate) const CONTAINER: &str = "container:";
pub(crate) const STACK: &str = "stack:";
pub(crate) const HTTP: &str = "http:";

const INSPECT_FORMAT: &str = "{{.Name}}|{{.State.Status}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}|{{.HostConfig.RestartPolicy.Name}}";

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Runs a program; `None` if it cannot start, did not finish in time or failed.
fn succeeded(ctx: &Ctx, program: &str, args: &[&str], limit: u64) -> Option<Output> {
    ctx.runner
        .run(&Command::new(program, args, secs(limit)))
        .ok()
        .filter(Output::success)
}

/// The stdout of a successful command, if it ran.
pub(super) fn succeeded_text(
    ctx: &Ctx,
    program: &str,
    args: &[&str],
    limit: u64,
) -> Option<String> {
    succeeded(ctx, program, args, limit).map(|o| o.stdout)
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.is_empty()).collect()
}

/// A stopped AIO core container alerts after this many seconds without any
/// running maintenance, whatever the number of monitor runs or the grace
/// period say (V-179).
pub(crate) const AIO_DOWN_ALERT_AFTER: i64 = 900;

/// The AIO core containers that are not running (and are not stopped for a
/// backup). The first run that sees them down records the time; the alert
/// follows `AIO_DOWN_ALERT_AFTER` seconds later. 2026-12-20: Nextcloud was
/// down after the night and nobody was told for a long time (V-179).
fn aio_core_down(ctx: &Ctx, down: &[&str]) -> Vec<CheckResult> {
    let file = state_file(&ctx.paths, "aio-core-down");
    if down.is_empty() {
        let _ = fs::remove_file(&file);
        return Vec::new();
    }
    let since = crate::kv::epoch(&file, "since")
        .filter(|s| *s <= ctx.now)
        .unwrap_or_else(|| {
            let _ = fsutil::write_atomic(&file, format!("since={}\n", ctx.now).as_bytes(), 0o600);
            ctx.now
        });
    let waited = ctx.now - since;
    down.iter()
        .map(|name| {
            let key = format!("{CONTAINER}{name}");
            if waited >= AIO_DOWN_ALERT_AFTER {
                CheckResult::fail_now(
                    &key,
                    &format!("the container is not running (for {} minutes)", waited / 60),
                )
            } else {
                CheckResult::ok(&key)
            }
        })
        .collect()
}

pub(super) fn docker(ctx: &Ctx) -> Vec<CheckResult> {
    let mut out = Vec::new();
    if succeeded(ctx, "docker", &["info"], 20).is_none() {
        return vec![CheckResult::fail_now(
            "docker:daemon",
            "the Docker daemon does not answer",
        )];
    }
    out.push(CheckResult::ok("docker:daemon"));
    let Some(ps) = succeeded(ctx, "docker", &["ps", "--format", "{{.Names}}"], 20) else {
        out.push(CheckResult::fail(
            "docker:list",
            "the list of running containers cannot be read",
        ));
        return out;
    };
    out.push(CheckResult::ok("docker:list"));
    let running: BTreeSet<&str> = lines(&ps.stdout).into_iter().collect();
    let mut core_down = Vec::new();
    let core: &[&str] = if ctx.options.without_aio {
        &[]
    } else {
        &AIO_CORE_CONTAINERS
    };
    for name in core
        .iter()
        .copied()
        .chain(ctx.list.containers.iter().map(String::as_str))
    {
        if running.contains(name) {
            continue;
        }
        // While the AIO Borg backup runs, the Nextcloud containers are stopped on purpose.
        if name.starts_with("nextcloud-aio-") && running.contains("nextcloud-aio-borgbackup") {
            continue;
        }
        if core.contains(&name) {
            core_down.push(name);
            continue;
        }
        out.push(CheckResult::fail(
            &format!("{CONTAINER}{name}"),
            "the container is not running",
        ));
    }
    out.extend(aio_core_down(ctx, &core_down));
    let Some(all) = succeeded(ctx, "docker", &["ps", "-aq"], 20) else {
        out.push(CheckResult::fail(
            "docker:container-list",
            "the list of all containers cannot be read",
        ));
        return out;
    };
    let ids = lines(&all.stdout);
    if ids.is_empty() {
        return out;
    }
    let mut args = vec!["inspect", "--format", INSPECT_FORMAT];
    args.extend(&ids);
    let Some(details) = succeeded(ctx, "docker", &args, 30) else {
        out.push(CheckResult::fail(
            "docker:container-details",
            "the state of all containers cannot be read",
        ));
        return out;
    };
    out.extend(container_states(ctx, &details.stdout, ids.len()));
    out
}

/// One result per container from `docker inspect` lines
/// `name|state|health|restart-policy`.
fn container_states(ctx: &Ctx, details: &str, expected: usize) -> Vec<CheckResult> {
    let mut out = Vec::new();
    let mut counted = 0;
    for line in details.lines() {
        let mut f = line.split('|');
        let name = f.next().unwrap_or("").trim_start_matches('/');
        let (status, health, policy) = (
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
        );
        if name.is_empty() {
            continue;
        }
        counted += 1;
        if ctx
            .list
            .ignore_containers
            .as_ref()
            .is_some_and(|re| re.is_match(name))
        {
            continue;
        }
        let key = format!("{CONTAINER}{name}");
        match status {
            "restarting" => out.push(CheckResult::fail(&key, "restart loop")),
            "running" if health == "unhealthy" => out.push(CheckResult::fail(
                &key,
                "running, but its health check reports unhealthy",
            )),
            "running" => out.push(CheckResult::ok(&key)),
            "paused" => out.push(CheckResult::fail(&key, "paused")),
            "exited" | "dead" | "created" => {
                if matches!(policy, "always" | "unless-stopped") {
                    out.push(CheckResult::fail(&key, &format!("stopped ({status})")));
                }
            }
            other => out.push(CheckResult::fail(
                &key,
                &format!(
                    "unexpected container state: {}",
                    if other.is_empty() { "unknown" } else { other }
                ),
            )),
        }
    }
    if counted != expected {
        out.push(CheckResult::fail(
            "docker:container-details",
            &format!("Docker returned details for {counted} of {expected} containers"),
        ));
    }
    out
}

pub(super) fn stacks(ctx: &Ctx) -> Vec<CheckResult> {
    let Ok(files) =
        crate::lists::entries_quiet(&ctx.paths, crate::lists::List::ManagedCompose, false)
    else {
        return vec![CheckResult::fail_now(
            "stack:list",
            "the managed Compose list is missing, unsafe or unreadable",
        )];
    };
    let mut out = Vec::new();
    let mut entries = 0;
    let stopped = crate::monitor::stopped::list(&ctx.paths);
    for file in files.iter().map(String::as_str) {
        entries += 1;
        let name = std::path::Path::new(file)
            .parent()
            .and_then(|p| p.file_name())
            .map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let key = format!("{STACK}{name}");
        // V-325: stopped on purpose.
        if stopped.contains(&name) {
            out.push(CheckResult::ok(&key));
            continue;
        }
        let path = ctx.paths.root().join(file.trim_start_matches('/'));
        if !path.is_file() {
            out.push(CheckResult::fail(
                &key,
                &format!("the Compose file {file} is missing"),
            ));
            continue;
        }
        let args = [
            "compose",
            "-f",
            file,
            "ps",
            "--services",
            "--status",
            "running",
        ];
        match succeeded(ctx, "docker", &args, 40) {
            None => out.push(CheckResult::fail(
                &key,
                "the state of the stack cannot be read",
            )),
            Some(o) if lines(&o.stdout).is_empty() => out.push(CheckResult::fail(
                &key,
                "no service of this managed stack is running",
            )),
            Some(_) => out.push(CheckResult::ok(&key)),
        }
    }
    if entries == 0 {
        out.push(CheckResult::fail_now(
            "stack:list",
            "no managed Compose projects are configured",
        ));
    }
    out
}

pub(super) fn systemd(ctx: &Ctx) -> Vec<CheckResult> {
    let mut out = Vec::new();
    for unit in default_services(&ctx.options)
        .iter()
        .copied()
        .chain(ctx.list.services.iter().map(String::as_str))
    {
        let key = format!("service:{unit}");
        if succeeded(ctx, "systemctl", &["is-active", "--quiet", unit], 10).is_some() {
            out.push(CheckResult::ok(&key));
        } else {
            out.push(CheckResult::fail(&key, "the systemd unit is not active"));
        }
    }
    let run = ctx.runner.run(&Command::new(
        "systemctl",
        &crate::failedunits::ARGS,
        secs(10),
    ));
    match run {
        Ok(o) if o.success() && crate::failedunits::parse(&o.stdout).is_err() => {
            let reason = crate::failedunits::parse(&o.stdout).unwrap_err();
            out.push(CheckResult::fail(
                "systemd:failed",
                &format!("the list of failed units has an unknown format ({reason})"),
            ));
        }
        Ok(o) if o.success() => {
            let failed = crate::failedunits::parse(&o.stdout).unwrap_or_default();
            if failed.is_empty() {
                out.push(CheckResult::ok("systemd:failed"));
            } else {
                out.push(CheckResult::fail(
                    "systemd:failed",
                    &format!("failed units: {} ", failed.join(" ")),
                ));
            }
        }
        other => {
            let code = other.ok().and_then(|o| o.code()).unwrap_or(1);
            out.push(CheckResult::fail(
                "systemd:failed",
                &format!("the list of failed units cannot be read (exit status {code})"),
            ));
        }
    }
    out
}

/// Percentage in the fifth column of the second line of `df -P` output.
pub(crate) fn df_percent(text: &str) -> Option<u64> {
    let field = text.lines().nth(1)?.split_whitespace().nth(4)?;
    field.trim_end_matches('%').parse().ok()
}

/// A file system without inode counts (Btrfs) shows `-`: nothing to check.
pub(crate) fn df_has_no_inodes(text: &str) -> bool {
    text.lines()
        .nth(1)
        .and_then(|l| l.split_whitespace().nth(4))
        == Some("-")
}

pub(super) fn storage(ctx: &Ctx) -> Vec<CheckResult> {
    let backup = ctx.paths.backup_mount();
    let root = ctx.paths.root().to_string_lossy().into_owned();
    let data = ctx.paths.data_mount();
    let mut points = vec![backup.as_path()];
    points.extend(data.as_deref());
    let mut out = mounts(ctx, &points);
    let mut limits = vec![(root, 90)];
    limits.extend(data.map(|data| (data.to_string_lossy().into_owned(), 90)));
    limits.push((backup.to_string_lossy().into_owned(), 92));
    out.extend(space(ctx, &limits));
    out
}

/// The disk and the system card of a storage-node (V-085).
pub(super) fn pi_storage(ctx: &Ctx) -> Vec<CheckResult> {
    let disk = ctx.paths.root().join(
        ctx.options
            .storage_mount
            .as_deref()
            .unwrap_or_else(|| std::path::Path::new(crate::pi::MOUNT))
            .to_string_lossy()
            .trim_start_matches('/'),
    );
    let root = ctx.paths.root().to_string_lossy().into_owned();
    let mut out = mounts(ctx, &[&disk]);
    // A disk that is gone: the kernel says why (V-133), in the message itself.
    if out.iter().any(|r| !r.ok) {
        let hint = kernel_hint(&succeeded_text(ctx, "dmesg", &[], 30).unwrap_or_default());
        if !hint.is_empty() {
            for result in out.iter_mut().filter(|r| !r.ok) {
                *result = CheckResult::fail_now(
                    &result.key,
                    &format!("{} (kernel: {hint})", result.detail),
                );
            }
        }
    }
    out.extend(space(
        ctx,
        &[(root, 90), (disk.to_string_lossy().into_owned(), 92)],
    ));
    out
}

/// The last lines of the kernel log that tell about a disk, USB, the file
/// system or the power supply, in one short line.
pub(super) fn kernel_hint(log: &str) -> String {
    const WORDS: [&str; 9] = [
        "usb",
        "sd",
        "ata",
        "btrfs",
        "i/o error",
        "disconnect",
        "reset",
        "voltage",
        "mmc",
    ];
    let mut picked: Vec<&str> = log
        .lines()
        .filter(|l| {
            let lower = l.to_ascii_lowercase();
            WORDS.iter().any(|w| lower.contains(w))
        })
        .collect();
    let start = picked.len().saturating_sub(2);
    picked.drain(..start);
    let text = picked
        .iter()
        .map(|l| {
            l.trim().trim_start_matches(|c: char| {
                c == '[' || c.is_ascii_digit() || c == '.' || c == ' ' || c == ']'
            })
        })
        .collect::<Vec<_>>()
        .join(" | ");
    text.chars().take(160).collect()
}

fn mounts(ctx: &Ctx, points: &[&std::path::Path]) -> Vec<CheckResult> {
    let mut out = Vec::new();
    let display = |p: &std::path::Path| {
        let root = ctx.paths.root();
        format!("/{}", p.strip_prefix(root).unwrap_or(p).display())
    };
    for path in points {
        let (shown, arg) = (display(path), path.to_string_lossy().into_owned());
        let key = format!("mount:{shown}");
        if succeeded(ctx, "mountpoint", &["-q", &arg], 10).is_none() {
            out.push(CheckResult::fail_now(&key, "not mounted"));
            continue;
        }
        let options = succeeded(ctx, "findmnt", &["-rno", "OPTIONS", "--target", &arg], 10)
            .map(|o| o.stdout.trim().to_owned())
            .filter(|o| !o.is_empty());
        match options {
            None => out.push(CheckResult::fail(&key, "mount options cannot be read")),
            Some(o) if o.split(',').any(|x| x == "ro") => out.push(CheckResult::fail_now(
                &key,
                "mounted read-only (I/O error?)",
            )),
            Some(_) => out.push(CheckResult::ok(&key)),
        }
    }
    out
}

fn space(ctx: &Ctx, specs: &[(String, u64)]) -> Vec<CheckResult> {
    let mut out = Vec::new();
    let display = |p: &std::path::Path| {
        let root = ctx.paths.root();
        format!("/{}", p.strip_prefix(root).unwrap_or(p).display())
    };
    for (arg, limit) in specs {
        let limit = *limit;
        let shown = display(std::path::Path::new(arg));
        let used = succeeded(ctx, "df", &["-P", arg], 15).and_then(|o| df_percent(&o.stdout));
        let Some(used) = used else {
            out.push(CheckResult::fail(
                &format!("disk:{shown}"),
                "df returned nothing (timeout or mount problem)",
            ));
            continue;
        };
        if used >= limit {
            out.push(CheckResult::fail_now(
                &format!("disk:{shown}"),
                &format!("{used}% used (limit {limit}%)"),
            ));
        } else {
            out.push(CheckResult::ok(&format!("disk:{shown}")));
        }
        let inode_output = succeeded(ctx, "df", &["-Pi", arg], 15).map(|o| o.stdout);
        let key = format!("inodes:{shown}");
        match inode_output {
            Some(text) if df_has_no_inodes(&text) => out.push(CheckResult::ok(&key)),
            Some(text) => match df_percent(&text) {
                Some(i) if i >= ctx.options.limits.inode_percent => out.push(
                    CheckResult::fail_now(&key, &format!("{i}% of the inodes are used")),
                ),
                Some(_) => out.push(CheckResult::ok(&key)),
                None => out.push(CheckResult::fail(&key, "the inode usage cannot be read")),
            },
            None => out.push(CheckResult::fail(&key, "df -i returned nothing")),
        }
    }
    out
}

pub(super) fn raid(ctx: &Ctx) -> Vec<CheckResult> {
    let text = match fs::read_to_string(ctx.paths.mdstat()) {
        Ok(text) => text,
        // No RAID support in the kernel: the mount checks cover the rest.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(_) => {
            return vec![CheckResult::fail(
                "raid:mdstat",
                "/proc/mdstat cannot be read; the RAID state is unknown",
            )];
        }
    };
    let mut bad = String::new();
    let mut device = "";
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.len() >= 3 && words[0].starts_with("md") && words[1] == ":" {
            device = words[0];
            if words[2] == "inactive" {
                let _ = write!(bad, "{device}(inactive) ");
            }
        }
        if let Some(last) = words.last()
            && last.starts_with('[')
            && last.ends_with(']')
            && last.len() > 2
            && last[1..last.len() - 1]
                .chars()
                .all(|c| c == 'U' || c == '_')
            && last.contains('_')
        {
            let _ = write!(bad, "{device}(degraded) ");
        }
    }
    if bad.is_empty() {
        vec![CheckResult::ok("raid:mdstat")]
    } else {
        vec![CheckResult::fail_now(
            "raid:mdstat",
            &format!("RAID problem: {bad}"),
        )]
    }
}

/// Whether the machine suffers from its load: little memory available or
/// the swap nearly full (V-157). `None`: it only works hard.
fn strain(ctx: &Ctx) -> Option<String> {
    let meminfo = fs::read_to_string(ctx.paths.proc_dir().join("meminfo")).ok()?;
    let kb = |name: &str| {
        meminfo
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|r| r.split_whitespace().next())
            .and_then(|v| v.parse::<u64>().ok())
    };
    if let Some(available) = kb("MemAvailable:")
        && available / 1024 < ctx.options.limits.memory_min_mb
    {
        return Some(format!("only {} MB of memory available", available / 1024));
    }
    let (total, free) = (kb("SwapTotal:")?, kb("SwapFree:")?);
    (total > 0 && free.saturating_mul(10) < total)
        .then(|| format!("swap {} percent used", (total - free) * 100 / total))
}

pub(super) fn resources(ctx: &Ctx) -> Vec<CheckResult> {
    let mut out = Vec::new();
    let cores: u64 = succeeded(ctx, "nproc", &[], 5)
        .and_then(|o| o.stdout.trim().parse().ok())
        .unwrap_or(1);
    let load = fs::read_to_string(ctx.paths.proc_dir().join("loadavg"))
        .ok()
        .and_then(|t| t.split_whitespace().nth(2).map(str::to_owned))
        .filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit() || b == b'.'));
    match load.and_then(|l| l.parse::<f64>().ok().map(|v| (l, v))) {
        Some((text, value)) => {
            #[allow(clippy::cast_precision_loss)]
            let limit = cores as f64 * LOAD_FACTOR;
            // Over the limit for `LOAD_MINUTES` (the monitor runs every 10 minutes).
            let runs = u32::try_from(ctx.settings.load_minutes.div_ceil(10)).unwrap_or(3);
            let expected = crate::monitor::expect::active(&ctx.paths, ctx.now);
            // V-157 (5): load is the purpose of the server (import,
            // transcoding, borg reading); it is an alarm only when the
            // machine suffers: little memory or the swap nearly full.
            let strain = strain(ctx);
            if value > limit && strain.is_none() {
                out.push(CheckResult::ok("res:load"));
            } else if let Some(phase) = expected.filter(|_| value > limit) {
                if value > limit * 2.0 {
                    out.push(CheckResult::fail_after(
                        "res:load",
                        &format!(
                            "15 minute load {text} on {cores} cores is above even the expected load phase (limit {:.1}), {}",
                            limit * 2.0,
                            strain.as_deref().unwrap_or("under strain")
                        ),
                        runs,
                    ));
                } else {
                    let _ = phase;
                    out.push(CheckResult::ok("res:load"));
                }
            } else if value > limit {
                out.push(CheckResult::fail_after(
                    "res:load",
                    &format!(
                        "15 minute load {text} on {cores} cores, {}",
                        strain.as_deref().unwrap_or("under strain")
                    ),
                    runs,
                ));
            } else {
                out.push(CheckResult::ok("res:load"));
            }
        }
        None => out.push(CheckResult::fail(
            "res:load",
            "the load average cannot be read",
        )),
    }
    let available = fs::read_to_string(ctx.paths.proc_dir().join("meminfo"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("MemAvailable:"))
                .and_then(|r| r.split_whitespace().next().map(str::to_owned))
        })
        .and_then(|kb| kb.parse::<u64>().ok())
        .map(|kb| kb / 1024);
    match available {
        None => out.push(CheckResult::fail(
            "res:memory",
            "available memory cannot be read",
        )),
        Some(mb) if mb < ctx.options.limits.memory_min_mb => out.push(CheckResult::fail(
            "res:memory",
            &format!("only {mb} MB of memory are available"),
        )),
        Some(_) => out.push(CheckResult::ok("res:memory")),
    }
    out.extend(trends(ctx));
    out.extend(heat(ctx));
    out.extend(busy(ctx));
    out
}

/// Processor or a disk too warm (V-423). Without a sensor nothing is checked.
fn heat(ctx: &Ctx) -> Vec<CheckResult> {
    let found = crate::web::sample::temperatures(ctx.paths.root());
    [
        (
            "temp:cpu",
            "processor",
            "temp.cpu",
            ctx.settings.temp_cpu_warn,
        ),
        (
            "temp:disk",
            "warmest disk",
            "temp.disk",
            ctx.settings.temp_disk_warn,
        ),
    ]
    .into_iter()
    .filter(|(.., limit)| *limit > 0)
    .filter_map(|(check, what, key, limit)| {
        let degrees = found.iter().find(|(k, _)| k == key)?.1;
        #[allow(clippy::cast_precision_loss)]
        let too_warm = degrees >= limit as f64;
        Some(if too_warm {
            CheckResult::fail_after(
                check,
                &format!("the {what} is at {degrees:.0} °C (limit {limit} °C)"),
                2,
            )
        } else {
            CheckResult::ok(check)
        })
    })
    .collect()
}

/// The processor full for a long time (V-423), from the values of the cockpit:
/// every quarter of the time above 90 percent.
fn busy(ctx: &Ctx) -> Option<CheckResult> {
    let minutes = ctx.settings.cpu_busy_minutes;
    if minutes == 0 {
        return None;
    }
    let step = i64::try_from(minutes * 60 / 4).ok()?;
    let seen = crate::web::seconds::recent(&ctx.paths, ctx.now, step, 4);
    let values: Vec<f64> = seen["avg"]["cpu"]
        .as_array()?
        .iter()
        .filter_map(serde_json::Value::as_f64)
        .collect();
    // Without the cockpit there is nothing to judge.
    if values.is_empty() {
        return None;
    }
    let full = values.len() == 4 && values.iter().all(|v| *v > 90.0);
    let expected = crate::monitor::expect::active(&ctx.paths, ctx.now).is_some();
    Some(if full && !expected {
        CheckResult::fail(
            "res:cpu",
            &format!("the processor has been above 90 percent for {minutes} minutes"),
        )
    } else {
        CheckResult::ok("res:cpu")
    })
}

/// So far ahead a memory or swap that fills is reported.
const AHEAD_HOURS: f64 = 6.0;

/// Seconds until `total` is reached, by a straight line through the values
/// (step number, value); `None` if they do not rise.
fn until_full(points: &[(f64, f64)], step: f64, total: f64) -> Option<f64> {
    #[allow(clippy::cast_precision_loss)]
    let n = points.len() as f64;
    let (x, y) = points
        .iter()
        .fold((0.0, 0.0), |(x, y), p| (x + p.0 / n, y + p.1 / n));
    let (above, below) = points.iter().fold((0.0, 0.0), |(a, b), p| {
        (a + (p.0 - x) * (p.1 - y), b + (p.0 - x) * (p.0 - x))
    });
    let slope = above / below / step;
    let last = points.last()?.1;
    (slope > 0.0).then(|| (total - last).max(0.0) / slope)
}

/// Memory or swap that will run out if it goes on as in the last three hours
/// (V-384); the disks have their own forecast.
fn trends(ctx: &Ctx) -> Vec<CheckResult> {
    let meminfo = fs::read_to_string(ctx.paths.proc_dir().join("meminfo")).unwrap_or_default();
    let total = |key: &str| {
        meminfo
            .lines()
            .find_map(|l| {
                l.strip_prefix(key)?
                    .split_whitespace()
                    .next()?
                    .parse::<f64>()
                    .ok()
            })
            .map(|kib| kib * 1024.0)
            .filter(|t| *t > 0.0)
    };
    let seen = crate::web::seconds::recent(&ctx.paths, ctx.now, 600, 18);
    [
        ("trend:memory", "memory", "MemTotal:", "mem.used"),
        ("trend:swap", "swap", "SwapTotal:", "swap.used"),
    ]
    .into_iter()
    .map(|(check, what, field, column)| {
        let points: Vec<(f64, f64)> = seen["avg"][column]
            .as_array()
            .into_iter()
            .flatten()
            .zip(0u32..)
            .filter_map(|(v, i)| Some((f64::from(i), v.as_f64()?)))
            .collect();
        // Two hours of values, and already four fifths used.
        let soon = total(field)
            .filter(|all| points.len() >= 12 && points.last().is_some_and(|p| p.1 > all * 0.8))
            .and_then(|all| until_full(&points, 600.0, all))
            .filter(|seconds| *seconds < AHEAD_HOURS * 3600.0);
        match soon {
            Some(seconds) => CheckResult::fail_after(
                check,
                &format!(
                    "the {what} keeps filling and is used up in about {:.1} hours",
                    seconds / 3600.0
                ),
                3,
            ),
            None => CheckResult::ok(check),
        }
    })
    .collect()
}

pub(super) fn http(ctx: &Ctx, entry: &HttpEntry) -> CheckResult {
    let key = format!("{HTTP}{}", entry.name);
    let command = Command::new(
        "curl",
        &[
            "--silent",
            "--max-time",
            "10",
            "--connect-timeout",
            "5",
            "--retry",
            "1",
            "--retry-delay",
            "3",
            "--user-agent",
            "axiom-monitor",
            "--write-out",
            "\n%{http_code}",
            &entry.url,
        ],
        secs(30),
    );
    let Ok(output) = ctx.runner.run(&command) else {
        return CheckResult::fail(&key, &format!("{}: curl exit status 127", entry.name));
    };
    if output.status != Status::Exited(0) {
        let reason = match output.code() {
            Some(6) => "DNS error".to_owned(),
            Some(7) => "connection refused".to_owned(),
            Some(35 | 51 | 58 | 60) => "TLS error".to_owned(),
            Some(28) | None => "timeout".to_owned(),
            Some(n) => format!("curl exit status {n}"),
        };
        return CheckResult::fail(&key, &format!("{}: {reason}", entry.name));
    }
    let (body, code) = output
        .stdout
        .rsplit_once('\n')
        .unwrap_or(("", output.stdout.as_str()));
    let code = code.trim();
    // No codes: an endpoint of `healthcheck.urls`, judged like `curl -f`.
    let expected = if entry.codes.is_empty() {
        code.parse::<u16>().is_ok_and(|n| (100..400).contains(&n))
    } else {
        entry.codes.iter().any(|c| c == code)
    };
    if !expected {
        return CheckResult::fail(
            &key,
            &format!(
                "{}: HTTP {code} (expected: {})",
                entry.name,
                entry.codes.join(" ")
            ),
        );
    }
    if let Some(pattern) = &entry.pattern
        && !pattern.is_match(body)
    {
        return CheckResult::fail(
            &key,
            &format!(
                "{}: the response does not contain the expected content",
                entry.name
            ),
        );
    }
    CheckResult::ok(&key)
}

/// Epoch of `Jan 18 06:04:16 2027 GMT` (openssl `notAfter`).
pub(super) fn parse_not_after(text: &str) -> Option<i64> {
    let value = text.trim().split_once('=')?.1;
    let words: Vec<&str> = value.split_whitespace().collect();
    if words.len() < 4 {
        return None;
    }
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| *m == words[0])?;
    let day: i8 = words[1].parse().ok()?;
    let mut time = words[2].split(':');
    let (h, m, s): (i8, i8, i8) = (
        time.next()?.parse().ok()?,
        time.next()?.parse().ok()?,
        time.next()?.parse().ok()?,
    );
    let year: i16 = words[3].parse().ok()?;
    let date =
        jiff::civil::DateTime::new(year, i8::try_from(month + 1).ok()?, day, h, m, s, 0).ok()?;
    jiff::tz::TimeZone::UTC
        .to_timestamp(date)
        .ok()
        .map(jiff::Timestamp::as_second)
}

pub(super) fn tls(ctx: &Ctx, host: &str) -> CheckResult {
    let key = format!("tls:{host}");
    let connect = format!("{host}:443");
    let certificate = ctx
        .runner
        .run(&Command::new(
            "openssl",
            &["s_client", "-servername", host, "-connect", &connect],
            secs(15),
        ))
        .ok()
        .map(|o| o.stdout);
    let end = certificate.and_then(|cert| {
        let command = Command::new("openssl", &["x509", "-noout", "-enddate"], secs(10))
            .stdin(cert.into_bytes());
        ctx.runner.run(&command).ok().filter(Output::success)
    });
    let Some(expiry) = end.and_then(|o| parse_not_after(&o.stdout)) else {
        return CheckResult::fail(&key, "the certificate cannot be read");
    };
    let days = (expiry - ctx.now) / 86_400;
    if days < ctx.options.limits.tls_min_days {
        CheckResult::fail_now(&key, &format!("the certificate expires in {days} days"))
    } else {
        CheckResult::ok(&key)
    }
}

/// Beginning of the key of a container that starts again and again.
pub(crate) const RESTARTS: &str = "restarts:";
/// Beginning of the key of a container that ran out of memory.
pub(crate) const OOM: &str = "oom:";

/// V-358: containers that fall over. Only the findings are listed.
pub fn mishaps(ctx: &Ctx) -> Vec<CheckResult> {
    if !crate::web::enabled(&ctx.paths) {
        return Vec::new();
    }
    let (restarts, memory) = crate::web::server::falling(&ctx.paths, ctx.now);
    let restarts = restarts.into_iter().map(|(name, n)| {
        CheckResult::fail_now(
            &format!("{RESTARTS}{name}"),
            &format!("Docker started it again {n} times within an hour (docker logs {name})"),
        )
    });
    let memory = memory.into_iter().map(|(name, n)| {
        let times = if n == 1 {
            "a process".to_owned()
        } else {
            format!("{n} processes")
        };
        CheckResult::fail_now(
            &format!("{OOM}{name}"),
            &format!("the kernel ended {times} because the memory was used up"),
        )
    });
    restarts.chain(memory).collect()
}

#[cfg(test)]
mod tests {
    use super::until_full;

    #[test]
    fn a_rising_line_says_when_it_is_full_and_a_level_one_nothing() {
        let rising: Vec<(f64, f64)> = (0..6)
            .map(|i| (f64::from(i), 100.0 + 10.0 * f64::from(i)))
            .collect();
        assert!((until_full(&rising, 600.0, 210.0).unwrap() - 3600.0).abs() < 1e-6);
        assert_eq!(until_full(&[(0.0, 5.0), (1.0, 5.0)], 600.0, 10.0), None);
    }
}
