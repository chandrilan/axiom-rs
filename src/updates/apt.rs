//! apt: the parser of the simulation, the policy and the reading of
//! `needrestart`. Pure functions; the calls of `apt-get` are in the parent.

use regex::Regex;
use std::sync::OnceLock;

/// One `Inst` record of the simulation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub name: String,
    /// `None` for a newly installed package.
    pub old: Option<String>,
    pub new: String,
    /// The package comes from a security archive (`Debian-Security`,
    /// `…-security`); V-197.
    pub security: bool,
}

impl Change {
    /// `name|old|new` (empty `old` for a new package), as the reports use it.
    #[must_use]
    pub fn entry(&self) -> String {
        format!(
            "{}|{}|{}",
            self.name,
            self.old.as_deref().unwrap_or_default(),
            self.new
        )
    }
}

/// Most packages named one by one in the log (V-214); the rest is counted.
const LOG_PACKAGES: usize = 20;

/// The log lines for the installed packages (V-214): a count, one line per
/// package with old and new version, and the number of those left out.
#[must_use]
pub fn log_lines(changes: &[Change]) -> Vec<String> {
    if changes.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("apt: {} package(s) installed.", changes.len())];
    for change in changes.iter().take(LOG_PACKAGES) {
        lines.push(format!(
            "apt: {} {} -> {}{}",
            change.name,
            change.old.as_deref().unwrap_or("(new)"),
            change.new,
            if change.security { " (security)" } else { "" }
        ));
    }
    if changes.len() > LOG_PACKAGES {
        lines.push(format!(
            "apt: and {} more package(s).",
            changes.len() - LOG_PACKAGES
        ));
    }
    lines
}

/// What apt plans to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Records with a readable version (upgrade or new package).
    pub changes: Vec<Change>,
    /// Packages that would be removed (`Remv`, `Purg`).
    pub removals: Vec<String>,
    /// For each removal the packages apt names as its cause (`[a b]`).
    pub removal_causes: Vec<Vec<String>>,
    /// Docker and containerd packages among all records.
    pub docker: Vec<String>,
    /// Whether the simulation holds any record.
    pub any: bool,
}

/// The package families that need a stopped Docker.
fn is_docker_package(name: &str) -> bool {
    matches!(
        name,
        "docker"
            | "docker-engine"
            | "docker.io"
            | "docker-ce"
            | "docker-buildx-plugin"
            | "docker-compose"
            | "docker-compose-v2"
            | "docker-compose-plugin"
            | "docker-doc"
            | "docker-scan-plugin"
            | "containerd"
            | "containerd.io"
            | "runc"
    ) || name.starts_with("docker-ce-")
        || name.starts_with("moby-")
}

fn valid_package(name: &str) -> bool {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN
        .get_or_init(|| {
            Regex::new(r"^[a-z0-9][a-z0-9+.-]*(:[a-z0-9-]+)?$").expect("static pattern")
        })
        .is_match(name)
}

