//! `systemctl --failed --output=json`: the failed systemd units.

use serde_json::Value;

/// The arguments of the listing.
pub const ARGS: [&str; 2] = ["--failed", "--output=json"];

/// The names of the failed units.
///
/// # Errors
///
/// A text with the reason if the output is not a JSON list of units.
pub fn parse(text: &str) -> Result<Vec<String>, String> {
    let root: Value = serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
    let units = root.as_array().ok_or("not a list")?;
    units
        .iter()
        .map(|unit| {
            unit.get("unit")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| "a unit has no name".to_owned())
        })
        .collect()
}

/// The arguments of the listing of all services (V-426).
pub const ALL: [&str; 4] = ["list-units", "--type=service", "--all", "--output=json"];

/// Every service as `[name, active, sub, description]`, the failed ones first,
/// then the running ones. A unit without a file is left out.
#[must_use]
pub fn services(text: &str) -> Vec<[String; 4]> {
    let root: Value = serde_json::from_str(text).unwrap_or_default();
    let mut found: Vec<[String; 4]> = root
        .as_array()
        .into_iter()
        .flatten()
        .filter(|unit| unit["load"] != "not-found")
        .filter_map(|unit| {
            let field = |key: &str| unit[key].as_str().unwrap_or_default().to_owned();
            let name = unit["unit"].as_str()?;
            let name = name.strip_suffix(".service").unwrap_or(name).to_owned();
            Some([name, field("active"), field("sub"), field("description")])
        })
        .collect();
    let rank = |unit: &[String; 4]| match (unit[1].as_str(), unit[2].as_str()) {
        ("failed", _) => 0,
        (_, "running") => 1,
        _ => 2,
    };
    found.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a[0].cmp(&b[0])));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_listings_are_read() {
        let real = crate::testing::json_fixture("srv", "systemctl-failed-output-json.txt");
        assert_eq!(
            parse(&real),
            Ok(vec!["axiom-fixture-fail.service".to_owned()])
        );
        let none = crate::testing::json_fixture("srv", "systemctl-failed-output-json-empty.txt");
        assert_eq!(parse(&none), Ok(Vec::new()));
    }

    #[test]
    fn all_services_come_with_the_failed_ones_first() {
        let unit = |name: &str, load: &str, active: &str, sub: &str| serde_json::json!({"unit": name, "load": load, "active": active, "sub": sub, "description": name});
        let text = serde_json::json!([
            unit("a.service", "loaded", "inactive", "dead"),
            unit("gone.service", "not-found", "inactive", "dead"),
            unit("ssh.service", "loaded", "active", "running"),
            unit("z.service", "loaded", "failed", "failed"),
        ])
        .to_string();
        let names: Vec<String> = services(&text).into_iter().map(|u| u[0].clone()).collect();
        assert_eq!(names, ["z", "ssh", "a"]);
        assert!(services("").is_empty());
    }

    #[test]
    fn other_formats_fail_loudly() {
        assert!(parse("").unwrap_err().starts_with("not JSON"));
        assert!(
            parse("axiom-fixture-fail.service loaded failed failed\n")
                .unwrap_err()
                .starts_with("not JSON")
        );
        assert_eq!(parse("{}"), Err("not a list".to_owned()));
        assert!(parse("[{}]").is_err());
    }
}
