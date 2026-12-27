//! `axiom completion bash` (V-482): the script for the Tab key, made from the
//! table of the help texts, so that it cannot fall behind. `axiom setup`
//! installs it with the names of this machine (jobs, scripts, stacks).

use super::help::{self, COMMANDS};
use crate::error::Result;
use crate::fsutil;
use crate::lists::{self, List};
use crate::paths::Paths;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Where bash-completion looks the script up when `axiom` is completed.
const FILE: &str = "usr/share/bash-completion/completions/axiom";

/// The names a machine has; empty where they cannot be read.
#[derive(Default)]
struct Names {
    jobs: Vec<String>,
    scripts: Vec<String>,
    stacks: Vec<String>,
}

impl Names {
    fn read(paths: &Paths) -> Self {
        let schedule = crate::tick::conf::Config::load(paths);
        // Only words that the shell takes as they are.
        let plain = |name: &String| {
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        };
        let jobs = |scripts: bool| {
            schedule
                .jobs
                .iter()
                .filter(|job| !scripts || job.script.is_some())
                .map(|job| job.name.clone())
                .filter(plain)
                .collect()
        };
        Self {
            jobs: jobs(false),
            scripts: jobs(true),
            stacks: lists::entries_quiet(paths, List::ManagedCompose, false)
                .unwrap_or_default()
                .iter()
                .map(|file| crate::services::project_name(file))
                .filter(plain)
                .collect(),
        }
    }
}

/// What follows a command: the words after its name, those after each of
/// them, and those after a name given in their place.
#[derive(Default)]
struct Words<'a> {
    first: BTreeSet<&'a str>,
    after: BTreeMap<&'a str, BTreeSet<&'a str>>,
    after_name: BTreeSet<&'a str>,
}

fn words<'a>(command: &'a help::Command, names: &'a Names) -> Words<'a> {
    let placeholder = |word: &str| -> &[String] {
        match (word, command.name) {
            ("JOB", _) => &names.jobs,
            ("NAME", "script") => &names.scripts,
            ("NAME", _) => &names.stacks,
            _ => &[],
        }
    };
    let literal = |word: &str| {
        word.bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'-')
            .then_some(())
    };
    let mut found = Words::default();
    for (usage, _) in command.usage {
        let mut tokens = usage.split_whitespace().map(|t| t.trim_matches(['[', ']']));
        let Some(head) = tokens.next() else { continue };
        let rest: Vec<&str> = tokens
            .flat_map(|t| t.split('|'))
            .map(|t| t.trim_matches(['[', ']']))
            .collect();
        for head in head.split('|') {
            if literal(head).is_some() {
                found.first.insert(head);
            } else {
                found
                    .first
                    .extend(placeholder(head).iter().map(String::as_str));
            }
            for word in &rest {
                let next: Vec<&str> = if literal(word).is_some() {
                    vec![word]
                } else {
                    placeholder(word).iter().map(String::as_str).collect()
                };
                if literal(head).is_some() {
                    found.after.entry(head).or_default().extend(next);
                } else {
                    found.after_name.extend(next);
                }
            }
        }
    }
    found
}

fn list(words: &BTreeSet<&str>) -> String {
    words.iter().copied().collect::<Vec<_>>().join(" ")
}