/// The packages in the second bracket of a `Remv` record: what makes apt
/// remove it, e.g. `[libcamera-ipa:arm64 ]`.
fn removal_causes(rest: &str) -> Vec<String> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN
        .get_or_init(|| Regex::new(r"\[[^\]]*\][ \t]*\[([^\]]*)\]").expect("static pattern"));
    pattern
        .captures(rest)
        .map(|c| {
            c[1].split_whitespace()
                .map(|p| p.split(':').next().unwrap_or(p).to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn summary(line: &str) -> Option<(usize, usize)> {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        Regex::new(
            r"^([0-9]+) upgraded, ([0-9]+) newly installed, (?:([0-9]+) reinstalled, )?(?:([0-9]+) downgraded, )?([0-9]+) to remove",
        )
        .expect("static pattern")
    });
    let caps = pattern.captures(line)?;
    let number = |i: usize| {
        caps.get(i)
            .map_or(0, |m| m.as_str().parse::<usize>().unwrap_or(usize::MAX / 8))
    };
    Some((number(1) + number(2) + number(3) + number(4), number(5)))
}

/// `[OLD] (NEW ORIGIN …` or `(NEW ORIGIN …` after the package name of an
/// `Inst` record; the last value tells whether the origin is a security
/// archive.
fn versions(rest: &str) -> Option<(Option<String>, String, bool)> {
    static UPGRADE: OnceLock<Regex> = OnceLock::new();
    static FRESH: OnceLock<Regex> = OnceLock::new();
    let upgrade = UPGRADE.get_or_init(|| {
        Regex::new(r"^\[([^\]]+)\][ \t]+\(([^ \t)]+)([^)]*)").expect("static pattern")
    });
    let fresh = FRESH.get_or_init(|| Regex::new(r"^\(([^ \t)]+)([^)]*)").expect("static pattern"));
    let security = |origin: &str| {
        let origin = origin.to_ascii_lowercase();
        origin.contains("-security") || origin.contains("debian-security")
    };
    if let Some(c) = upgrade.captures(rest) {
        return Some((Some(c[1].to_owned()), c[2].to_owned(), security(&c[3])));
    }
    fresh
        .captures(rest)
        .map(|c| (None, c[1].to_owned(), security(&c[2])))
}

/// Parses `apt-get -s dist-upgrade`. The caller has rejected a failed
/// simulation before. The summary line and the records must agree, so a
/// changed record format is never taken for an empty plan.
///
/// # Errors
/// The reason the simulation cannot be used.
pub fn parse_simulation(text: &str) -> Result<Plan, String> {
    let mut plan = Plan::default();
    let (mut installs, mut removes) = (0_usize, 0_usize);
    let mut announced: Option<(usize, usize)> = None;
    for line in text.lines() {
        if let Some(found) = summary(line) {
            announced = Some(found);
            continue;
        }
        let mut words = line.splitn(3, [' ', '\t']);
        let (action, package) = (
            words.next().unwrap_or_default(),
            words.next().unwrap_or_default(),
        );
        let rest = words
            .next()
            .unwrap_or_default()
            .trim_start_matches([' ', '\t']);
        let removal = matches!(action, "Remv" | "Purg");
        if action != "Inst" && !removal {
            continue;
        }
        if removal {
            removes += 1;
        } else {
            installs += 1;
        }
        if !valid_package(package) || rest.is_empty() {
            return Err("An apt simulation change record has an invalid package name.".to_owned());
        }
        let name = package.split(':').next().unwrap_or(package).to_owned();
        plan.any = true;
        if removal {
            plan.removals.push(name.clone());
            plan.removal_causes.push(removal_causes(rest));
        } else if let Some((old, new, security)) = versions(rest) {
            plan.changes.push(Change {
                name: name.clone(),
                old,
                new,
                security,
            });
        }
        if is_docker_package(&name) {
            plan.docker.push(name);
        }
    }
    // Every successful simulation ends with the summary line; without it
    // the output is not understood and must not pass as "no updates".
    let Some((announced_installs, announced_removes)) = announced else {
        return Err("The apt simulation has no summary line (format changed?).".to_owned());
    };
    if installs != announced_installs || removes != announced_removes {
        return Err(format!(
            "The apt simulation announces {announced_installs} installs/upgrades and {announced_removes} removals, but {installs} and {removes} change records were recognized (format changed?)."
        ));
    }
    Ok(plan)
}

impl Plan {
    /// True if there are removals and every one is caused by a package that
    /// the same plan upgrades or installs (a library replaced by its new
    /// version); Docker packages never qualify (V-089).
    #[must_use]
    pub fn removals_are_replacements(&self) -> bool {
        !self.removals.is_empty()
            && self.docker.iter().all(|d| !self.removals.contains(d))
            && self.removal_causes.iter().all(|causes| {
                !causes.is_empty()
                    && causes
                        .iter()
                        .all(|cause| self.changes.iter().any(|c| &c.name == cause))
            })
    }

    /// The packages of the plan that come from a security archive and are
    /// no Docker package (V-197).
    #[must_use]
    pub fn security_names(&self) -> Vec<String> {
        self.changes
            .iter()
            .filter(|c| c.security && !self.docker.contains(&c.name))
            .map(|c| c.name.clone())
            .collect()
    }

    /// The reason text of a valid simulation.
    #[must_use]
    pub fn reason(&self) -> &'static str {
        if self.any {
            "The apt simulation was parsed successfully."
        } else {
            "The apt simulation contains no package changes."
        }
    }
}

