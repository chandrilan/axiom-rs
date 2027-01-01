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
    // curl itself repeats after a transient failure (V-115): twice, 5 s apart.
    let mut args = vec![
        "-fsSL",
        "--retry",
        "2",
        "--retry-delay",
        "5",
        "--retry-connrefused",
        "--max-time",
        "30",
        "--max-filesize",
        "1048576",
    ];
    args.extend_from_slice(extra);
    args.push(url);
    let out = runner
        .run(&Command::new("curl", &args, Duration::from_mins(2)))
        .ok()
        .filter(Output::success)?;
    (out.stdout.len() <= MAX_BYTES).then_some(out.stdout)
}

const FRAMES: [(&str, &str); 4] = [
    ("<nav", "</nav>"),
    ("<header", "</header>"),
    ("<footer", "</footer>"),
    ("<aside", "</aside>"),
];

/// The part of a page that holds the text (V-283): the release notes of
/// GitHub, else the usual containers of a main text, else everything.
fn content_of(page: &str) -> &str {
    let lower = page.to_ascii_lowercase();
    [
        "markdown-body",
        "<main",
        "<article",
        "id=\"pgcontentwrap\"",
        "id=\"content\"",
    ]
    .iter()
    .find_map(|mark| {
        let at = lower.find(mark)?;
        // From the start of the tag that carries the mark.
        lower[..=at].rfind('<').map(|start| &page[start..])
    })
    .unwrap_or(page)
}

/// A few words of the release notes page at `url`: the text without tags
/// and scripts, whitespace folded, cut at `limit` characters (V-093). `None`
/// if the page cannot be read or has no text.
pub fn excerpt(runner: &dyn Runner, url: &str, limit: usize) -> Option<String> {
    let page = curl(runner, &[], url)?;
    let page = content_of(&page);
    let mut text = String::new();
    let (mut in_tag, mut skip_until) = (false, None::<&str>);
    let lower = page.to_ascii_lowercase();
    let mut i = 0;
    while i < page.len() {
        if let Some(end) = skip_until {
            match lower[i..].find(end) {
                Some(at) => i += at + end.len(),
                None => break,
            }
            skip_until = None;
            continue;
        }
        let rest = &lower[i..];
        if !in_tag && rest.starts_with("<script") {
            skip_until = Some("</script>");
            continue;
        }
        if !in_tag && rest.starts_with("<style") {
            skip_until = Some("</style>");
            continue;
        }
        // V-283: menus and page frames are not the notes.
        if !in_tag
            && let Some(end) = FRAMES
                .iter()
                .find(|(open, _)| rest.starts_with(open))
                .map(|(_, end)| *end)
        {
            skip_until = Some(end);
            continue;
        }
        let c = page[i..].chars().next()?;
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(c),
            _ => {}
        }
        i += c.len_utf8();
    }
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = folded.chars().take(limit).collect();
    (!cut.is_empty()).then_some(cut)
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
    // A tag like `module/banner/v2.2.0` is the release of a part, not of the
    // product; read as a version it was "2" (Element Web, 2026-12-22). A
    // pattern can still ask for such tags.
    tags.into_iter()
        .filter(|t| pattern.is_some() || !(t.contains('/') || t.contains("%2F")))
        .filter_map(|t| parse(t, pattern))
        .collect()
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

/// What a registry may answer for a tag: the list of all platforms first,
/// because its digest is what Docker notes for a pulled image.
const MANIFESTS: &str = "Accept: application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";

/// The value of a header of the last answer in `answer`.
fn header<'a>(answer: &'a str, name: &str) -> Option<&'a str> {
    answer.lines().rev().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// The headers for the tag `url`, asked for with a token if there is one.
fn manifest_head(runner: &dyn Runner, url: &str, token: Option<&str>) -> Option<String> {
    let auth = token.map(|t| format!("Authorization: Bearer {t}"));
    let mut args = vec!["-sSI", "--max-time", "30", "-H", MANIFESTS];
    if let Some(auth) = &auth {
        args.extend(["-H", auth]);
    }
    args.push(url);
    runner
        .run(&Command::new("curl", &args, Duration::from_mins(1)))
        .ok()
        .filter(Output::success)
        .map(|out| out.stdout)
}

