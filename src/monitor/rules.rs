//! Per-check rules (V-119, stage 2): `[[monitor.check]]` in `config.toml`
//! switches a check off or gives it its own threshold and reminder interval.
//!
//! A rule names a whole domain (`backup` = every `backup:…` key) or one key
//! (`backup:archives`); the longest matching name wins. The monitor's own
//! checks (`monitor:…`, `hang:…`) cannot be switched off or changed: a
//! monitor that silences itself is the failure the others cannot report.

use super::CheckResult;

/// Most consecutive failures a rule may ask for before an alert.
pub const MAX_THRESHOLD: u32 = 6;
/// Longest reminder interval a rule may set (hours).
pub const MAX_REMIND_HOURS: u64 = 168;

/// One `[[monitor.check]]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckRule {
    /// A domain (`backup`) or a whole key (`backup:archives`).
    pub check: String,
    /// `false`: the check is not evaluated at all.
    pub enabled: bool,
    /// Consecutive failures before an alert; replaces the check's own value.
    pub threshold: Option<u32>,
    /// Hours between reminders; 0 = none.
    pub remind_hours: Option<u64>,
}

impl CheckRule {
    /// True if the rule covers `key`.
    #[must_use]
    pub fn matches(&self, key: &str) -> bool {
        key == self.check
            || key
                .strip_prefix(self.check.as_str())
                .is_some_and(|rest| rest.starts_with(':'))
    }
}

/// The rule that applies to `key`: the most specific one.
#[must_use]
pub fn rule_for<'a>(rules: &'a [CheckRule], key: &str) -> Option<&'a CheckRule> {
    rules
        .iter()
        .filter(|rule| rule.matches(key))
        .max_by_key(|rule| rule.check.len())
}

/// True if no rule switches `key` off.
#[must_use]
pub fn is_enabled(rules: &[CheckRule], key: &str) -> bool {
    rule_for(rules, key).is_none_or(|rule| rule.enabled)
}

/// The checks that never follow a rule.
fn protected(name: &str) -> bool {
    ["monitor", "hang"]
        .iter()
        .any(|domain| name == *domain || name.starts_with(&format!("{domain}:")))
}

/// Reads one `[[monitor.check]]` table.
///
/// # Errors
/// The reason an entry is unusable.
pub fn read_rule(item: &toml::Value) -> Result<CheckRule, &'static str> {
    let table = item.as_table().ok_or("invalid entry")?;
    if table.keys().any(|k| {
        !matches!(
            k.as_str(),
            "check" | "enabled" | "threshold" | "remind_hours"
        )
    }) {
        return Err("unknown key");
    }
    let check = table
        .get("check")
        .and_then(toml::Value::as_str)
        .filter(|c| {
            !c.is_empty()
                && c.len() <= 100
                && !c.ends_with(':')
                && c.chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "_.:@-".contains(ch))
        })
        .ok_or("check is missing or invalid")?;
    if protected(check) {
        return Err("the checks of the monitor itself cannot be changed");
    }
    let enabled = match table.get("enabled") {
        None => true,
        Some(toml::Value::Boolean(b)) => *b,
        Some(_) => return Err("enabled must be true or false"),
    };
    let threshold = match table.get("threshold") {
        None => None,
        Some(toml::Value::Integer(n)) => Some(
            u32::try_from(*n)
                .ok()
                .filter(|n| (1..=MAX_THRESHOLD).contains(n))
                .ok_or("threshold must be 1 to 6")?,
        ),
        Some(_) => return Err("threshold must be an integer"),
    };
    let remind_hours = match table.get("remind_hours") {
        None => None,
        Some(toml::Value::Integer(n)) => Some(
            u64::try_from(*n)
                .ok()
                .filter(|n| *n <= MAX_REMIND_HOURS)
                .ok_or("remind_hours must be 0 to 168")?,
        ),
        Some(_) => return Err("remind_hours must be an integer"),
    };
    if enabled && threshold.is_none() && remind_hours.is_none() {
        return Err("sets nothing: give enabled = false, threshold or remind_hours");
    }
    Ok(CheckRule {
        check: check.to_owned(),
        enabled,
        threshold,
        remind_hours,
    })
}

/// Drops the results of switched-off checks.
pub fn drop_disabled(results: &mut Vec<CheckResult>, rules: &[CheckRule]) {
    if !rules.is_empty() {
        results.retain(|r| is_enabled(rules, &r.key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(check: &str, enabled: bool) -> CheckRule {
        CheckRule {
            check: check.to_owned(),
            enabled,
            threshold: None,
            remind_hours: None,
        }
    }

    fn parse(text: &str) -> Result<CheckRule, &'static str> {
        let table: toml::Table = text.parse().unwrap();
        read_rule(&toml::Value::Table(table))
    }

    #[test]
    fn a_rule_covers_its_domain_and_its_exact_key_only() {
        let r = rule("backup", false);
        assert!(r.matches("backup"));
        assert!(r.matches("backup:archives"));
        assert!(!r.matches("backups:x"), "a longer domain is another domain");
        assert!(!r.matches("a-backup:x"));
        let exact = rule("backup:archives", false);
        assert!(exact.matches("backup:archives"));
        assert!(!exact.matches("backup:age"));
        assert!(!exact.matches("backup:archives2"));
    }

    #[test]
    fn the_most_specific_rule_wins() {
        let rules = vec![rule("backup", false), rule("backup:age", true)];
        assert!(!is_enabled(&rules, "backup:archives"));
        assert!(is_enabled(&rules, "backup:age"));
        assert!(is_enabled(&rules, "docker:daemon"));
        assert_eq!(
            rule_for(&rules, "backup:age").map(|r| r.check.as_str()),
            Some("backup:age")
        );
    }

    #[test]
    fn rules_are_read_with_their_limits() {
        let r = parse("check = \"disk\"\nthreshold = 3\nremind_hours = 0").unwrap();
        assert_eq!(r.threshold, Some(3));
        assert_eq!(r.remind_hours, Some(0));
        assert!(r.enabled);
        assert!(
            !parse("check = \"pi:disk\"\nenabled = false")
                .unwrap()
                .enabled
        );
        for bad in [
            "check = \"disk\"",
            "check = \"disk\"\nthreshold = 0",
            "check = \"disk\"\nthreshold = 7",
            "check = \"disk\"\nremind_hours = 169",
            "check = \"disk\"\nremind_hours = -1",
            "check = \"disk\"\nthreshold = \"2\"",
            "check = \"disk\"\nenabled = \"no\"",
            "check = \"disk\"\nenabled = false\nwhen = 1",
            "check = \"\"\nenabled = false",
            "check = \"disk:\"\nenabled = false",
            "check = \"a b\"\nenabled = false",
            "enabled = false",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_monitors_own_checks_cannot_be_ruled() {
        for own in ["monitor", "monitor:timer", "hang", "hang:docker"] {
            assert!(
                parse(&format!("check = \"{own}\"\nenabled = false")).is_err(),
                "{own}"
            );
        }
        assert!(parse("check = \"monitors\"\nenabled = false").is_ok());
    }

    #[test]
    fn switched_off_checks_leave_the_results() {
        let mut results = vec![
            CheckResult::fail("backup:age", "old"),
            CheckResult::fail("docker:daemon", "down"),
        ];
        drop_disabled(&mut results, &[rule("backup", false)]);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "docker:daemon");
    }
}
