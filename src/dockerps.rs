//! `docker ps --format json`: one JSON object per line.

use serde_json::Value;

/// One container of the listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub name: String,
    pub state: String,
    pub image: String,
}

/// Reads the lines of `docker ps [-a] --format json`.
///
/// # Errors
///
/// A text with the reason if a line is not a JSON object with `Names`,
/// `State` and `Image` strings.
pub fn parse(text: &str) -> Result<Vec<Container>, String> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let number = index + 1;
        let value: Value =
            serde_json::from_str(line).map_err(|error| format!("line {number}: {error}"))?;
        let field = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("line {number} lacks {key}"))
        };
        found.push(Container {
            name: field("Names")?,
            state: field("State")?,
            image: field("Image")?,
        });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_listing_is_read() {
        let real = crate::testing::json_fixture("srv", "docker-ps-a-format-json.txt");
        let all = parse(&real).unwrap();
        assert_eq!(all.len(), real.lines().count());
        let authelia = all.iter().find(|c| c.name == "authelia").unwrap();
        assert_eq!(authelia.state, "running");
        assert_eq!(authelia.image, "authelia/authelia:latest");
    }

    #[test]
    fn an_empty_listing_is_no_container() {
        assert_eq!(parse(""), Ok(Vec::new()));
    }

    #[test]
    fn other_formats_fail_loudly() {
        assert!(parse("nginx running\n").unwrap_err().starts_with("line 1:"));
        assert_eq!(
            parse("{\"Names\":\"a\",\"State\":\"running\"}\n"),
            Err("line 1 lacks Image".to_owned())
        );
    }
}
