//! Reading a TOML file so that an error says where it is (V-295): the line,
//! and for a key that is there twice its name and both lines. Never a value,
//! it could be a secret.

/// Parses `text`.
///
/// # Errors
/// What is wrong and in which line.
pub fn table(text: &str) -> Result<toml::Table, String> {
    text.parse::<toml::Table>()
        .map_err(|error| describe(text, &error))
}

fn describe(text: &str, error: &toml::de::Error) -> String {
    let message = error.message();
    let Some(span) = error.span() else {
        return message.to_owned();
    };
    let line = line_of(text, span.start);
    if message == "duplicate key"
        && let Some(key) = text.get(span).map(str::trim).filter(|k| is_key(k))
    {
        return match first_line_of(text, key, line) {
            Some(first) => format!("duplicate key {key} in line {line} (already in line {first})"),
            None => format!("duplicate key {key} in line {line}"),
        };
    }
    format!("{message} (line {line})")
}

/// The number of the line that holds the byte `at`, from 1.
fn line_of(text: &str, at: usize) -> usize {
    let before = &text.as_bytes()[..at.min(text.len())];
    1 + before.iter().fold(0, |n, b| n + usize::from(*b == b'\n'))
}

/// A bare key: anything else is not shown, it might be part of a value.
fn is_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The line before `line`, in the same table, that sets `key`; for the
/// header of a table the line with the same header.
fn first_line_of(text: &str, key: &str, line: usize) -> Option<usize> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let own = *lines.get(line - 1)?;
    if own.starts_with('[') {
        let header = |l: &str| l.split('#').next().unwrap_or_default().trim().to_owned();
        return lines[..line - 1]
            .iter()
            .position(|l| header(l) == header(own))
            .map(|index| index + 1);
    }
    lines[..line - 1]
        .iter()
        .enumerate()
        .rev()
        .take_while(|(_, l)| !l.starts_with('['))
        .find(|(_, l)| {
            l.strip_prefix(key)
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        })
        .map(|(index, _)| index + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_that_is_there_twice_is_named_with_both_lines() {
        // 2026-12-22: the key was already there, empty, from `config sync`.
        let text = "HOSTNAME = \"a\"\nOFFSITE_TARGET = \"\"\n\nOFFSITE_TARGET = \"me@secret\"\n";
        assert_eq!(
            table(text).unwrap_err(),
            "duplicate key OFFSITE_TARGET in line 4 (already in line 2)"
        );
    }

    #[test]
    fn the_same_key_of_another_table_is_not_the_first_one() {
        let text = "name = 1\n[a]\nx = 1\nname = 2\nname = 3\n";
        assert_eq!(
            table(text).unwrap_err(),
            "duplicate key name in line 5 (already in line 4)"
        );
    }

    #[test]
    fn a_table_that_is_there_twice_is_named_too() {
        let error = table("[monitor]\na = 1\n[backup]\n[monitor] # again\n").unwrap_err();
        assert_eq!(error, "duplicate key monitor in line 4 (already in line 1)");
    }

    #[test]
    fn other_errors_name_the_line_and_never_the_value() {
        for text in [
            "a = 1\nTOKEN = hunter2secret\n",
            "a = 1\nTOKEN = \"hunter2secret\n",
            "a = 1\nTOKEN \"hunter2secret\"\n",
            "a = 1\n\"hunter2secret\" = 1\n\"hunter2secret\" = 1\n",
        ] {
            let error = table(text).unwrap_err();
            assert!(error.contains("line "), "{error}");
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}
