//! Coverage of the backup (V-162): what runs on the server and sits in no
//! backup target.
//!
//! The backup lists are checked for entries that do not exist; this is the
//! other direction. It reads the mounts of the running containers, the
//! Compose directories, the mount points below `/srv` (and the RAID) and the
//! folders on the data disk (V-510), and names every path that no target
//! contains. Deliberate exclusions go
//! into `coverage-ignore.list` in the configuration directory, one per
//! line as `<path>  # <reason>`; a line without a reason is an error.

use crate::error::{Error, Result};
use crate::exec::{Command, Runner};
use crate::lists::{self, List};
use crate::paths::Paths;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::Duration;

/// The list of deliberate exclusions, inside the configuration directory.
pub const IGNORE_FILE: &str = "coverage-ignore.list";

/// Where the Compose directories live.
const COMPOSE_ROOT: &str = "opt/docker";

/// Mount sources that are not data of the server.
const SYSTEM_PREFIXES: [&str; 10] = [
    "/var/run",
    "/run",
    "/proc",
    "/sys",
    "/dev",
    "/tmp",
    "/etc/localtime",
    "/etc/timezone",
    "/etc/hosts",
    "/etc/resolv.conf",
];

/// Containers of Nextcloud AIO: their data belongs to the AIO backup.
const AIO_PREFIX: &str = "nextcloud-aio-";

/// The export for the Pi is a bind mount of the backup itself.
const OFFSITE_EXPORT: &str = "/srv/axiom-offsite-export";

/// One path without a backup target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    /// What uses it, for example `container nextcloud` or `Compose directory`.
    pub used_by: Vec<String>,
}

/// The result of one scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// How many distinct paths were looked at.
    pub checked: usize,
    /// How many of them an exclusion explains.
    pub ignored: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A mount of a container or a mount point: covered by a target above it.
    Data,
    /// A Compose directory: a target inside it counts as covered, too.
    Compose,
}

/// Whether `path` is `base` or lies below it.
fn within(path: &str, base: &str) -> bool {
    let base = base.trim_end_matches('/');
    path == base
        || path
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The exclusions: `(path, reason)`.
///
/// # Errors
/// Configuration error for a line without a reason or without an absolute
/// path.
pub fn read_ignore(paths: &Paths) -> Result<Vec<(String, String)>> {
    let file = paths.config_dir().join(IGNORE_FILE);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = format!("{}:{}", file.display(), number + 1);
        let Some((path, reason)) = line.split_once('#') else {
            return Err(Error::config(format!(
                "{at}: the exclusion needs a reason after '#'."
            )));
        };
        let (path, reason) = (path.trim(), reason.trim());
        if reason.is_empty() {
            return Err(Error::config(format!("{at}: the reason is empty.")));
        }
        if !path.starts_with('/') {
            return Err(Error::config(format!(
                "{at}: {path} is not an absolute path."
            )));
        }
        out.push((path.trim_end_matches('/').to_owned(), reason.to_owned()));
    }
    Ok(out)
}

/// Adds `path  # reason` to the exclusion list (V-211), after the same checks
/// that reading it makes; a path that is already listed stays as it is.
///
/// # Errors
/// A usage error for a relative path, an empty reason or a line break; the
/// write error otherwise.
pub fn add_ignore(paths: &Paths, path: &str, reason: &str) -> Result<String> {
    let (path, reason) = (path.trim().trim_end_matches('/'), reason.trim());
    if !path.starts_with('/') || path.contains(['\n', '#']) {
        return Err(Error::usage(format!(
            "{path:?} is not an absolute path (no '#', no line break)."
        )));
    }
    if reason.is_empty() || reason.contains('\n') {
        return Err(Error::usage(
            "Usage: axiom backup coverage --ignore /path \"reason\"",
        ));
    }
    let listed = read_ignore(paths)?;
    if listed.iter().any(|(p, _)| p == path) {
        return Ok(format!("{path} is already excluded."));
    }
    let file = paths.config_dir().join(IGNORE_FILE);
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let _ = writeln!(text, "{path}  # {reason}");
    crate::fsutil::write_atomic(&file, text.as_bytes(), 0o644)?;
    Ok(format!("{path} is now excluded ({reason})."))
}

