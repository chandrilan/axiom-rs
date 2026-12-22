//! `axiom versions notes [AREA]` (V-009): the short checklists of
//! `docs/major-upgrades.md`, embedded in the binary. Prints text only; it
//! runs nothing and changes nothing.

const DOCUMENT: &str = include_str!("../docs/major-upgrades.md");

/// The areas: the word of the command and the start of the heading.
const AREAS: [(&str, &str); 8] = [
    ("nextcloud", "Nextcloud AIO"),
    ("debian", "Debian-Release"),
    ("tools", "Werkzeug-Major"),
    ("images", "Docker-Images"),
    ("authelia", "Authelia"),
    ("mas", "MAS"),
    ("lk-jwt", "lk-jwt"),
    ("services", "Externe Dienste"),
];

/// Whether there is a checklist called `area`.
#[must_use]
pub fn has(area: &str) -> bool {
    AREAS.iter().any(|(name, _)| *name == area)
}

/// The text of one area, or the list of areas for `None`.
///
/// # Errors
/// The text to show if the area is unknown.
pub fn text(area: Option<&str>) -> Result<String, String> {
    let names = || AREAS.map(|(name, _)| name).join(", ");
    let Some(area) = area else {
        return Ok(format!(
            "Areas: {}\nShow one with 'axiom versions notes AREA'.\n",
            names()
        ));
    };
    let Some((_, heading)) = AREAS.iter().find(|(name, _)| *name == area) else {
        return Err(format!("Unknown area '{area}'. Areas: {}.", names()));
    };
    let mut found = String::new();
    let mut inside = false;
    for line in DOCUMENT.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            inside = title.starts_with(heading);
        }
        if inside {
            found.push_str(line);
            found.push('\n');
        }
    }
    if found.is_empty() {
        Err(format!("The notes for '{area}' are missing."))
    } else {
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_area_has_text() {
        for (name, _) in AREAS {
            let text = text(Some(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(text.starts_with("## "), "{name}");
        }
    }

    #[test]
    fn an_unknown_area_lists_the_known_ones() {
        let error = text(Some("nope")).unwrap_err();
        assert!(error.contains("nextcloud") && error.contains("lk-jwt"));
        assert!(text(None).unwrap().starts_with("Areas: nextcloud"));
    }
}