/// The anonymous token that the registry asks for in its first answer.
fn anonymous_token(runner: &dyn Runner, answer: &str) -> Option<String> {
    let challenge = header(answer, "www-authenticate")?;
    let part = |name: &str| {
        let (_, rest) = challenge.split_once(&format!("{name}=\""))?;
        rest.split_once('"').map(|(value, _)| value)
    };
    let realm = part("realm").filter(|r| r.starts_with("https://"))?;
    let url = format!(
        "{realm}?service={}&scope={}",
        part("service")?,
        part("scope")?
    );
    let body: serde_json::Value = serde_json::from_str(&curl(runner, &[], &url)?).ok()?;
    ["token", "access_token"]
        .iter()
        .find_map(|key| body.get(key)?.as_str())
        .map(str::to_owned)
}

/// The digest that the tag of `version` has in the registry (V-322); the tag
/// may be written with or without the `v`. Only for public images.
pub(super) fn digest(runner: &dyn Runner, image: &str, version: &Version) -> Option<String> {
    // Without a host it is an image of Docker Hub.
    let (host, name) = match image.split_once('/') {
        Some((host, name)) if host.contains(['.', ':']) => (host, name.to_owned()),
        Some(_) => ("registry-1.docker.io", image.to_owned()),
        None => ("registry-1.docker.io", format!("library/{image}")),
    };
    let text = version.text.as_str();
    let bare = text.strip_prefix('v').filter(|b| !b.is_empty());
    std::iter::once(text).chain(bare).find_map(|tag| {
        let url = format!("https://{host}/v2/{name}/manifests/{tag}");
        let first = manifest_head(runner, &url, None)?;
        let found = |answer: &str| {
            header(answer, "docker-content-digest")
                .filter(|d| d.starts_with("sha256:"))
                .map(str::to_owned)
        };
        found(&first).or_else(|| {
            let token = anonymous_token(runner, &first)?;
            found(&manifest_head(runner, &url, Some(&token))?)
        })
    })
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
                "--type".into(),
                "container".into(),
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
        Running::Image { container, .. } => {
            let args = [
                "inspect",
                "--type",
                "container",
                "--format",
                "{{.Image}}",
                container,
            ];
            let id = program(runner, "docker", &args.map(str::to_owned))?;
            let format = "{{range .RepoDigests}}{{println .}}{{end}}";
            let args = ["image", "inspect", "--format", format, id.trim()];
            let digests = program(runner, "docker", &args.map(str::to_owned))?;
            let known = super::read_cache(paths);
            digests
                .lines()
                .filter_map(|line| line.trim().rsplit_once('@'))
                .find_map(|(_, digest)| known.get(&super::digest_key(&component.id, digest)))
                .and_then(|version| parse(version, None))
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
            let image = service_image(&text, service)?;
            parse(image_tag(&image)?, pattern)
        }
        Running::Command {
            program: name,
            args,
        } => parse(&program(runner, name, args)?, pattern),
    }
}