fn run_docker(runner: &dyn Runner, args: &[&str]) -> Result<String> {
    let output = runner
        .run(&Command::new("docker", args, Duration::from_secs(30)))
        .map_err(|e| Error::failure(format!("docker cannot be started: {e}")))?;
    if output.success() {
        Ok(output.stdout)
    } else {
        Err(Error::failure(format!(
            "docker {} failed: the Docker daemon does not answer.",
            args.first().copied().unwrap_or("")
        )))
    }
}

/// One mount of a container.
struct Mount {
    /// The path on the host.
    source: String,
    /// The path inside the container.
    destination: String,
    /// An anonymous volume (a 64-digit hexadecimal name), created by a
    /// `VOLUME` line of the image.
    anonymous: bool,
}

fn is_anonymous_volume(kind: &str, name: &str) -> bool {
    kind == "volume" && name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `(container, mounts)` of the running containers.
fn container_mounts(runner: &dyn Runner) -> Result<Vec<(String, Vec<Mount>)>> {
    let ids = run_docker(runner, &["ps", "-q"])?;
    let ids: Vec<&str> = ids.lines().filter(|l| !l.is_empty()).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "inspect",
        "--format",
        "{{.Name}}|{{range .Mounts}}{{.Type}},{{.Name}},{{.Destination}},{{.Source}};{{end}}",
    ];
    args.extend(ids);
    let text = run_docker(runner, &args)?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let (name, mounts) = line.split_once('|')?;
            Some((
                name.trim_start_matches('/').to_owned(),
                mounts
                    .split(';')
                    .filter_map(|mount| {
                        let mut fields = mount.splitn(4, ',');
                        let (kind, volume, destination, source) = (
                            fields.next()?,
                            fields.next()?,
                            fields.next()?,
                            fields.next()?,
                        );
                        source.starts_with('/').then(|| Mount {
                            source: source.to_owned(),
                            destination: destination.to_owned(),
                            anonymous: is_anonymous_volume(kind, volume),
                        })
                    })
                    .collect(),
            ))
        })
        .collect())
}

/// Whether the directory holds no file at all (only directories, maybe
/// none). An unreadable directory is not empty: it is reported.
fn has_only_directories(dir: &std::path::Path, depth: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if !is_dir || depth == 0 || !has_only_directories(&entry.path(), depth - 1) {
            return false;
        }
    }
    true
}

/// Where AIO's containers see Nextcloud's data directory.
const AIO_DATA: &str = "/mnt/ncdata";

/// V-510: the folders on the data disk that no path of `known` contains. One
/// with a known path inside is looked into, so that the rest of it is named.
/// Empty folders and AXIOM's own are left out.
fn data_folders(paths: &Paths, known: &[&str]) -> Vec<String> {
    let Some(mount) = paths.data_mount() else {
        return Vec::new();
    };
    let Ok(relative) = mount.strip_prefix(paths.root()) else {
        return Vec::new();
    };
    let mut todo = vec![format!("/{}", relative.display())];
    let top = todo[0].clone();
    let mut out = Vec::new();
    while let Some(folder) = todo.pop() {
        let on_disk = paths.root().join(folder.trim_start_matches('/'));
        for entry in std::fs::read_dir(on_disk).into_iter().flatten().flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let own = name.starts_with(".axiom") || (folder == top && name == "lost+found");
            if own || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let path = format!("{folder}/{name}");
            if known.iter().any(|k| within(&path, k)) {
                // Named by the caller if it is only an exclusion.
                out.push(path);
            } else if known.iter().any(|k| within(k, &path)) {
                todo.push(path);
            } else if !has_only_directories(&entry.path(), 16) {
                out.push(path);
            }
        }
    }
    out
}

/// Mount points below `/srv` and the RAID, from `/proc/mounts`.
fn mount_points(paths: &Paths) -> Vec<String> {
    let text = std::fs::read_to_string(paths.proc_dir().join("mounts")).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (device, point) = (fields.next()?, fields.next()?);
            let wanted = device.starts_with("/dev/md") || point.starts_with("/srv/");
            (wanted && point != "/" && !within(point, OFFSITE_EXPORT)).then(|| point.to_owned())
        })
        .collect()
}

