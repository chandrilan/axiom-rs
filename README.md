<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/axiom-lockup-dark.svg">
    <img src="assets/logo/axiom-lockup-light.svg" alt="AXIOM" height="80">
  </picture>
</p>

# AXIOM

Automatisierung für Homeserver und Offsite-Raspberry-Pi (Backup, Updates, Monitoring, Nachtlauf), in Rust. Ablösung der Bash-Version aus dem Repo `axiom`. Status: Phase B (Grundgerüst) umgesetzt, noch nichts produktiv; die Funktionen folgen in Phase C. Plan: [docs/plan.md](docs/plan.md).

## Entwicklung

```sh
make hooks   # einmalig: Pre-Push-Hook aktivieren
make check   # fmt, clippy, nextest, cargo deny
```

Benötigt `rustup`, `cargo-nextest`, `cargo-deny` (`cargo install --locked cargo-nextest cargo-deny`).

## Logo

Ein Logo in mehreren Formen, alle in `assets/logo/`: Symbol (drei Rost-Schichten als A), Wortmarke (das o ist ein Zahnrad) und Lockup aus beiden, je hell und dunkel als SVG (ohne Schriftart, Buchstaben sind Pfade); dazu App-Icon, Favicon und das Bild für die Social-Preview. Das Symbol dient für alles Kleine und Quadratische, das Lockup für Kopfzeilen und Banner. Farben: Schiefer `#1B1F27`, Kupfer `#E8743B`, Creme `#F4F1EA`.

## Dokumente

- [docs/behaviour/](docs/behaviour/README.md): Verhaltenserfassung (Phase A)
- [docs/proposals.md](docs/proposals.md): Vorschlagsliste (Abweichungen und Neues)
- [ARCHITECTURE.md](ARCHITECTURE.md), [DECISIONS.md](DECISIONS.md), [CHANGELOG.md](CHANGELOG.md)
