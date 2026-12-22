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
  💾 Sicherung vor jedem Update · ⏪ automatischer Rückfall bei fehlgeschlagenen Container-Updates<br>
  🏝️ zweite Kopie an einem anderen Standort, vom Pi abgeholt und verschlüsselt · ✅ Backups per Stichproben-Restore geprüft<br>
  🩹 selbsttätige Wiederherstellung nach Neustart oder Abbruch · 🔔 eine zusammengefasste Meldung statt vieler Einzelwarnungen
</p>

<p align="center">
  🦀 Rust · 📦 eine Binärdatei für x86_64 und aarch64 · ⚡ ohne Interpreter und Laufzeitumgebung
</p>

---

## 🧭 Worum es geht

Ein Heimserver mit Docker, Nextcloud AIO und Matrix erfordert laufende Wartung: Sicherungen müssen erstellt und auf Wiederherstellbarkeit geprüft werden, Updates sollen ohne Ausfall eingespielt werden, Störungen müssen zuverlässig auffallen. AXIOM führt diese Aufgaben automatisch aus und fasst das Ergebnis in einer verständlichen Meldung zusammen, statt jede Einzelwarnung getrennt zu versenden.

## 🛠️ Was AXIOM tut

### 💾 Sichern und wiederherstellen

| Bereich | Beschreibung |
|---------|--------------|
| 🌙 **Nachtlauf** | Täglich um 03:00 Uhr: Backup, Timeshift, Updates, Nextcloud-Apps, Neustartentscheidung und ein konsolidierter Bericht am Morgen |
| 📦 **Backup** | Borg-Backups der Dienste (sie werden währenddessen angehalten und danach in der richtigen Reihenfolge gestartet), das Tagesbackup von Nextcloud AIO sowie Integritätsprüfung beider Repositories mit stichprobenartigem Restore-Test |
| ♻️ **Wiederherstellung** | `axiom restore` stellt einzelne Dateien oder Verzeichnisse aus einem Archiv in einem neuen Verzeichnis bereit; vorhandene Dateien bleiben unangetastet |
| 🏝️ **Offsite-Pi** | Zweite Kopie der Backups an einem anderen Standort: Abruf per SSH, Scrub und Datenträgerüberwachung auf dem Raspberry Pi |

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

## 🧩 Rollen

AXIOM kennt zwei Rollen, die eine Maschine auch gemeinsam übernehmen kann:

- 🖥️ **`service-node`**: der Server. Er führt nachts die Wartung aus, überwacht sich im Zehn-Minuten-Takt und hält die Borg-Repositories.
- 🥧 **`storage-node`**: der Raspberry Pi am Offsite-Standort. Er holt die verschlüsselten Backups per SSH ab, prüft die Datenträger und führt Dateisystem-Scrubs aus. Seine Administration läuft ausschließlich über Tor; er startet nie von selbst neu.

## 📏 Voraussetzungen und Grenzen

AXIOM ist für **eine** Installation gebaut und nicht für beliebige Server verallgemeinert.

| Bereich | Stand |
|---------|-------|
| System | Debian-artig mit apt und systemd, x86_64 oder aarch64, root |
| Dienste | Docker Compose; Sicherung mit Borg |
| Nextcloud | AIO wird vorausgesetzt: ohne AIO wartet die Wiederherstellung nach dem Start und gilt als unbestätigt |
| Meldungen | Matrix ist Pflicht; Mail und ntfy sind nur Rückfallebenen |
| DynDNS | nur INWX |
| Offsite | Raspberry Pi mit Btrfs-Platte, der die Sicherung per SSH abholt |
| Snapshots | Timeshift (optional) |
| Updates von AXIOM | `self-update` nimmt nur signierte Releases dieses Repositories; ein Fork braucht eigenen Schlüssel und Code-Anpassung |
| Sprache | Programmausgaben Englisch, Dokumentation Deutsch |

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

`--dry-run` zeigen den Plan, ohne etwas zu ändern, für `backup run`, `updates run`, `reboot run [--test]`, `boot recover`, `apps update [--now]`, `aio backup`, `nightly`, `setup`, `storage pull|scrub` und `monitor run`; alle anderen Befehle kennen es nicht. Von Hand ein- und ausschalten: `sudo axiom start|stop aio|services|all`. Weitere Informationen enthält das [Betriebshandbuch](docs/betrieb.md).

## 📚 Dokumentation

Wer AXIOM verstehen will, liest in dieser Reihenfolge: diese Seite (was es tut), [docs/betrieb.md](docs/betrieb.md) (der Nachtlauf und wie die Teile zusammenhängen), [ARCHITECTURE.md](ARCHITECTURE.md) (wie der Code aufgebaut ist) und [DECISIONS.md](DECISIONS.md) (warum es so ist).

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

## 🧪 Entwicklung

~~~sh
make hooks     # einmalig: Pre-Push-Hook installieren
make check     # fmt, clippy, nextest und cargo deny ausführen
make release VERSION=0.1.4   # Release-Artefakte zur Probe lokal nach dist/ bauen
~~~

Erforderlich sind rustup (Toolchain-Version siehe rust-toolchain.toml), cargo-nextest und cargo-deny (Installation über cargo install --locked cargo-nextest cargo-deny). Die Entwicklungsrichtlinien für das Repository sind in [CLAUDE.md](CLAUDE.md) dokumentiert.

## ⚖️ Lizenz

[GPL-3.0-or-later](LICENSE). Ohne Gewähr: AXIOM läuft als root, startet Dienste und Maschinen neu und löscht alte Sicherungsstände. Vor dem Einsatz lesen und zuerst mit `--dry-run` probieren.
