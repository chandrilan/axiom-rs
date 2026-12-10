# AXIOM

Automatisierung für Homeserver und Offsite-Raspberry-Pi (Backup, Updates, Monitoring, Nachtlauf), in Rust. Ablösung der Bash-Version aus dem Repo `axiom`. Status: Phase B (Grundgerüst) umgesetzt, noch nichts produktiv; die Funktionen folgen in Phase C. Plan: [docs/plan.md](docs/plan.md).

## Entwicklung

```sh
make hooks   # einmalig: Pre-Push-Hook aktivieren
make check   # fmt, clippy, nextest, cargo deny
```

Benötigt `rustup`, `cargo-nextest`, `cargo-deny` (`cargo install --locked cargo-nextest cargo-deny`).

## Dokumente

- [docs/verhalten/](docs/verhalten/README.md): Verhaltenserfassung (Phase A)
- [docs/vorschlaege.md](docs/vorschlaege.md): Vorschlagsliste (Abweichungen und Neues)
- [ARCHITECTURE.md](ARCHITECTURE.md), [DECISIONS.md](DECISIONS.md), [CHANGELOG.md](CHANGELOG.md)
