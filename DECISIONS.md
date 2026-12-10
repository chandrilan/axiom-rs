# Entscheidungen

Kurzeinträge: Datum, Entscheidung, Grund.

- 2026-12-10: Neubau in eigenem Repo `axiom-rs` statt Unterordner `v2/` im Bash-Repo. Grund: saubere Wurzel, eigene Hooks, Regeln und Releases, kein Verschieben bei der Umschaltung. Die Bash-Historie bleibt im Repo `axiom`.
- 2026-12-10: Binary und Crate heißen `axiom`. Umbenennung der Repos (`axiom` zu `axiom-bash`, `axiom-rs` zu `axiom`) frühestens bei der Umschaltung; Remotes auf Server und Pi dann gezielt umstellen.
- 2026-12-10: Toolchain fest auf Rust 1.97.0, Edition 2024, `unsafe` verboten. Grund: reproduzierbare Builds.
- 2026-12-10: Clippy `pedantic` als Warnung, mit `-D warnings` ein Fehler. Grund: strenge Prüfung ohne Aufwand.
- 2026-12-10: Konfigurationsdateien heißen `config.toml` und `secrets.toml` (V-002); Schlüsselnamen bleiben (`HOSTNAME`, `MATRIX_TOKEN` …). Zahlen sind TOML-Ganzzahlen, `yesno` ist ein TOML-Boolean, ein leerer String zählt wie "nicht gesetzt". Grund: echte Typen ohne Sonderparser.
- 2026-12-10: Schema der Einstellungen liegt im Code (`config/schema.rs`), nicht in einer TSV-Datei. Grund: Typen und Pflichtfelder werden vom Compiler geprüft; die Datei zur Laufzeit war nur Bash-Aufbau. Zusätzlich aufgenommen: `SIGNUPS_COMPOSE_FILE`, `SIGNUPS_NOTIFY_DIR` (stehen in `docs/verhalten/signups.md`, aber nicht in der Bash-TSV).
- 2026-12-10: Laufmarker, Sperren und Zustand ersetzen die Bash-Formate: Marker als TOML, Sperren mit `std::fs::File::try_lock` (kein `unsafe`, keine Abhängigkeit), `begin` verlangt `MaintenanceLock` als Typ-Beweis. Grund: Fehlbedienung wird zum Übersetzungsfehler.
- 2026-12-10: Prozess-Aufrufe starten eine eigene Prozessgruppe; bei Zeitüberschreitung SIGTERM an die Gruppe, nach 30 s SIGKILL. Grund: Kindprozesse (z. B. von `borg` oder `docker`) sollen nicht weiterlaufen.
- 2026-12-10: Matrix-TLS über `rustls` mit dem `ring`-Anbieter statt `aws-lc`. Grund: `aws-lc` braucht mehr Bauwerkzeuge und erschwert statisches Bauen für aarch64 und musl (V-004). `ring::default_provider` ist als veraltet markiert, weil ohne Post-Quanten-Schlüsselaustausch; für den eigenen Matrix-Server ohne Folgen (`#[allow(deprecated)]` mit Kommentar).
- 2026-12-10: Abhängigkeiten Phase B (je mit Zweck): `serde`, `serde_json` (Marker, Historie-Werte, Matrix-Nutzlast), `toml` (Konfiguration, Marker), `rusqlite` mit `bundled` (Historie, V-001), `ureq` mit `rustls-no-provider` und `rustls-webpki-roots` plus `rustls` mit `ring` (Matrix per HTTP, V-005), `jiff` (Zeitzonen, Sommerzeit, Zeitplan-Slots), `rustix` mit `process` (Signal an Prozessgruppe, sicher statt `libc`); nur für Tests: `insta` (Snapshot der Meldungstexte), `tempfile`. `cargo deny`: zusätzlich Lizenz `CDLA-Permissive-2.0` erlaubt (Mozilla-Wurzelzertifikate in `webpki-roots`, Daten, kein Code).