/// What the run may do with the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// No package changes.
    None,
    /// Install the whole plan (no removals).
    Apply,
    /// Nothing is installed.
    Deferred,
}

/// The decision and the reason for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub mode: Mode,
    pub reason: String,
    /// The plan has Docker or containerd packages (only with `Apply`).
    pub docker: bool,
    /// The plan removes packages that the same plan replaces: `apt-get`
    /// then runs without `--no-remove`.
    pub removals: bool,
}

/// All or nothing: the whole plan of this run is installed or nothing is.
#[must_use]
pub fn evaluate(refresh_valid: bool, plan: Option<&Plan>) -> Policy {
    let decide = |mode, reason: &str, docker| Policy {
        mode,
        reason: reason.to_owned(),
        docker,
        removals: false,
    };
    if !refresh_valid {
        return decide(
            Mode::Deferred,
            "apt package indexes were not successfully refreshed during this run; no updates are authorized.",
            false,
        );
    }
    let Some(plan) = plan else {
        return decide(
            Mode::Deferred,
            "The full apt simulation is invalid; no updates are authorized.",
            false,
        );
    };
    if !plan.any {
        decide(
            Mode::None,
            "The apt simulation contains no package changes.",
            false,
        )
    } else if plan.removals_are_replacements() {
        Policy {
            removals: true,
            ..decide(
                Mode::Apply,
                &format!(
                    "The plan removes only packages that it replaces ({}).",
                    plan.removals.join(", ")
                ),
                !plan.docker.is_empty(),
            )
        }
    } else if !plan.removals.is_empty() {
        decide(
            Mode::Deferred,
            "The plan would remove packages that it does not replace; AXIOM removes nothing else, so all updates wait for the operator.",
            false,
        )
    } else {
        decide(
            Mode::Apply,
            "The whole plan has no removals.",
            !plan.docker.is_empty(),
        )
    }
}

/// What `needrestart -b` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restart {
    pub kernel: bool,
    pub microcode: bool,
    /// needrestart said nothing about the microcode.
    pub microcode_unknown: bool,
    pub services: Vec<String>,
}

impl Restart {
    /// A reboot is needed.
    #[must_use]
    pub fn required(&self) -> bool {
        self.kernel || self.microcode || !self.services.is_empty()
    }

    /// The reasons as the reboot evaluation lists them.
    #[must_use]
    pub fn reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.kernel {
            reasons.push("kernel".to_owned());
        }
        if self.microcode {
            reasons.push("microcode".to_owned());
        }
        if !self.services.is_empty() {
            reasons.push("services".to_owned());
        }
        reasons
    }

    /// `Reboot required: kernel microcode services.` or the "no reason" text.
    #[must_use]
    pub fn sentence(&self) -> String {
        if self.required() {
            format!("Reboot required: {}.", self.reasons().join(" "))
        } else {
            "No reboot reason reported by needrestart.".to_owned()
        }
    }
}