fn compose_directories(paths: &Paths) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(paths.root().join(COMPOSE_ROOT)) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| format!("/{COMPOSE_ROOT}/{}", e.file_name().to_string_lossy()))
        .collect();
    out.sort();
    out
}

/// Scans the server and compares it with the backup targets.
///
/// # Errors
/// The Docker daemon does not answer, or a list or the exclusion file is
/// invalid.
pub fn scan(runner: &dyn Runner, paths: &Paths) -> Result<Report> {
    let targets = lists::entries_quiet(paths, List::BackupTargets, false)?;
    let ignore = read_ignore(paths)?;
    let mut found: BTreeMap<String, (Kind, BTreeSet<String>)> = BTreeMap::new();
    let mut add = |path: &str, kind: Kind, who: String| {
        let path = path.trim_end_matches('/');
        if path.is_empty() || SYSTEM_PREFIXES.iter().any(|p| within(path, p)) {
            return;
        }
        let entry = found
            .entry(path.to_owned())
            .or_insert((kind, BTreeSet::new()));
        entry.1.insert(who);
    };
    let explained = |path: &str| {
        targets.iter().any(|t| within(path, t)) || ignore.iter().any(|(i, _)| within(path, i))
    };
    let mut aio_data: Vec<String> = Vec::new();
    for (name, mounts) in container_mounts(runner)? {
        if name.starts_with(AIO_PREFIX) {
            let data = mounts.iter().filter(|m| m.destination == AIO_DATA);
            aio_data.extend(data.map(|m| m.source.clone()));
            continue;
        }
        for mount in &mounts {
            // V-175: Docker creates an anonymous volume for a `VOLUME` line of
            // the image even if the data lies in a volume below it. While it
            // is empty and such a covered mount exists, it is no finding; the
            // ID changes with every new container, so an exclusion would not hold.
            let hollow = mount.anonymous
                && has_only_directories(
                    &paths.root().join(mount.source.trim_start_matches('/')),
                    16,
                )
                && mounts.iter().any(|other| {
                    other.destination != mount.destination
                        && within(&other.destination, &mount.destination)
                        && explained(&other.source)
                });
            if !hollow {
                add(&mount.source, Kind::Data, format!("container {name}"));
            }
        }
    }
    for dir in compose_directories(paths) {
        add(&dir, Kind::Compose, "Compose directory".to_owned());
    }
    for point in mount_points(paths) {
        add(&point, Kind::Data, "mount point".to_owned());
    }
    let known: Vec<&str> = targets
        .iter()
        .chain(&aio_data)
        .map(String::as_str)
        .chain(ignore.iter().map(|(path, _)| path.as_str()))
        .collect();
    for folder in data_folders(paths, &known) {
        // AIO's own backup holds its data directory.
        if !aio_data.iter().any(|d| within(&folder, d)) {
            add(&folder, Kind::Data, "folder on the data disk".to_owned());
        }
    }
    let mut report = Report {
        checked: found.len(),
        ..Report::default()
    };
    for (path, (kind, who)) in found {
        let covered = targets
            .iter()
            .any(|t| within(&path, t) || (kind == Kind::Compose && within(t, &path)));
        if covered {
            continue;
        }
        if ignore.iter().any(|(i, _)| within(&path, i)) {
            report.ignored += 1;
            continue;
        }
        report.findings.push(Finding {
            path,
            used_by: who.into_iter().collect(),
        });
    }
    Ok(report)
}

/// The text of `axiom backup coverage`.
#[must_use]
pub fn render(report: &Report) -> String {
    let mut text = format!(
        "{} path(s) looked at, {} explained by {IGNORE_FILE}.\n",
        report.checked, report.ignored
    );
    if report.findings.is_empty() {
        text.push_str("Every path is in a backup target or deliberately excluded.\n");
        return text;
    }
    text.push_str("In no backup target:\n");
    for finding in &report.findings {
        let _ = writeln!(text, "  {}  ({})", finding.path, finding.used_by.join(", "));
    }
    let _ = writeln!(
        text,
        "Add each to the services or the backup targets, or exclude it with a reason in /etc/axiom/{IGNORE_FILE}."
    );
    text
}

