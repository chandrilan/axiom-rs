<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/axiom-lockup-dark.svg">
    <img src="assets/logo/axiom-lockup-light.svg" alt="AXIOM" height="80">
  </picture>
</p>

<p align="center">
  <b>Automated eXecution of Infrastructure Operations &amp; Maintenance</b><br>
  Wartung für einen Heimserver und seinen Offsite-Pi, die man nicht mehr beaufsichtigen muss:<br>
  sichern, aktualisieren, neu starten, überwachen – und danach eine ruhige, verständliche Meldung.
</p>

<p align="center">
  🦀 Rust · 📦 eine Binärdatei für x86_64 und aarch64 · ⚡ ohne Interpreter und Laufzeitumgebung
  <br>
  🧪 über 900 Tests, viele mit echten Ausgaben des eigenen Servers · 🔒 <code>unsafe</code> ist per Compiler verboten, nicht nur unüblich
</p>

<p align="center">
  🌙 Nachtlauf mit Backup und Updates · ♻️ Wiederherstellung ohne Überschreiben · 🔔 eine Meldung statt dreißig<br>
  🏝️ Offsite-Kopie über Tor · ⏪ Rückfall bei fehlgeschlagenen Updates · 🧭 jeder Befehl mit <code>--dry-run</code>
</p>

---

## 🧭 Worum es geht

Ein Heimserver mit Docker, Nextcloud AIO und Matrix will gepflegt werden: Sicherungen müssen laufen und prüfbar sein, Updates sollen eingespielt werden, ohne dass dabei etwas kaputtgeht, und wenn etwas schiefläuft, möchte man es erfahren, aber nicht dreißig Mal. AXIOM übernimmt diese Arbeit und meldet sich mit einer ruhigen, verständlichen Zusammenfassung statt mit einem Strom von Einzelwarnungen.

Das Programm kennt zwei Rollen, die eine Maschine auch gemeinsam haben kann:

- 🖥️ **`service-node`**: der Server. Er führt nachts die Wartung aus, überwacht sich im Zehn-Minuten-Takt und hält die Borg-Repositories.
- 🥧 **`storage-node`**: der Raspberry Pi am Offsite-Standort. Er holt die verschlüsselten Backups ab, prüft die Datenträger und führt Dateisystem-Scrubs aus. Er ist nur über Tor erreichbar und startet nie von selbst neu.

## 🛠️ Was AXIOM tut

### 💾 Sichern und wiederherstellen

| Bereich | Beschreibung |
|---------|--------------|
| 🌙 **Nachtlauf** | Täglich um 03:00 Uhr: Backup, Timeshift, Updates, Nextcloud-Apps, Neustartentscheidung und ein konsolidierter Bericht am Morgen |
| 📦 **Backup** | Borg-Backups der Dienste (sie werden währenddessen angehalten und danach in der richtigen Reihenfolge gestartet), das Tagesbackup von Nextcloud AIO sowie Integritätsprüfung beider Repositories mit stichprobenartigem Restore-Test |
| ♻️ **Wiederherstellung** | `axiom restore` holt einzelne Dateien aus einem Archiv in ein neues Verzeichnis; Vorhandenes wird dabei nie überschrieben |
| 🏝️ **Offsite-Pi** | Abruf der Backups, Scrub und Datenträgerüberwachung auf dem Raspberry Pi |

### 🔄 Aktuell halten

| Bereich | Beschreibung |
|---------|--------------|
| ⬆️ **Updates** | apt-Updates nach Richtlinie; Docker-Container zweistufig (Pull vor dem Backup, Neustart danach, Rückfall der Images bei Fehlern); Neustarts nur bei Bedarf und wenn alle Sicherheitsbedingungen erfüllt sind |
| ⏱️ **Zeitsteuerung** | Eigener Scheduler mit Nachholfenster, Pausen und Zurückstellung; ein systemd-Timer startet ihn jede Minute |

### 👁️ Beobachten und melden

| Bereich | Beschreibung |
|---------|--------------|
| 📊 **Monitoring** | Dienste, Container, Endpunkte und systemd-Fehler alle zehn Minuten; Systemdiagnose (SMART, RAID, Kernel-Logs); Alarm nur bei neuen oder verschärften Vorfällen |
| 🩹 **Recovery** | Stellt nach jedem Start oder einem abgebrochenen Lauf Docker, Mounts, AIO und Dienste wieder her |
| 🔔 **Benachrichtigungen** | Matrix direkt per HTTP, danach E-Mail, zuletzt eine Datei; sensible Angaben werden aus jeder Nachricht entfernt |
| 🌐 **DynDNS** | IPv4 und IPv6 unabhängig voneinander, mit minütlicher Schnellprüfung |
| 🗄️ **Archiv** | Ereignisse und Messwerte in SQLite, dazu eine Prognose des Speicherbedarfs |

## 🚀 Schnellstart

Auf dem Server als root:

~~~sh
# Erstinstallation: Release-Binärdatei auf den Server übertragen (siehe docs/installation.md)
install -m 0755 axiom-x86_64 /usr/local/bin/axiom

axiom setup --role service-node   # oder storage-node (Pi): Verzeichnisse, Konfiguration, systemd-Units
$EDITOR /etc/axiom/config.toml /etc/axiom/secrets.toml
axiom check                 # Installations- und Konfigurationsprüfung
axiom setup --enable-timers # Scheduler und Monitoring aktivieren
axiom status                # Systemstatus anzeigen
~~~

Ausführliche Anleitung: [docs/installation.md](docs/installation.md).

## 📟 Regelmäßiger Betrieb

~~~sh
axiom status                # Boot-Status, Ausführungsläufe, Backups, Vorfälle, AIO, Dienste und Zeitpläne
axiom history show --days 1 # Ereignisse der letzten 24 Stunden anzeigen
axiom nightly --dry-run     # geplante Aktionen des Nachtlaufs anzeigen
axiom schedule              # Job-Zeitpläne anzeigen
axiom help                  # Befehlsübersicht nach Kategorien
axiom help backup           # Detailhilfe zu einem Befehl
~~~

Alle zustandsverändernden Befehle unterstützen --dry-run. Weitere Informationen enthält das [Betriebshandbuch](docs/betrieb.md).

## 📚 Dokumentation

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

## 🧪 Entwicklung

~~~sh
make hooks     # einmalig: Pre-Push-Hook installieren
make check     # fmt, clippy, nextest und cargo deny ausführen
make mutants BASE=<Commit>   # optional: Mutationstests nur für den seit BASE geänderten Code (kein Release-Schritt)
make mutants-all   # optional, einmal über Nacht: alle Mutanten (Stunden)
make release VERSION=0.1.4   # Release-Artefakte in dist/ erstellen (PUBLISH=1 veröffentlicht das GitHub-Release)
~~~

Erforderlich sind rustup (Toolchain-Version siehe rust-toolchain.toml), cargo-nextest und cargo-deny (Installation über cargo install --locked cargo-nextest cargo-deny). Die Entwicklungsrichtlinien für das Repository sind in [CLAUDE.md](CLAUDE.md) dokumentiert.
