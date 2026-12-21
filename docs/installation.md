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

Kommt man von der Bash-Version, übernimmt `axiom config migrate` die alten `.conf`- und `.list`-Dateien einmalig (alles oder nichts, die alten Dateien wandern nach `pre-toml/`), und `axiom history import` das alte JSONL-Archiv (wiederholbar).

```sh
axiom config validate        # Syntax, Rechte, Werte
axiom lists validate         # Backup-Ziele, Compose-Dateien, URLs
axiom check                  # ist alles an seinem Platz? (ändert nichts)
axiom nightly --dry-run      # was würde der Nachtlauf tun?

axiom setup --role service-node --enable-timers  # Rolle wählen (am Terminal fragt setup), startet die Timer
axiom status
```

Takt und Monitor sind zwei systemd-Timer (jede Minute bzw. alle 10 Minuten). Alles Weitere, auch der Nachtlauf, hängt am Takt. Alte Cron-Zeilen der Bash-Version dürfen nicht nebenher laufen; `axiom check` meldet sie.

## Raspberry Pi

Gleiche Datei, Architektur `aarch64`, gleiche Bedienung wie auf dem Server (V-078): `axiom setup`, `config.toml` mit `ROLES = ["storage-node"]`, `secrets.toml` mit dem Matrix-Token (Meldeweg wie am Server, die alte `/etc/offsite-backup.env` entfällt), `axiom setup --enable-timers`. Der Takt startet `storage-pull` (alle 15 Minuten, V-219), `storage-scrub` (am 1. um 06:00), `storage-apt` (06:00, apt-Updates ohne Neustart; `unattended-upgrades` danach abschalten: `sudo systemctl disable --now apt-daily-upgrade.timer`) und `disk-check` (stündlich um :07); den Start nach dem Neustart übernimmt `disk-check --boot` im Takt. Der Pi hat nur den Takt-Timer (kein Monitor, kein Nachtlauf). Er ist nur über Tor erreichbar (SSH-Alias `tor-pi`), startet nie von selbst neu und braucht keine offenen Ports.

## Aktualisieren

```sh
axiom self-update --check      # gibt es etwas Neueres?
sudo axiom self-update         # holt das Release, prüft SHA-256, Selbsttest, atomarer Tausch
axiom self-update --rollback   # zurück zur vorigen Datei (axiom.prev)
```

`self-update` läuft nur von Hand, hält die Wartungssperre und verweigert den Dienst, solange ein Nachtlauf aktiv ist. Das alte Programm bleibt als `axiom.prev` liegen. Als Anmeldung nimmt es `GITHUB_TOKEN` aus `secrets.toml` oder, wenn dort nichts steht, den Token von `gh auth token`. Bevor etwas ersetzt wird, müssen drei Dinge stimmen: die Prüfsumme des Releases, `--version` nennt die Version des Releases und `config validate` besteht mit der vorhandenen Konfiguration.

Ersatzweg ohne Release: `axiom self-update --build` baut aus dem Quelltext (`SELF_UPDATE_REPO` und `SELF_UPDATE_BUILD_USER` in der Konfiguration, Rust unter einem normalen Benutzer).

## Ein Release veröffentlichen (Laptop)

```sh
# Version in Cargo.toml und CHANGELOG.md erhöhen, committen, dann:
make release VERSION=0.1.4              # baut dist/ für beide Ziele
make release VERSION=0.1.4 PUBLISH=1    # ... und erstellt das GitHub-Release
```

`scripts/release.sh` bricht ab, wenn der Arbeitsbaum nicht sauber ist, die Version in `Cargo.toml` nicht passt oder der Changelog keinen Abschnitt für diese Version hat; der Release-Text kommt aus diesem Abschnitt. Vor dem Bauen läuft `make check`. Tags und Releases setzt der Betreiber selbst.

## Zurück zur Bash-Version

Die Bash-Version bleibt im Repo `axiom-bash` (Tag und Historie). Der Rückweg: Timer deaktivieren, die alten Cron-Zeilen wieder einschalten, `/usr/local/bin/axiom` auf den Bash-Einstieg zurücklegen. Den Zustand vorher sichern; das Format der Zustandsdateien ist ein anderes.