/// Parses `needrestart -b`.
///
/// # Errors
/// The reason the output cannot be used: the kernel line is mandatory and
/// both lines must be numeric. A virtual machine has no microcode line
/// (V-419); that is "unknown", never a failure.
pub fn parse_needrestart(text: &str) -> Result<Restart, String> {
    let mut restart = Restart {
        kernel: false,
        microcode: false,
        microcode_unknown: true,
        services: Vec::new(),
    };
    let mut kernel_seen = false;
    let number = |value: &str| -> Option<u64> {
        let digits: String = value.chars().filter(|c| !c.is_whitespace()).collect();
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse().unwrap_or(u64::MAX))
    };
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("NEEDRESTART-KSTA:") {
            let n = number(value)
                .ok_or_else(|| "needrestart returned an invalid kernel status.".to_owned())?;
            kernel_seen = true;
            restart.kernel |= n >= 2;
        } else if let Some(value) = line.strip_prefix("NEEDRESTART-UCSTA:") {
            let n = number(value)
                .ok_or_else(|| "needrestart returned an invalid microcode status.".to_owned())?;
            restart.microcode_unknown = false;
            restart.microcode |= n == 2;
        } else if let Some(value) = line.strip_prefix("NEEDRESTART-SVC:") {
            let value = value.strip_prefix(' ').unwrap_or(value);
            if !value.is_empty() {
                restart.services.push(value.to_owned());
            }
        }
    }
    if !kernel_seen {
        return Err("needrestart output is incomplete (kernel status is missing).".to_owned());
    }
    Ok(restart)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_log_names_each_package_and_counts_the_rest() {
        let change = |n: usize, old: Option<&str>, security: bool| Change {
            name: format!("pkg{n}"),
            old: old.map(str::to_owned),
            new: "2".to_owned(),
            security,
        };
        assert!(log_lines(&[]).is_empty());
        let few = log_lines(&[change(1, Some("1"), true), change(2, None, false)]);
        assert_eq!(
            few,
            [
                "apt: 2 package(s) installed.",
                "apt: pkg1 1 -> 2 (security)",
                "apt: pkg2 (new) -> 2"
            ]
        );
        let many: Vec<Change> = (0..23).map(|n| change(n, Some("1"), false)).collect();
        let lines = log_lines(&many);
        assert_eq!(lines.len(), 1 + 20 + 1);
        assert_eq!(lines.last().unwrap(), "apt: and 3 more package(s).");
    }

    use super::*;

    #[test]
    fn security_packages_are_told_apart_by_their_archive() {
        let plan = parse_simulation(
            "Inst openssl [3.0.1] (3.0.2 Debian-Security:12/stable-security [amd64])\nInst curl [7.1] (7.2 Debian:12/stable [amd64])\nInst fresh (1.0 Ubuntu:22.04/jammy-security [all])\n3 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n",
        )
        .unwrap();
        assert_eq!(plan.security_names(), ["openssl", "fresh"]);
    }

    const EMPTY: &str = "Reading package lists...\n0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";

    #[test]
    fn an_empty_plan_is_valid_and_has_no_changes() {
        let plan = parse_simulation(EMPTY).unwrap();
        assert!(!plan.any);
        assert_eq!(
            plan.reason(),
            "The apt simulation contains no package changes."
        );
        assert_eq!(evaluate(true, Some(&plan)).mode, Mode::None);
    }

    #[test]
    fn upgrades_and_new_packages_carry_their_versions() {
        let text = "Inst libc6 [2.36-9] (2.36-10 Debian:12.1/stable [amd64])\nInst htop (3.3.0-1 Debian:12.1/stable [amd64])\nInst libfoo:amd64 [1.0] (1.1 Debian [amd64])\nConf libc6 (2.36-10 Debian [amd64])\n2 upgraded, 1 newly installed, 0 to remove and 0 not upgraded.\n";
        let plan = parse_simulation(text).unwrap();
        let entries: Vec<String> = plan.changes.iter().map(Change::entry).collect();
        assert_eq!(
            entries,
            ["libc6|2.36-9|2.36-10", "htop||3.3.0-1", "libfoo|1.0|1.1"]
        );
        assert!(plan.removals.is_empty());
        assert!(plan.docker.is_empty());
        let policy = evaluate(true, Some(&plan));
        assert_eq!(policy.mode, Mode::Apply);
        assert_eq!(policy.reason, "The whole plan has no removals.");
        assert!(!policy.docker);
    }

    #[test]
    fn reinstalled_downgraded_and_purged_records_count_like_apt_says() {
        let text = "Inst a [1] (2 x)\nInst b [3] (2 x)\nInst c [1] (1 x)\nPurg d [1]\n1 upgraded, 0 newly installed, 1 reinstalled, 1 downgraded, 1 to remove and 0 not upgraded.\n";
        let plan = parse_simulation(text).unwrap();
        assert_eq!(plan.removals, ["d"]);
        let policy = evaluate(true, Some(&plan));
        assert_eq!(policy.mode, Mode::Deferred);
        assert_eq!(
            policy.reason,
            "The plan would remove packages that it does not replace; AXIOM removes nothing else, so all updates wait for the operator."
        );
    }

    #[test]
    fn a_summary_that_disagrees_with_the_records_is_rejected() {
        let text =
            "Inst a [1] (2 x)\n2 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
        assert_eq!(
            parse_simulation(text).unwrap_err(),
            "The apt simulation announces 2 installs/upgrades and 0 removals, but 1 and 0 change records were recognized (format changed?)."
        );
        let text = "Remv a [1]\n0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
        assert!(
            parse_simulation(text)
                .unwrap_err()
                .contains("(format changed?)")
        );
    }

    #[test]
    fn invalid_package_names_and_empty_records_are_rejected() {
        for line in [
            "Inst Evil [1] (2 x)",
            "Inst a_b [1] (2 x)",
            "Inst a",
            "Remv -x [1]",
        ] {
            assert_eq!(
                parse_simulation(&format!("{line}\n")).unwrap_err(),
                "An apt simulation change record has an invalid package name.",
                "{line}"
            );
        }
    }

    #[test]
    fn docker_packages_are_found_among_all_records() {
        let text = "Inst docker-ce [1] (2 x)\nInst docker-ce-cli [1] (2 x)\nInst moby-engine [1] (2 x)\nInst containerd.io [1] (2 x)\nInst docker-foo [1] (2 x)\nInst runc [1] (2 x)\n6 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n";
        let plan = parse_simulation(text).unwrap();
        assert_eq!(
            plan.docker,
            [
                "docker-ce",
                "docker-ce-cli",
                "moby-engine",
                "containerd.io",
                "runc"
            ]
        );
        assert!(evaluate(true, Some(&plan)).docker);
    }

    #[test]
    fn a_simulation_without_summary_line_is_never_taken_for_an_empty_plan() {
        // apt always prints the summary; without it the format is not understood.
        assert!(parse_simulation("").is_err());
        assert!(parse_simulation("Reading package lists...\n").is_err());
        assert!(
            !parse_simulation("0 upgraded, 0 newly installed, 0 to remove and 0 not upgraded.\n")
                .unwrap()
                .any
        );
    }

    #[test]
    fn a_failed_refresh_or_simulation_defers_everything() {
        let none = evaluate(false, Some(&Plan::default()));
        assert_eq!(none.mode, Mode::Deferred);
        assert!(
            none.reason
                .starts_with("apt package indexes were not successfully refreshed")
        );
        let invalid = evaluate(true, None);
        assert_eq!(
            invalid.reason,
            "The full apt simulation is invalid; no updates are authorized."
        );
    }

    #[test]
    fn needrestart_needs_kernel_and_microcode_and_numbers() {
        let ok =
            parse_needrestart("NEEDRESTART-VER: 3.11\nNEEDRESTART-KSTA: 1\nNEEDRESTART-UCSTA: 1\n")
                .unwrap();
        assert!(!ok.required());
        assert_eq!(ok.sentence(), "No reboot reason reported by needrestart.");
        let all = parse_needrestart(
            "NEEDRESTART-KSTA: 3\nNEEDRESTART-UCSTA: 2\nNEEDRESTART-SVC: ssh.service\nNEEDRESTART-SVC: \n",
        )
        .unwrap();
        assert_eq!(all.services, ["ssh.service"]);
        assert_eq!(
            all.sentence(),
            "Reboot required: kernel microcode services."
        );
        let services =
            parse_needrestart("NEEDRESTART-KSTA: 1\nNEEDRESTART-UCSTA: 0\nNEEDRESTART-SVC: a\n")
                .unwrap();
        assert_eq!(services.reasons(), ["services"]);
        assert_eq!(
            parse_needrestart("NEEDRESTART-KSTA: x\nNEEDRESTART-UCSTA: 1\n").unwrap_err(),
            "needrestart returned an invalid kernel status."
        );
        assert_eq!(
            parse_needrestart("NEEDRESTART-KSTA: 1\nNEEDRESTART-UCSTA:\n").unwrap_err(),
            "needrestart returned an invalid microcode status."
        );
        assert_eq!(
            parse_needrestart("NEEDRESTART-UCSTA: 1\n").unwrap_err(),
            "needrestart output is incomplete (kernel status is missing)."
        );
        // V-419: a virtual machine has no microcode line.
        let virtual_machine = parse_needrestart("NEEDRESTART-KSTA: 1\n").unwrap();
        assert!(virtual_machine.microcode_unknown && !virtual_machine.required());
    }

    #[test]
    fn the_recorded_needrestart_output_needs_no_reboot() {
        let text = crate::testing::fixture("needrestart-batch");
        assert!(!parse_needrestart(&text).unwrap().required());
    }

    /// The real simulation of the Pi (2026-12-18): a library is replaced by
    /// its next version.
    const PI_PLAN: &str = "Inst libcamera0.8 (0.8.0+rpt20261104-1 Raspberry Pi Foundation:stable [arm64]) []\nInst rpicam-apps-core [1.14.0-1] (1.15.0-1 Raspberry Pi Foundation:stable [arm64]) []\nInst librpicam-app1 [1.14.0-1] (1.15.0-1 Raspberry Pi Foundation:stable [arm64]) []\nRemv libcamera0.7 [0.7.2+rpt20261009-1] [libcamera-ipa:arm64 ]\nInst libcamera-ipa [0.7.2+rpt20261009-1] (0.8.0+rpt20261104-1 Raspberry Pi Foundation:stable [arm64])\n3 upgraded, 1 newly installed, 1 to remove and 0 not upgraded.\n";

    #[test]
    fn a_removal_that_the_plan_replaces_is_allowed() {
        let plan = parse_simulation(PI_PLAN).unwrap();
        assert_eq!(plan.removals, ["libcamera0.7"]);
        assert_eq!(plan.removal_causes, [["libcamera-ipa"]]);
        let policy = evaluate(true, Some(&plan));
        assert_eq!(policy.mode, Mode::Apply);
        assert!(policy.removals, "{}", policy.reason);
    }

    #[test]
    fn other_removals_still_wait_for_the_operator() {
        let unrelated = PI_PLAN.replace("[libcamera-ipa:arm64 ]", "[some-other:arm64 ]");
        let plan = parse_simulation(&unrelated).unwrap();
        assert_eq!(evaluate(true, Some(&plan)).mode, Mode::Deferred);
        let docker = "Inst docker-ce [1] (2)\nRemv containerd.io [1] [docker-ce:arm64 ]\n1 upgraded, 0 newly installed, 1 to remove and 0 not upgraded.\n";
        let plan = parse_simulation(docker).unwrap();
        assert_eq!(evaluate(true, Some(&plan)).mode, Mode::Deferred);
        let none = "Remv old [1]\n0 upgraded, 0 newly installed, 1 to remove and 0 not upgraded.\n";
        let plan = parse_simulation(none).unwrap();
        assert_eq!(evaluate(true, Some(&plan)).mode, Mode::Deferred);
    }
}
