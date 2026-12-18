//! Version texts (V-093): one common parser for every source. A text gives
//! its numbers and whether it is a pre-release; the scheme says when a
//! newer version is worth a message.

use regex::Regex;

/// A parsed version: `v1.138.0-rc.1` gives numbers `[1, 138, 0]` and `pre`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub numbers: Vec<u64>,
    pub pre: bool,
    /// The text as the source gave it (the part that was parsed).
    pub text: String,
}

impl Version {
    /// The numbers as `1.138.0`.
    #[must_use]
    pub fn dotted(&self) -> String {
        let parts: Vec<String> = self.numbers.iter().map(u64::to_string).collect();
        parts.join(".")
    }

    fn at(&self, index: usize) -> u64 {
        self.numbers.get(index).copied().unwrap_or(0)
    }
}

/// When a newer version is reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Only when the first number grows (`18` to `19`).
    Major,
    /// When the first or second number grows (`1.138` to `1.139`).
    Minor,
    /// When one of the first three numbers grows.
    Patch,
    /// On every newer version.
    Any,
}

impl Scheme {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "major" => Some(Self::Major),
            "minor" => Some(Self::Minor),
            "patch" => Some(Self::Patch),
            "any" => Some(Self::Any),
            _ => None,
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Major => "major",
            Self::Minor => "minor",
            Self::Patch => "patch",
            Self::Any => "any",
        }
    }

    /// True if `latest` is newer than `running` in a way this scheme reports.
    #[must_use]
    pub fn reports(self, running: &Version, latest: &Version) -> bool {
        let take = match self {
            Self::Major => 1,
            Self::Minor => 2,
            Self::Patch => 3,
            Self::Any => running.numbers.len().max(latest.numbers.len()),
        };
        let cut = |v: &Version| -> Vec<u64> { (0..take).map(|i| v.at(i)).collect() };
        cut(latest) > cut(running)
    }
}

/// Words in the part after the numbers that mark a pre-release.
fn is_pre_word(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    [
        "alpha", "beta", "preview", "dev", "nightly", "snapshot", "canary",
    ]
    .iter()
    .any(|w| word.starts_with(w))
        || matches!(word.as_str(), "pre" | "next" | "unstable" | "edge")
        || word
            .strip_prefix("rc")
            .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
}

/// Parses a version text. With `pattern`, group 1 (else the whole match) is
/// the version text; without, the text may begin with letters (`v`,
/// `release-`) and then holds the numbers.
#[must_use]
pub fn parse(raw: &str, pattern: Option<&Regex>) -> Option<Version> {
    let text = match pattern {
        Some(re) => {
            let found = re.captures(raw)?;
            found.get(1).or_else(|| found.get(0))?.as_str()
        }
        None => raw,
    };
    let text = text.trim();
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let mut numbers = Vec::new();
    let mut end = 0;
    for (index, part) in rest.split('.').enumerate() {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            break;
        }
        numbers.push(digits.parse().ok()?);
        end += digits.len() + usize::from(index > 0);
        if digits.len() != part.len() {
            break;
        }
    }
    if numbers.is_empty() {
        return None;
    }
    let tail = &rest[end.min(rest.len())..];
    let pre = tail
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(is_pre_word)
        || text[..start]
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(is_pre_word);
    Some(Version {
        numbers,
        pre,
        text: text.to_owned(),
    })
}

/// The highest version that is not a pre-release.
#[must_use]
pub fn newest<I: IntoIterator<Item = Version>>(versions: I) -> Option<Version> {
    versions
        .into_iter()
        .filter(|v| !v.pre)
        .max_by(|a, b| a.numbers.cmp(&b.numbers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        parse(text, None).unwrap()
    }

    #[test]
    fn numbers_and_pre_releases_are_told_apart() {
        assert_eq!(v("v1.138.0").numbers, [1, 138, 0]);
        assert_eq!(v("release-3.2").numbers, [3, 2]);
        assert_eq!(v("18").numbers, [18]);
        assert_eq!(v("v2.4.1-alpine").numbers, [2, 4, 1]);
        assert!(!v("v2.4.1-alpine").pre);
        for pre in [
            "v1.140.0-rc.1",
            "1.140.0rc2",
            "v3.0.0-beta.2",
            "2.0.0-alpha",
            "1.9.0-dev",
            "v4.0.0-pre",
            "17.0-nightly",
        ] {
            assert!(v(pre).pre, "{pre}");
        }
        assert_eq!(parse("latest", None), None);
        assert_eq!(parse("", None), None);
    }

    #[test]
    fn a_pattern_picks_the_version_out_of_a_longer_text() {
        let re = Regex::new(r"Synapse (\S+)").unwrap();
        assert_eq!(
            parse("Synapse 1.120.2 starting", Some(&re))
                .unwrap()
                .numbers,
            [1, 120, 2]
        );
        assert_eq!(parse("nothing here", Some(&re)), None);
    }

    #[test]
    fn schemes_report_what_they_are_asked_to() {
        let report = |s: Scheme, a: &str, b: &str| s.reports(&v(a), &v(b));
        assert!(report(Scheme::Major, "18.3", "19.0"));
        assert!(!report(Scheme::Major, "18.3", "18.9"));
        assert!(report(Scheme::Minor, "1.138.2", "1.139.0"));
        assert!(!report(Scheme::Minor, "1.138.2", "1.138.9"));
        assert!(report(Scheme::Patch, "1.138.2", "1.138.3"));
        assert!(report(Scheme::Any, "1.138", "1.138.1"));
        // Never for an older or the same version.
        assert!(!report(Scheme::Any, "1.139", "1.138.9"));
        assert!(!report(Scheme::Major, "19", "18"));
        assert!(!report(Scheme::Any, "2.0", "2.0.0"));
    }

    #[test]
    fn the_newest_ignores_pre_releases() {
        let list = ["v1.2.0", "v1.3.0-rc.1", "v1.10.0", "v1.9.9"].map(v);
        assert_eq!(newest(list).unwrap().numbers, [1, 10, 0]);
        assert_eq!(newest([v("2.0-beta")]), None);
    }
}