/// The `image:` of a service in a compose text (without digest and quotes).
pub(crate) fn service_image(text: &str, service: &str) -> Option<String> {
    let mut inside = false;
    let mut in_services = false;
    // How far the names of the services are indented: the first one says it.
    let mut names = None;
    for line in text.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() || trimmed.trim_start().starts_with('#') {
            continue;
        }
        let indent = trimmed.len() - trimmed.trim_start().len();
        if indent == 0 {
            in_services = trimmed.starts_with("services:");
            inside = false;
            names = None;
        } else if in_services && indent <= *names.get_or_insert(indent) {
            let name = trimmed.split('#').next().unwrap_or("").trim();
            inside = name.strip_suffix(':') == Some(service);
        } else if inside && let Some(value) = trimmed.trim_start().strip_prefix("image:") {
            let value = value.split('#').next().unwrap_or("").trim();
            let value = value.trim_matches(|c| c == '"' || c == '\'');
            let value = value.split('@').next().unwrap_or("");
            return (!value.is_empty()).then(|| value.to_owned());
        }
    }
    None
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
    fn the_image_of_a_service_is_found_behind_its_other_settings() {
        for pad in ["  ", "    "] {
            let text = "services:\n~db:\n~~image: postgres:17\n~app:\n~~environment:\n~~~A: b\n~~ports:\n~~~- 1:1\n~~image: ghcr.io/x/app:v1.2@sha256:00 # note\nvolumes:\n~app:\n".replace('~', pad);
            assert_eq!(
                service_image(&text, "app").as_deref(),
                Some("ghcr.io/x/app:v1.2"),
                "{text}"
            );
            assert_eq!(service_image(&text, "environment"), None);
        }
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
    fn the_headscale_example_reads_the_real_output_and_release() {
        let b = Bench::new();
        let c = component(&b, include_str!("examples/headscale.toml"));
        b.runner.route(
            "docker exec headscale headscale version",
            Output::exited(0, "headscale version v0.29.9\ncommit: 22e4ee9a40b2d2a2ed2c189c10465fbf2b197323\nbuild time: 2026-12-22T08:27:27Z\nbuilt with: go1.27.5 linux/amd64\n", ""),
        );
        let found = running(b.runner.as_ref(), &b.paths, &c).unwrap();
        assert_eq!(found.text, "0.29.9");
        b.runner.route(
            "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 -o /dev/null -w %{url_effective} https://github.com/juanfont/headscale/releases/latest",
            Output::exited(0, "https://github.com/juanfont/headscale/releases/tag/v0.29.9", ""),
        );
        assert_eq!(latest(b.runner.as_ref(), &c).unwrap().text, "0.29.9");
    }

    #[test]
    fn the_excerpt_starts_at_the_text_and_not_at_the_menu() {
        let runner = crate::exec::RoutedRunner::new();
        let page = "<html><body><header>Sign in</header><nav>Skip to content Products</nav><main><nav>Releases</nav><div class=\"markdown-body my-3\"><p>Fixes a bug.</p></div></main><footer>Terms</footer></body></html>";
        runner.route(
            "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 https://x.example/notes",
            crate::exec::Output::exited(0, page, ""),
        );
        assert_eq!(
            excerpt(&runner, "https://x.example/notes", 100).as_deref(),
            Some("Fixes a bug.")
        );
    }

    #[test]
    fn the_release_of_a_part_is_not_the_product() {
        let feed = r#"<link rel="alternate" href="https://github.com/element-hq/element-web/releases/tag/module%2Fbanner%2Fv2.2.0"/>
<link rel="alternate" href="https://github.com/element-hq/element-web/releases/tag/v1.12.38"/>"#;
        let found = atom_versions(feed, None);
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn an_image_without_a_version_is_known_by_its_digest() {
        // The real answers of ghcr.io for lk-jwt 0.11.0 (2026-12-23), whose
        // image has no version label and runs as `latest`.
        let b = Bench::new();
        let c = component(&b, include_str!("examples/lk-jwt.toml"));
        let digest = "sha256:72fe4465669c0cd5ebd2ade5466f6d03737543b370fc9978c80088009765f037";
        let tag = |t: &str| format!("https://ghcr.io/v2/element-hq/lk-jwt-service/manifests/{t}");
        let ask = "HTTP/1.1 200 Connection Established\r\n\r\nHTTP/2 401 \r\nwww-authenticate: Bearer realm=\"https://ghcr.io/token\",service=\"ghcr.io\",scope=\"repository:element-hq/lk-jwt-service:pull\"\r\n\r\n";
        let head = format!("curl -sSI --max-time 30 -H {MANIFESTS}");
        for t in ["v0.11.0", "0.11.0"] {
            b.runner
                .route(&format!("{head} {}", tag(t)), Output::exited(0, ask, ""));
        }
        b.runner.route(
            "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 https://ghcr.io/token?service=ghcr.io&scope=repository:element-hq/lk-jwt-service:pull",
            Output::exited(0, "{\"token\":\"abc\"}\n", ""),
        );
        let with_token = format!("{head} -H Authorization: Bearer abc");
        b.runner.route(
            &format!("{with_token} {}", tag("v0.11.0")),
            Output::exited(0, "HTTP/2 404 \r\n\r\n", ""),
        );
        b.runner.route(
            &format!("{with_token} {}", tag("0.11.0")),
            Output::exited(
                0,
                &format!("HTTP/2 200 \r\nDocker-Content-Digest: {digest}\r\n\r\n"),
                "",
            ),
        );
        b.runner.route(
            "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 -o /dev/null -w %{url_effective} https://github.com/element-hq/lk-jwt-service/releases/latest",
            Output::exited(0, "https://github.com/element-hq/lk-jwt-service/releases/tag/v0.11.0", ""),
        );
        b.runner.route(
            "docker inspect --type container --format {{.Image}} matrix-lk-jwt-service",
            Output::exited(0, "sha256:f188\n", ""),
        );
        b.runner.route(
            "docker image inspect --format {{range .RepoDigests}}{{println .}}{{end}} sha256:f188",
            Output::exited(
                0,
                &format!("ghcr.io/element-hq/lk-jwt-service@{digest}\n\n"),
                "",
            ),
        );
        assert_eq!(running(b.runner.as_ref(), &b.paths, &c), None);
        let list = [c];
        let refresh = |now| super::super::refresh(b.runner.as_ref(), &b.paths, &list, now, None);
        refresh(1000);
        let numbers = || running(b.runner.as_ref(), &b.paths, &list[0]).map(|v| v.numbers);
        assert_eq!(numbers(), Some(vec![0, 11, 0]));
        // A newer release appears: the running one stays known.
        b.runner.route(
            "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 -o /dev/null -w %{url_effective} https://github.com/element-hq/lk-jwt-service/releases/latest",
            Output::exited(0, "https://github.com/element-hq/lk-jwt-service/releases/tag/v0.12.0", ""),
        );
        refresh(2000);
        assert_eq!(numbers(), Some(vec![0, 11, 0]));
        let rows = super::super::rows(b.runner.as_ref(), &b.paths, &list, 2000);
        assert_eq!(rows[0].1, super::super::Status::Update);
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

#[cfg(test)]
mod real_answers {
    use super::*;

    /// The start of the real feed of 2026-12-17 (GitHub, Synapse).
    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:media="http://search.yahoo.com/mrss/" xml:lang="en-US">
  <id>tag:github.com,2008:https://github.com/element-hq/synapse/releases</id>
  <link type="text/html" rel="alternate" href="https://github.com/element-hq/synapse/releases"/>
  <link type="application/atom+xml" rel="self" href="https://github.com/element-hq/synapse/releases.atom"/>
  <title>Release notes from synapse</title>
  <updated>2026-12-17T08:17:02Z</updated>
  <entry>
    <id>tag:github.com,2008:Repository/731190011/v1.167.1</id>
    <updated>2026-12-17T08:52:30Z</updated>
    <link rel="alternate" type="text/html" href="https://github.com/element-hq/synapse/releases/tag/v1.167.1"/>
    <title>v1.167.1</title>
  </entry>
</feed>"#;

    #[test]
    fn the_real_atom_feed_gives_its_release() {
        let found = newest(atom_versions(FEED, None)).unwrap();
        assert_eq!(found.numbers, [1, 167, 1]);
    }

    #[test]
    fn the_real_redirect_of_a_release_page_gives_its_tag() {
        let url = "https://github.com/immich-app/immich/releases/tag/v3.4.3";
        let (_, tag) = url.rsplit_once("/releases/tag/").unwrap();
        assert_eq!(parse(tag, None).unwrap().numbers, [3, 4, 3]);
    }

    #[test]
    fn the_real_labels_and_the_livekit_output_give_their_versions() {
        let numbers = |t: &str| parse(t, None).unwrap().numbers;
        assert_eq!(numbers("v3.4.3"), [3, 4, 3]);
        assert_eq!(numbers("1.167.1"), [1, 167, 1]);
        assert_eq!(numbers("v1.12.38"), [1, 12, 38]);
        assert_eq!(numbers("livekit-server version 1.14.1"), [1, 14, 1]);
    }

    #[test]
    fn an_image_shown_by_id_has_no_tag_and_a_real_tag_is_read() {
        assert_eq!(image_tag("a309b68d1581"), None);
        assert_eq!(image_tag("postgres:18-alpine"), Some("18-alpine"));
        assert_eq!(parse("18-alpine", None).unwrap().numbers, [18]);
    }
}

#[cfg(test)]
mod excerpt_tests {
    use super::*;
    use crate::exec::RoutedRunner;

    #[test]
    fn the_excerpt_is_the_text_without_tags_and_scripts_cut_at_the_limit() {
        let runner = RoutedRunner::new();
        runner.route(
            "curl -fsSL --retry 2 --retry-delay 5 --retry-connrefused --max-time 30 --max-filesize 1048576 https://x.example/notes",
            crate::exec::Output::exited(
                0,
                "<html><head><style>p{color:red}</style><script>var a='<b>';</script></head><body><h1>Release  1.3</h1><p>Fixes <b>a bug</b>.</p></body></html>",
                "",
            ),
        );
        assert_eq!(
            excerpt(&runner, "https://x.example/notes", 100).as_deref(),
            Some("Release 1.3 Fixes a bug .")
        );
        assert_eq!(
            excerpt(&runner, "https://x.example/notes", 7).as_deref(),
            Some("Release")
        );
        assert_eq!(excerpt(&runner, "https://nowhere.example", 100), None);
    }
}
