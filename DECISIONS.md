# Entscheidungen

Kurzeinträge: Datum, Entscheidung, Grund.

- 2026-12-10: Neubau in eigenem Repo `axiom-rs` statt Unterordner `v2/` im Bash-Repo. Grund: saubere Wurzel, eigene Hooks, Regeln und Releases, kein Verschieben bei der Umschaltung. Die Bash-Historie bleibt im Repo `axiom`.
- 2026-12-10: Binary und Crate heißen `axiom`. Umbenennung der Repos (`axiom` zu `axiom-bash`, `axiom-rs` zu `axiom`) frühestens bei der Umschaltung; Remotes auf Server und Pi dann gezielt umstellen.
- 2026-12-10: Toolchain fest auf Rust 1.97.0, Edition 2024, `unsafe` verboten. Grund: reproduzierbare Builds.
- 2026-12-10: Clippy `pedantic` als Warnung, mit `-D warnings` ein Fehler. Grund: strenge Prüfung ohne Aufwand.