fn script(paths: &Paths) -> String {
    let names = Names::read(paths);
    let roles = crate::roles::Roles::read(paths);
    let shown: Vec<&help::Command> = COMMANDS
        .iter()
        .filter(|c| c.is_public() && c.fits(roles))
        .collect();
    let mut top: BTreeSet<&str> = shown.iter().map(|c| c.name).collect();
    top.insert("help");
    let mut cases = format!("        help) words=\"{}\" ;;\n", list(&top));
    for command in shown {
        let found = words(command, &names);
        if found.first.is_empty() {
            continue;
        }
        let name = command.name;
        let _ = write!(
            cases,
            "        {name})\n            if ((COMP_CWORD == i + 1)); then words=\"{}\"\n",
            list(&found.first)
        );
        if !(found.after.is_empty() && found.after_name.is_empty()) {
            cases.push_str("            else case \"${COMP_WORDS[i+1]}\" in\n");
            for (word, next) in &found.after {
                let _ = writeln!(cases, "                {word}) words=\"{}\" ;;", list(next));
            }
            // A word without anything after it gets nothing.
            let bare: Vec<&str> = found
                .first
                .iter()
                .copied()
                .filter(|w| !found.after.contains_key(w))
                .filter(|w| {
                    command
                        .usage
                        .iter()
                        .any(|(u, _)| u.split(' ').next() == Some(w))
                })
                .collect();
            if !bare.is_empty() {
                let _ = writeln!(cases, "                {}) ;;", bare.join("|"));
            }
            if !found.after_name.is_empty() {
                let _ = writeln!(
                    cases,
                    "                *) words=\"{}\" ;;",
                    list(&found.after_name)
                );
            }
            cases.push_str("                esac\n");
        }
        cases.push_str("            fi ;;\n");
    }
    format!(
        "# Tab completion for axiom. Written by 'axiom setup'; changes are lost.\n\
         _axiom() {{\n    \
             local cur=${{COMP_WORDS[COMP_CWORD]}} words= i=1\n    \
             [[ ${{COMP_WORDS[1]}} == --debug ]] && i=2\n    \
             if ((COMP_CWORD == i)); then\n        \
                 words=\"{}\"\n    \
             else\n        \
                 case \"${{COMP_WORDS[i]}}\" in\n{cases}        \
                 esac\n    \
             fi\n    \
             COMPREPLY=($(compgen -W \"$words\" -- \"$cur\"))\n\
         }}\n\
         complete -F _axiom axiom\n",
        list(&top)
    )
}

/// `axiom completion bash`.
pub(super) fn print(paths: &Paths, out: &mut dyn std::io::Write) -> u8 {
    u8::from(out.write_all(script(paths).as_bytes()).is_err())
}

/// Writes the script where it changed; `true` if it was written.
pub(super) fn install(paths: &Paths) -> Result<bool> {
    let file = paths.root().join(FILE);
    let text = script(paths);
    if std::fs::read_to_string(&file).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    fsutil::write_atomic(&file, text.as_bytes(), 0o644)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    /// What the Tab key offers after `line`, from the real shell.
    fn offered(script: &str, line: &str) -> String {
        let program = format!(
            "{script}COMP_WORDS=({line} ''); COMP_CWORD=$((${{#COMP_WORDS[@]}} - 1)); _axiom; echo \"${{COMPREPLY[*]}}\""
        );
        let out = std::process::Command::new("bash")
            .args(["-c", &program])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn the_shell_gets_commands_subcommands_options_and_names() {
        let bench = Bench::new();
        bench.write(
            "etc/axiom/config.toml",
            "ROLES = [\"service-node\"]\n[[compose]]\nfile = \"/opt/docker/web/compose.yaml\"\n",
        );
        let script = script(&bench.paths);
        let top = offered(&script, "axiom");
        assert!(top.contains("backup") && top.contains("help"), "{top}");
        assert!(!top.contains("tick"), "{top}");
        assert_eq!(
            offered(&script, "axiom --debug help"),
            offered(&script, "axiom help")
        );
        let backup = offered(&script, "axiom backup");
        assert!(
            backup.contains("run") && backup.contains("coverage"),
            "{backup}"
        );
        assert_eq!(offered(&script, "axiom backup run"), "--dry-run");
        assert!(offered(&script, "axiom stop").contains("web"), "{script}");
        assert!(offered(&script, "axiom schedule").contains("nightly"));
        assert!(offered(&script, "axiom schedule pause").contains("nightly"));
        assert_eq!(
            offered(&script, "axiom schedule nightly"),
            "default off once"
        );
        assert_eq!(offered(&script, "axiom version"), "");
    }

    #[test]
    fn setup_writes_the_script_once() {
        let bench = Bench::new();
        assert!(install(&bench.paths).unwrap());
        assert!(!install(&bench.paths).unwrap());
    }
}
