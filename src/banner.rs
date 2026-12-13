//! The `axiom --version` banner: a small rusty crab, shown only on a terminal.
//!
//! Output that is not a terminal (pipes, scripts, `self-update`'s self-test)
//! stays the single plain line `axiom X.Y.Z`; see `cli::run`.

/// The crab, every line the same width. Flakes of rust are the dots.
const CRAB: [&str; 6] = [
    r"   (\/)         (\/)    ",
    r"    \ \  .---.  / /     ",
    r"     \_\( o o )/_/      ",
    r"   .    (  -  )    .    ",
    r#"       /'"""""'\        "#,
    r"      ' '  .  ' '       ",
];

const RUST: &str = "\x1b[38;5;166m";
const FLAKE: &str = "\x1b[38;5;94m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// Whether the arguments ask for the version and nothing else.
#[must_use]
pub fn requested(args: &[String]) -> bool {
    matches!(
        args.iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice(),
        ["version" | "--version" | "-V"]
    )
}

/// Colours are used unless `NO_COLOR` is set or the terminal is `dumb`.
#[must_use]
pub fn use_color(no_color_set: bool, term: Option<&str>) -> bool {
    !no_color_set && term != Some("dumb")
}

/// The banner text, ending with a newline.
#[must_use]
pub fn render(version: &str, color: bool, taglines: (&str, &str)) -> String {
    let side = [
        None,
        Some((format!("axiom {version}"), BOLD)),
        Some((taglines.0.to_string(), DIM)),
        Some((taglines.1.to_string(), DIM)),
        None,
        None,
    ];
    let mut out = String::new();
    for (crab, text) in CRAB.iter().zip(side) {
        // No trailing blanks on lines without text beside the crab.
        let crab = if text.is_some() {
            crab
        } else {
            crab.trim_end()
        };
        if color {
            out.push_str(RUST);
            for c in crab.chars() {
                if c == '.' {
                    out.push_str(FLAKE);
                    out.push(c);
                    out.push_str(RUST);
                } else {
                    out.push(c);
                }
            }
            out.push_str(RESET);
        } else {
            out.push_str(crab);
        }
        if let Some((text, style)) = text {
            out.push_str("  ");
            if color {
                out.push_str(style);
                out.push_str(&text);
                out.push_str(RESET);
            } else {
                out.push_str(&text);
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_string()).collect()
    }

    #[test]
    fn only_the_bare_version_commands_ask_for_the_banner() {
        for words in [&["version"][..], &["--version"], &["-V"]] {
            assert!(requested(&args(words)), "{words:?}");
        }
        for words in [
            &[][..],
            &["version", "extra"],
            &["help"],
            &["--debug", "-V"],
        ] {
            assert!(!requested(&args(words)), "{words:?}");
        }
    }

    #[test]
    fn colour_follows_no_color_and_dumb_terminals() {
        assert!(use_color(false, Some("xterm-256color")));
        assert!(use_color(false, None));
        assert!(!use_color(true, Some("xterm")));
        assert!(!use_color(false, Some("dumb")));
    }

    #[test]
    fn the_crab_is_a_rectangle() {
        let width = CRAB[0].chars().count();
        assert!(CRAB.iter().all(|line| line.chars().count() == width));
    }

    #[test]
    fn plain_banner_has_no_escape_codes_and_names_the_version() {
        let text = render("1.2.3", false, crate::egg::PLAIN_TAGLINE);
        assert!(!text.contains('\x1b'));
        assert_eq!(text.lines().count(), CRAB.len());
        assert!(text.lines().nth(1).unwrap().ends_with("axiom 1.2.3"));
        assert!(text.contains("Rust never sleeps."));
    }

    #[test]
    fn coloured_banner_resets_every_line() {
        let text = render("1.2.3", true, crate::egg::PLAIN_TAGLINE);
        assert!(text.lines().all(|line| line.ends_with(RESET)));
        assert!(text.contains(RUST));
    }
}
