//! The sources of a version (V-093). Each kind returns a version text; the
//! common parser in [`super::parse`] turns it into numbers. Every fetch
//! goes through the [`Runner`], so tests use real answers as fixtures.

use super::parse::{Version, newest, parse};
use super::spec::{Component, Latest, Running};
use crate::exec::{Command, Output, Runner};
use crate::paths::Paths;
use regex::Regex;
use std::time::Duration;

/// Largest answer that is read.
const MAX_BYTES: usize = 1 << 20;

fn curl(runner: &dyn Runner, extra: &[&str], url: &str) -> Option<String> {
    let mut args = vec!["-fsSL", "--max-time", "30", "--max-filesize", "1048576"];
    args.extend_from_slice(extra);
    args.push(url);
    let out = runner
        .run(&Command::new("curl", &args, Duration::from_secs(40)))
        .ok()
        .filter(Output::success)?;
    (out.stdout.len() <= MAX_BYTES).then_some(out.stdout)
}

fn program(runner: &dyn Runner, program: &str, args: &[String]) -> Option<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = runner
        .run(&Command::new(program, &args, Duration::from_secs(30)))
        .ok()
        .filter(Output::success)?;
    Some(out.stdout)
}

fn atom_versions(body: &str, pattern: Option<&Regex>) -> Vec<Version> {
    let by_link = Regex::new(r#"<link[^>]*href="[^"]*/releases/tag/([^"]+)""#).unwrap();
    let by_title = Regex::new(r"(?s)<entry>.*?<title[^>]*>([^<]*)</title>").unwrap();
    let tags: Vec<&str> = by_link
        .captures_iter(body)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .collect();
    let tags = if tags.is_empty() {
        by_title
            .captures_iter(body)
            .filter_map(|c| c.get(1).map(|m| m.as_str()))
            .collect()
    } else {
        tags
    };
    tags.into_iter().filter_map(|t| parse(t, pattern)).collect()
}

fn registry_versions(body: &str, pattern: Option<&Regex>) -> Vec<Version> {
    let names = Regex::new(r#""name"\s*:\s*"([^"]+)""#).unwrap();
    let plain = Regex::new(r"^v?\d+(\.\d+)*$").unwrap();
    names
        .captures_iter(body)
        .filter_map(|c| c.get(1).map(|m| m.as_str()))
        .filter(|name| pattern.is_some() || plain.is_match(name))
        .filter_map(|name| parse(name, pattern))
        .collect()
}

/// The newest version of a component, not a pre-release.
#[must_use]
pub fn latest(runner: &dyn Runner, component: &Component) -> Option<Version> {
    let pattern = component.pattern.as_ref();
    match &component.latest {
        Latest::GithubRelease { repo } => {
            // The page of the latest release redirects to its tag; a
            // pre-release is never "latest".
            let url = format!("https://github.com/{repo}/releases/latest");
            let args = ["-o", "/dev/null", "-w", "%{url_effective}"];
            let end = curl(runner, &args, &url)?;
            let (_, tag) = end.rsplit_once("/releases/tag/")?;
            let found = parse(tag.trim(), pattern)?;
            (!found.pre).then_some(found)
        }
        Latest::Atom { url } => newest(atom_versions(&curl(runner, &[], url)?, pattern)),
        Latest::Registry { image } => {
            let url = format!(
                "https://hub.docker.com/v2/repositories/{image}/tags?page_size=100&ordering=last_updated"
            );
            newest(registry_versions(&curl(runner, &[], &url)?, pattern))
        }
        Latest::Url { url } => {
            let found = parse(&curl(runner, &[], url)?, pattern)?;
            (!found.pre).then_some(found)
        }
        Latest::Command {
            program: name,
            args,
        } => {
            let found = parse(&program(runner, name, args)?, pattern)?;
            (!found.pre).then_some(found)
        }
    }
}

/// The tag in an image reference (`ghcr.io/x/y:v1.2@sha256:…` gives `v1.2`).
fn image_tag(image: &str) -> Option<&str> {
    let image = image.split('@').next()?;
    let (name, tag) = image.rsplit_once(':')?;
    (!tag.contains('/') && !name.is_empty()).then_some(tag)
}

/// The running version of a component.
#[must_use]
pub fn running(runner: &dyn Runner, paths: &Paths, component: &Component) -> Option<Version> {
    let pattern = component.pattern.as_ref();
    match &component.running {
        Running::Container { container, label } => {
            let format = match label {
                Some(label) => format!("{{{{index .Config.Labels \"{label}\"}}}}"),
                None => "{{.Config.Image}}".to_owned(),
            };
            let args = [
                "inspect".to_owned(),
                "--format".into(),
                format,
                container.clone(),
            ];
            let out = program(runner, "docker", &args)?;
            let out = out.trim();
            let text = if label.is_some() {
                out
            } else {
                image_tag(out)?
            };
            parse(text, pattern)
        }
        Running::Log { container } => {
            let args = [
                "logs".to_owned(),
                "--tail".into(),
                "500".into(),
                container.clone(),
            ];
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = runner
                .run(&Command::new("docker", &args, Duration::from_secs(30)))
                .ok()
                .filter(Output::success)?;
            // The newest start line wins; containers log to either stream.
            let text = format!("{}\n{}", out.stdout, out.stderr);
            let last = pattern?.captures_iter(&text).last()?;
            parse(last.get(1)?.as_str(), None)
        }
        Running::OsRelease => {
            let text = std::fs::read_to_string(paths.root().join("etc/os-release")).ok()?;
            let line = text.lines().find_map(|l| l.strip_prefix("VERSION_ID="))?;
            parse(line.trim_matches('"'), None)
        }
        Running::Compose { file, service } => {
            let text =
                std::fs::read_to_string(paths.root().join(file.trim_start_matches('/'))).ok()?;
            let image = crate::monitor::checks::upstream::service_image(&text, service)?;
            parse(image_tag(&image)?, pattern)
        }
        Running::Command {
            program: name,
            args,
        } => parse(&program(runner, name, args)?, pattern),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use crate::versions::spec::load;

    fn component(b: &Bench, text: &str) -> Component {
        b.write("etc/axiom/versions.d/x.toml", text);
        load(&b.paths).components.remove(0)
    }

    #[test]
    fn the_newest_log_line_and_os_release_give_the_running_version() {
        let b = Bench::new();
        let c = component(
            &b,
            "[[component]]\npattern = 'lk-jwt-service version (\\S+)'\nlatest = { from = \"url\", url = \"https://example.org/v\" }\nrunning = { from = \"log\", container = \"lk-jwt\" }\n",
        );
        b.runner.route(
            "docker logs --tail 500 lk-jwt",
            Output::exited(0, "", "starting lk-jwt-service version 0.3.0\nrestart\nstarting lk-jwt-service version 0.4.1\nserving\n"),
        );
        assert_eq!(
            running(b.runner.as_ref(), &b.paths, &c).unwrap().numbers,
            [0, 4, 1]
        );
        let os = component(
            &b,
            "[[component]]\nlatest = { from = \"url\", url = \"https://example.org/v\" }\nrunning = { from = \"os-release\" }\n",
        );
        b.write(
            "etc/os-release",
            "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nVERSION_ID=\"13\"\nID=debian\n",
        );
        assert_eq!(
            running(b.runner.as_ref(), &b.paths, &os).unwrap().numbers,
            [13]
        );
    }

    #[test]
    fn a_log_source_without_pattern_is_a_problem() {
        let b = Bench::new();
        b.write(
            "etc/axiom/versions.d/y.toml",
            "[[component]]\nlatest = { from = \"url\", url = \"https://example.org/v\" }\nrunning = { from = \"log\", container = \"c\" }\n",
        );
        let loaded = load(&b.paths);
        assert!(loaded.problems[0].contains("needs a 'pattern'"));
    }
}
