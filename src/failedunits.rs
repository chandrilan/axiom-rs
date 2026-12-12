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