/// The paths of the findings in one line, for the monitor.
#[must_use]
pub fn summary(report: &Report) -> String {
    let shown: Vec<&str> = report
        .findings
        .iter()
        .take(5)
        .map(|f| f.path.as_str())
        .collect();
    let more = report.findings.len().saturating_sub(shown.len());
    let tail = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!(
        "{} path(s) in no backup target: {}{tail}; see 'axiom backup coverage'",
        report.findings.len(),
        shown.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    fn server(targets: &str) -> Bench {
        let b = Bench::new();
        b.write(
            "etc/axiom/config.toml",
            &format!("[backup]\ntargets = [{targets}]\n"),
        );
        b.write(
            "proc/mounts",
            "/dev/md0 /srv/data ext4 rw 0 0\n/dev/sda1 / ext4 rw 0 0\n",
        );
        b.write("opt/docker/blog/compose.yml", "services: {}\n");
        b.write("opt/docker/wiki/compose.yml", "services: {}\n");
        b.route("docker ps -q", "a1\nb2\n");
        b.route(
            "docker inspect --format {{.Name}}|{{range .Mounts}}{{.Type}},{{.Name}},{{.Destination}},{{.Source}};{{end}} a1 b2",
            "/blog|bind,,/data,/opt/docker/blog/data;bind,,/var/run/docker.sock,/var/run/docker.sock;\n/wiki|bind,,/data,/srv/data/wiki;volume,wiki_cache,/cache,/var/lib/docker/volumes/wiki_cache/_data;\n",
        );
        b
    }

    fn paths_of(report: &Report) -> Vec<&str> {
        report.findings.iter().map(|f| f.path.as_str()).collect()
    }

    #[test]
    fn a_volume_that_no_target_contains_is_named_with_the_container_that_uses_it() {
        let b = server("\"/opt/docker\", \"/srv/data\"");
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        assert_eq!(
            paths_of(&report),
            ["/var/lib/docker/volumes/wiki_cache/_data"]
        );
        assert_eq!(report.findings[0].used_by, ["container wiki"]);
        let text = render(&report);
        assert!(text.contains("In no backup target:"), "{text}");
        assert!(summary(&report).starts_with("1 path(s) in no backup target"));
    }

    #[test]
    fn everything_below_a_target_is_covered_and_the_socket_is_no_data() {
        let b = server("\"/opt/docker\", \"/srv/data\", \"/var/lib/docker/volumes\"");
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        assert!(report.findings.is_empty(), "{report:?}");
        assert!(render(&report).contains("Every path is in a backup target"));
    }

    #[test]
    fn a_target_inside_a_compose_directory_covers_it_but_not_a_mount_above_it() {
        let b = server("\"/opt/docker/blog/data\", \"/opt/docker/wiki\", \"/srv/data/wiki\"");
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        let found = paths_of(&report);
        assert!(!found.contains(&"/opt/docker/blog"), "{found:?}");
        assert!(found.contains(&"/srv/data"), "{found:?}");
    }

    #[test]
    fn a_deliberate_exclusion_with_a_reason_is_counted_and_one_without_is_an_error() {
        let b = server("\"/opt/docker\", \"/srv/data\"");
        b.write(
            "etc/axiom/coverage-ignore.list",
            "# caches\n/var/lib/docker/volumes/wiki_cache  # rebuilt on start\n",
        );
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        assert!(report.findings.is_empty());
        assert_eq!(report.ignored, 1);
        b.write(
            "etc/axiom/coverage-ignore.list",
            "/var/lib/docker/volumes/wiki_cache\n",
        );
        let error = scan(b.runner.as_ref(), &b.paths).unwrap_err();
        assert!(
            error.message().contains("needs a reason"),
            "{}",
            error.message()
        );
    }

    #[test]
    fn the_containers_of_nextcloud_aio_belong_to_the_aio_backup() {
        let b = server("\"/opt/docker\", \"/srv/data\", \"/var/lib/docker/volumes\"");
        b.route("docker ps -q", "n1\n");
        b.route(
            "docker inspect --format {{.Name}}|{{range .Mounts}}{{.Type}},{{.Name}},{{.Destination}},{{.Source}};{{end}} n1",
            "/nextcloud-aio-database|bind,,/db,/mnt/aio/db;\n",
        );
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        assert!(report.findings.is_empty(), "{report:?}");
    }

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// V-175: Postgres declares `VOLUME /var/lib/postgresql`; the data lies in
    /// a covered mount below it.
    fn postgres(b: &Bench, anonymous_files: bool, data_source: &str) {
        let dir = b
            .dir
            .path()
            .join(format!("var/lib/docker/volumes/{HEX}/_data/18"));
        std::fs::create_dir_all(&dir).unwrap();
        if anonymous_files {
            std::fs::write(dir.join("PG_VERSION"), "18").unwrap();
        }
        b.route("docker ps -q", "p1\n");
        b.route(
            "docker inspect --format {{.Name}}|{{range .Mounts}}{{.Type}},{{.Name}},{{.Destination}},{{.Source}};{{end}} p1",
            &format!(
                "/immich-postgres|volume,{HEX},/var/lib/postgresql,/var/lib/docker/volumes/{HEX}/_data;bind,,/var/lib/postgresql/18/docker,{data_source};\n"
            ),
        );
    }

    #[test]
    fn an_empty_anonymous_volume_above_a_covered_mount_is_no_finding() {
        let b = server("\"/opt/docker\", \"/srv/data\"");
        postgres(&b, false, "/srv/data/pg");
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        assert!(report.findings.is_empty(), "{report:?}");
    }

    #[test]
    fn an_anonymous_volume_with_a_file_is_still_a_finding() {
        let b = server("\"/opt/docker\", \"/srv/data\"");
        postgres(&b, true, "/srv/data/pg");
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        assert_eq!(
            paths_of(&report),
            [format!("/var/lib/docker/volumes/{HEX}/_data").as_str()]
        );
    }

    #[test]
    fn an_empty_anonymous_volume_is_a_finding_if_the_mount_below_it_is_not_covered_either() {
        let b = server("\"/opt/docker\", \"/srv/data\"");
        postgres(&b, false, "/mnt/elsewhere/pg");
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        let found = paths_of(&report);
        assert!(found.contains(&"/mnt/elsewhere/pg"), "{found:?}");
        assert!(
            found.contains(&format!("/var/lib/docker/volumes/{HEX}/_data").as_str()),
            "{found:?}"
        );
    }

    #[test]
    fn a_folder_on_the_data_disk_without_a_target_is_named() {
        // V-510: nothing mounts it, so only the disk itself tells.
        let b = server(
            "\"/opt/docker\", \"/srv/data\", \"/var/lib/docker\", \"/mnt/data-raid/photos\", \"/mnt/data-raid/site/inbox\"",
        );
        for file in [
            "photos/a",
            "site/inbox/a",
            "site/pages/a",
            "share/a",
            ".axiom-daily/day/a",
            "lost+found/a",
        ] {
            b.write(&format!("mnt/data-raid/{file}"), "x");
        }
        std::fs::create_dir_all(b.paths.root().join("mnt/data-raid/empty/deeper")).unwrap();
        let report = scan(b.runner.as_ref(), &b.paths).unwrap();
        assert_eq!(
            paths_of(&report),
            ["/mnt/data-raid/share", "/mnt/data-raid/site/pages"]
        );
        assert_eq!(report.findings[0].used_by, ["folder on the data disk"]);
    }

    #[test]
    fn a_silent_docker_daemon_is_an_error_and_not_an_empty_server() {
        let b = server("\"/opt/docker\"");
        b.route_exit("docker ps -q", 1, "");
        assert!(scan(b.runner.as_ref(), &b.paths).is_err());
    }

    #[test]
    fn an_exclusion_is_added_once_with_its_reason_and_read_back() {
        let b = Bench::new();
        b.write("etc/axiom/coverage-ignore.list", "/a  # first");
        let said = add_ignore(&b.paths, "/mnt/data-raid/", "mount point only").unwrap();
        assert!(said.contains("now excluded"), "{said}");
        let again = add_ignore(&b.paths, "/mnt/data-raid", "other").unwrap();
        assert!(again.contains("already"), "{again}");
        let listed = read_ignore(&b.paths).unwrap();
        assert_eq!(
            listed,
            [
                ("/a".to_owned(), "first".to_owned()),
                ("/mnt/data-raid".to_owned(), "mount point only".to_owned())
            ]
        );
        assert!(add_ignore(&b.paths, "relative", "x").is_err());
        assert!(add_ignore(&b.paths, "/x", " ").is_err());
    }
}
