<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/axiom-lockup-dark.svg">
    <img src="assets/logo/axiom-lockup-light.svg" alt="AXIOM" height="80">
  </picture>
</p>

<p align="center">
  <b>Der Hausmeister für Homeserver und Offsite-Raspberry-Pi.</b><br>
  Backup · Updates · Neustart · Überwachung · Meldungen, in einer statischen Rust-Datei.
</p>

<p align="center">
  🦀 Rust · 📦 eine Datei für x86_64 und aarch64 · 🔒 kein <code>unsafe</code> · 🧪 Tests gegen echte Ausgaben
</p>

---

AXIOM läuft jede Nacht um 03:00 und hält einen Debian-Homeserver (Docker, Nextcloud AIO, Matrix u. a.) in Schuss. Du bekommst **eine** Nachricht am Morgen statt zwanzig Warnungen in der Nacht. Auf dem Raspberry Pi bei der Zweitkopie zieht AXIOM die verschlüsselten Borg-Sicherungen, prüft die Platte und scrubbt das Dateisystem.

> ℹ️ AXIOM 2 löst die Bash-Version (`axiom-bash`) ab und läuft seit dem 2026-12-12 produktiv. Den Stand zeigt [docs/plan.md](docs/plan.md).

## ✨ Was AXIOM tut

| | Bereich | Kurz gesagt |
|---|---------|-------------|
| 🌙 | **Nachtlauf** | Backup, Timeshift, Updates, Nextcloud-Apps, Neustart-Entscheidung, eine Zusammenfassung |
| 💾 | **Backup** | Borg-Sicherung der Dienste (Dienste stehen währenddessen, danach geordnet wieder auf), Nextcloud-AIO-Tagesbackup, Prüfung beider Repositories mit Restore-Stichprobe |
| 🔄 | **Updates** | apt nach Richtlinie, Docker-Container über Watchtower, Rückfall-Images, Neustart nur wenn nötig und sicher |
| 🩺 | **Überwachung** | Monitor alle 10 Minuten (u. a. Dienste, Container, Endpunkte, systemd-Fehler), Gesundheitsprüfung (SMART, RAID, Kernel-Log), Alarm nur bei Neuem oder Verschärftem |
| 🧯 | **Recovery** | Nach jedem Boot oder abgebrochenen Lauf: Docker, Mounts, AIO und Dienste wiederherstellen |
| 🌍 | **DynDNS** | IPv4 und IPv6 unabhängig, minütliche Schnellprüfung |
| 📬 | **Meldungen** | Matrix direkt per HTTP, dann E-Mail, dann Datei; Geheimnisse werden aus jedem Text entfernt |
| 🍓 | **Offsite-Pi** | Pull der Sicherung, Scrub, Platten-Wächter; der Pi ist nur über Tor erreichbar |
| 🗄️ | **Archiv** | Ereignisse und Messwerte in SQLite, Prognose für den Speicherbedarf |
| ⏱️ | **Eigener Takt** | Zeitplan mit Nachholfenster, Pause und Zurückstellung; ein systemd-Timer pro Minute startet ihn |

## 🚀 Schnellstart

Auf dem Server, als root:

```sh
# Erstinstallation: Release-Datei auf den Server legen (siehe docs/installation.md)
install -m 0755 axiom-x86_64 /usr/local/bin/axiom

axiom setup                 # Verzeichnisse, Konfiguration, systemd-Units
$EDITOR /etc/axiom/config.toml /etc/axiom/secrets.toml
axiom check                 # ist alles an seinem Platz?
axiom setup --enable-timers # Takt und Monitor starten
axiom status                # Überblick
```

Ausführlich: [docs/installation.md](docs/installation.md).

## 🧭 Der tägliche Umgang

```sh
axiom status                # Boot, Läufe, Backups, Vorfälle, AIO, Dienste, Zeitpläne
axiom history show --days 1 # was ist in den letzten 24 Stunden passiert?
axiom nightly --dry-run     # was würde der Nachtlauf tun?
axiom schedule              # wann laufen die Jobs?
axiom help                  # alle Befehle, nach Gruppen
axiom help backup           # ein Befehl im Detail
```

Alles, was etwas verändert, kennt `--dry-run`. Mehr im [Betriebshandbuch](docs/betrieb.md).

## 📚 Dokumentation

| Dokument | Inhalt |
|----------|--------|
| [docs/installation.md](docs/installation.md) | Erstinstallation, Updates, Rückweg |
| [docs/konfiguration.md](docs/konfiguration.md) | `config.toml`, `secrets.toml`, Listen, Zeitplan |
| [docs/betrieb.md](docs/betrieb.md) | Zeitplan, Nachtlauf, Meldungen, Störungen, Pi |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Aufbau des Codes |
| [DECISIONS.md](DECISIONS.md) | Entscheidungen mit Grund |
| [CHANGELOG.md](CHANGELOG.md) | Änderungen je Version |
| [docs/behaviour/](docs/behaviour/README.md) | genaue Verhaltensbeschreibung je Bereich |
| [docs/major-upgrades.md](docs/major-upgrades.md) | Checklisten für große Versionssprünge |
| [docs/proposals.md](docs/proposals.md) | Vorschlagsliste |
| [docs/plan.md](docs/plan.md) | Plan und Fortschritt |

## 🛠️ Entwicklung

```sh
make hooks     # einmalig: Pre-Push-Hook aktivieren
make check     # fmt, clippy, nextest, cargo deny
make mutants   # von Hand auf dem Laptop, vor Releases
make release VERSION=0.1.4   # baut dist/ (PUBLISH=1 erstellt das GitHub-Release)
```

Benötigt `rustup` (die Version steht in `rust-toolchain.toml`), `cargo-nextest` und `cargo-deny` (`cargo install --locked cargo-nextest cargo-deny`). Die Regeln für die Arbeit am Repo stehen in [CLAUDE.md](CLAUDE.md).
