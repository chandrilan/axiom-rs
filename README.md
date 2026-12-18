<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/axiom-lockup-dark.svg">
    <img src="assets/logo/axiom-lockup-light.svg" alt="AXIOM" height="80">
  </picture>
</p>

# AXIOM

Automated eXecution of Infrastructure Operations & Maintenance.

AXIOM ist ein in Rust geschriebenes Wartungsprogramm für einen Debian-Heimserver und einen Raspberry Pi als Offsite-Standort. Es wird als einzelne statische Binärdatei (x86_64 und aarch64) ausgeliefert, enthält kein `unsafe` und wird mit Tests auf Grundlage realer Programmausgaben entwickelt.

---

## Überblick

Auf dem Server führt AXIOM täglich um 03:00 Uhr die Wartung aus (Docker, Nextcloud AIO, Matrix u. a.) und fasst das Ergebnis in einer Statusmeldung am Morgen zusammen. Auf dem Raspberry Pi ruft es die verschlüsselten Borg-Backups ab, überwacht die Datenträger und führt Dateisystem-Scrubs aus. Welche Aufgaben eine Maschine übernimmt, bestimmt ihre Rolle (`service-node` oder `storage-node`).

## Funktionsumfang

| Bereich | Beschreibung |
|---------|--------------|
| **Nachtlauf** | Backup, Timeshift, Updates, Nextcloud-Apps, Neustartentscheidung und konsolidierter Statusbericht |
| **Backup** | Borg-Backups der Dienste (Dienste werden währenddessen angehalten und anschließend geordnet gestartet), Nextcloud-AIO-Tagesbackup sowie Integritätsprüfung beider Repositories mit stichprobenartigem Restore-Test |
| **Updates** | apt-Updates gemäß Richtlinie, zweistufige Aktualisierung der Docker-Container (Pull vor dem Backup, Neustart danach, Rückfall der Images bei Fehlern), Fallback-Images sowie Neustarts nur bei Bedarf und erfüllten Sicherheitsbedingungen |
| **Monitoring** | Überwachung im 10-Minuten-Intervall (u. a. Dienste, Container, Endpunkte und systemd-Fehler), Systemdiagnose (SMART, RAID, Kernel-Logs) sowie Alarmierung nur bei neuen oder eskalierten Vorfällen |
| **Wiederherstellung** | `axiom restore` holt einzelne Dateien aus einem Borg-Archiv in ein neues Verzeichnis; vorhandene Daten werden nie überschrieben |
| **Recovery** | Wiederherstellung von Docker, Mounts, AIO und Diensten nach jedem Systemstart oder einem abgebrochenen Ausführungslauf |
| **DynDNS** | Unabhängige Aktualisierung von IPv4 und IPv6 mit minütlicher Schnellprüfung |
| **Benachrichtigungen** | Versand über Matrix (direkt per HTTP), anschließend E-Mail und zuletzt Datei; sensible Informationen werden aus allen Nachrichten entfernt |
| **Offsite-Pi** | Abruf der Backups, Dateisystem-Scrub und Datenträgerüberwachung; der Pi ist ausschließlich über Tor erreichbar |
| **Archivierung** | Speicherung von Ereignissen und Messwerten in SQLite sowie Prognose des Speicherbedarfs |
| **Zeitsteuerung** | Job-Scheduler mit Nachholfenster, Pausierung und Zurückstellung; ein systemd-Timer wird minütlich ausgeführt und aktiviert den Scheduler |

## Schnellstart

Auf dem Server als root:

~~~sh
# Erstinstallation: Release-Binärdatei auf den Server übertragen (siehe docs/installation.md)
install -m 0755 axiom-x86_64 /usr/local/bin/axiom

axiom setup                 # Verzeichnisse, Konfiguration und systemd-Units einrichten
$EDITOR /etc/axiom/config.toml /etc/axiom/secrets.toml
axiom check                 # Installations- und Konfigurationsprüfung
axiom setup --enable-timers # Scheduler und Monitoring aktivieren
axiom status                # Systemstatus anzeigen
~~~

Ausführliche Anleitung: [docs/installation.md](docs/installation.md).

## Regelmäßiger Betrieb

~~~sh
axiom status                # Boot-Status, Ausführungsläufe, Backups, Vorfälle, AIO, Dienste und Zeitpläne
axiom history show --days 1 # Ereignisse der letzten 24 Stunden anzeigen
axiom nightly --dry-run     # geplante Aktionen des Nachtlaufs anzeigen
axiom schedule              # Job-Zeitpläne anzeigen
axiom help                  # Befehlsübersicht nach Kategorien
axiom help backup           # Detailhilfe zu einem Befehl
~~~

Alle zustandsverändernden Befehle unterstützen --dry-run. Weitere Informationen enthält das [Betriebshandbuch](docs/betrieb.md).

## Dokumentation

| Dokument | Inhalt |
|----------|--------|
| [docs/installation.md](docs/installation.md) | Erstinstallation, Updates und Rollback |
| [docs/konfiguration.md](docs/konfiguration.md) | config.toml, secrets.toml, Listen und Zeitplanung |
| [docs/betrieb.md](docs/betrieb.md) | Zeitplanung, Nachtlauf, Benachrichtigungen, Fehlerbehebung und Offsite-Pi |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Softwarearchitektur und Code-Struktur |
| [DECISIONS.md](DECISIONS.md) | Architektur- und Implementierungsentscheidungen mit Begründung |
| [CHANGELOG.md](CHANGELOG.md) | Änderungen nach Version |
| [docs/major-upgrades.md](docs/major-upgrades.md) | Checklisten für größere Versions-Upgrades |
| [docs/proposals.md](docs/proposals.md) | Liste geplanter Erweiterungen und Vorschläge |
| [docs/plan.md](docs/plan.md) | Entwicklungsplan und Fortschrittsübersicht |

## Entwicklung

~~~sh
make hooks     # einmalig: Pre-Push-Hook installieren
make check     # fmt, clippy, nextest und cargo deny ausführen
make mutants BASE=<Commit>   # optional: Mutationstests nur für den seit BASE geänderten Code (kein Release-Schritt)
make mutants-all   # optional, einmal über Nacht: alle Mutanten (Stunden)
make release VERSION=0.1.4   # Release-Artefakte in dist/ erstellen (PUBLISH=1 veröffentlicht das GitHub-Release)
~~~

Erforderlich sind rustup (Toolchain-Version siehe rust-toolchain.toml), cargo-nextest und cargo-deny (Installation über cargo install --locked cargo-nextest cargo-deny). Die Entwicklungsrichtlinien für das Repository sind in [CLAUDE.md](CLAUDE.md) dokumentiert.
