# Installation

AXIOM ist eine einzige statische Datei ohne Laufzeitabhängigkeiten (kein `jq`, kein Python, keine Rust-Toolchain auf dem Server). Sie liegt als GitHub-Release bereit:

| Datei | Für |
|-------|-----|
| `axiom-x86_64` und `axiom-x86_64.sha256` | Server (Debian, x86_64) |
| `axiom-aarch64` und `axiom-aarch64.sha256` | Raspberry Pi |

Das Repo ist privat. Ein Release lädt man darum mit angemeldetem `gh` herunter (Laptop), nicht per anonymem `curl`.

## Erstinstallation

Auf dem Laptop:

```sh
gh release download --repo chandrilan/axiom-rs --pattern 'axiom-x86_64*'
sha256sum -c axiom-x86_64.sha256
scp axiom-x86_64 server:/tmp/axiom
```

Auf dem Server (als root):

```sh
install -m 0755 /tmp/axiom /usr/local/bin/axiom
axiom --version

axiom setup                  # /etc/axiom, /var/lib/axiom, /var/log/axiom, systemd-Units
```

Danach die beiden Dateien in `/etc/axiom/` ausfüllen (siehe [konfiguration.md](konfiguration.md)):

- `config.toml`: Einstellungen und Listen
- `secrets.toml`: Geheimnisse (`BORG_PASSPHRASE`, `MATRIX_TOKEN`, …), Rechte 0600

```sh
axiom check --config         # Konfiguration (Syntax, Rechte, Werte) und Listen (Ziele, Compose-Dateien, URLs)
axiom check                  # ist alles an seinem Platz? (ändert nichts)
axiom nightly --dry-run      # was würde der Nachtlauf tun?

axiom setup --role service-node --enable-timers  # Rolle wählen (am Terminal fragt setup), startet die Timer
axiom status
```

Takt und Monitor sind zwei systemd-Timer (jede Minute bzw. alle 10 Minuten). Alles Weitere, auch der Nachtlauf, hängt am Takt.

## Raspberry Pi

Gleiche Datei, Architektur `aarch64`, gleiche Bedienung wie auf dem Server (V-078): `axiom setup`, `config.toml` mit `ROLES = ["storage-node"]`, `secrets.toml` mit dem Matrix-Token (Meldeweg wie am Server), `axiom setup --enable-timers`. Der Takt startet `storage-pull` (alle 15 Minuten, V-219), `storage-scrub` (am 1. um 06:00) und `storage-apt` (06:00, apt-Updates ohne Neustart; `unattended-upgrades` danach abschalten: `sudo systemctl disable --now apt-daily-upgrade.timer`); nach einem Neustart meldet er mit `disk-check --boot` den letzten Zustand davor. Takt- und Monitor-Timer laufen wie am Server, der Monitor überwacht auch die Backup-Platte; einen Nachtlauf hat der Pi nicht. Er ist nur über Tor erreichbar (SSH-Alias `tor-pi`), startet nie von selbst neu und braucht keine offenen Ports.

## Aktualisieren

```sh
axiom self-update --check      # gibt es etwas Neueres?
sudo axiom self-update         # holt das Release, prüft SHA-256, Selbsttest, atomarer Tausch
axiom self-update --rollback   # zurück zur vorigen Datei (axiom.prev)
```

`self-update` läuft nur von Hand, hält die Wartungssperre und verweigert den Dienst, solange ein Nachtlauf aktiv ist. Das alte Programm bleibt als `axiom.prev` liegen. Als Anmeldung nimmt es `GITHUB_TOKEN` aus `secrets.toml` oder, wenn dort nichts steht, den Token von `gh auth token`. Bevor etwas ersetzt wird, müssen drei Dinge stimmen: die Prüfsumme des Releases, `--version` nennt die Version des Releases und `check --config` besteht (aufgerufen als `config validate`, das dafür erhalten bleibt) mit der vorhandenen Konfiguration.

Ersatzweg ohne Release: `axiom self-update --build` baut aus dem Quelltext (`SELF_UPDATE_REPO` und `SELF_UPDATE_BUILD_USER` in der Konfiguration, Rust unter einem normalen Benutzer).

## Ein Release veröffentlichen

Version in `Cargo.toml` und `CHANGELOG.md` erhöhen, committen und pushen, dann auf GitHub unter Actions den Workflow **release** mit dieser Version starten. Er ist der einzige Weg: Er führt `make check` aus, baut beide Architekturen, signiert sie (ohne Signatur lehnt `self-update` ein Release ab, siehe `docs/betrieb.md`) und legt das Release an; der Release-Text kommt aus dem Changelog-Abschnitt. Tags und Releases löst der Betreiber selbst aus. `make release VERSION=X.Y.Z` baut nur zur Probe nach `dist/`.
