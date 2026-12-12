# Konfiguration

Alles liegt in `/etc/axiom/` (root, Rechte 0700 bzw. 0600, keine Symlinks):

| Datei | Inhalt |
|-------|--------|
| `config.toml` | Einstellungen und die Listen (Backup-Ziele, Compose-Projekte, URLs, Monitor) |
| `secrets.toml` | Geheimnisse; wird nie in Logs oder Meldungen gezeigt |
| `schedule.conf` | geänderte Zeitpläne (nur Abweichungen vom Standard) |
| `timeshift-excludes.list` | Ausschlussmuster für Timeshift |

Die Schlüsselnamen sind dieselben wie in der Bash-Version (`HOSTNAME`, `MATRIX_TOKEN` …). Zahlen sind TOML-Ganzzahlen, Ja/Nein-Werte sind TOML-Booleans, ein leerer Text zählt wie „nicht gesetzt“.

```sh
axiom setup            # legt fehlende Verzeichnisse und Dateien an
axiom config sync      # ergänzt neue Schlüssel; vorhandener Inhalt bleibt byte-genau
axiom config validate  # Syntax, Rechte, Typen, Wertebereiche (nennt nur Namen, nie Werte)
axiom lists validate   # Listen: Syntax und Existenz der Pfade
axiom config migrate   # einmalig: alte .conf/.list-Dateien der Bash-Version nach TOML
```

## Pflichteinstellungen

| Schlüssel | Bedeutung |
|-----------|-----------|
| `CONFIG_VERSION` | Formatversion, derzeit `1` |
| `HOSTNAME` | Name des Servers |
| `EMAIL_ADDRESS` | Absender und Empfänger der Mail-Rückfallebene |
| `MATRIX_URL`, `MATRIX_ROOM_INFO`, `MATRIX_ROOM_ALERT` | Matrix-Server und die zwei Räume (Info, Alarm) |
| `BORG_REPO` | Pfad des lokalen Borg-Repositorys |
| `BORG_PASSPHRASE` (Geheimnis) | Passphrase dieses Repositorys |
| `MATRIX_TOKEN` (Geheimnis) | Zugangstoken des Meldekontos |

## Optionale Einstellungen

Die Standardwerte und erlaubten Bereiche stehen in [behaviour/configuration.md](behaviour/configuration.md). Hier nur die Gruppen:

| Gruppe | Schlüssel |
|--------|-----------|
| Offsite | `OFFSITE_WAIT_SECONDS`, `OFFSITE_MAX_AGE_SECONDS`, `OFFSITE_PULL_OVERDUE_SECONDS`, `OFFSITE_MAX_SESSION_SECONDS` |
| Nachtlauf | `NIGHTLY_RUNTIME_WARN_FACTOR`, `NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES`, `MISSED_RUN_HOURS`, `NEXTCLOUD_APP_UPDATE_WEEKDAY` |
| Monitor | `MONITOR_THRESHOLD`, `MONITOR_REMIND_HOURS`, `MONITOR_MAINT_GRACE_MINUTES` |
| Borg und AIO | `AIO_BORG_REPO`, `AIO_BORG_PASSPHRASE` (Geheimnis), `BORG_RESTORE_SAMPLE` |
| Timeshift | `TIMESHIFT_ENABLED`, `TIMESHIFT_SNAPSHOT_DIR`, `TIMESHIFT_MIN_FREE_GIB`, `TIMESHIFT_KEEP_DAILY`, `TIMESHIFT_KEEP_WEEKLY` |
| DynDNS und Dienste | `ADMIN_USER`, `CADDY_EXTRA_CONF`, `LIVEKIT_ENV_FILE`, `LIVEKIT_COMPOSE_FILE`, die Zugänge `USER_*`, `HOSTNAME_*`, `PASSWORD_*` |
| Selbstupdate | `GITHUB_TOKEN` (Geheimnis), `SELF_UPDATE_BUILD_USER`, `SELF_UPDATE_REPO` |
| Takt | `TICK_SYSTEMD_SCOPE` (Standard: an; Jobs laufen in einem eigenen `systemd-run --scope`) |
| Anmeldeseite | `SIGNUPS_COMPOSE_FILE`, `SIGNUPS_NOTIFY_DIR` (standardmäßig aus) |

## Listen in `config.toml`

```toml
[backup]
targets = ["/opt/docker", "/home", "/etc"]       # absolute Pfade, keine Doppelten

[healthcheck]
urls = ["https://example.org/status"]

[[compose]]                                       # Reihenfolge = Startreihenfolge
file = "/opt/docker/caddy/compose.yml"

[[compose]]
file = "/opt/docker/nextcloud/compose.yml"
database = true                                  # Datenbank-Images werden vor dem Stoppen gezogen

[monitor]
containers = ["caddy"]                            # weitere Schlüssel: services, ignore_container,
                                                  # log_containers, log_ignore, [[monitor.http]]
```

Ein unbekannter Schlüssel, ein Doppelter oder eine leere Pflichtliste ist ein Fehler mit Pfad und Index. Die Prüfung der Log-Dateien der Container ist aus, bis `[monitor] log_containers` Container nennt; `axiom monitor log-sample` zeigt vorher, was die Logs wirklich enthalten.

## Zeitplan

Standard aus dem Code; `schedule.conf` enthält nur Abweichungen. Eine Datei mit einem Fehler wird ganz ignoriert und es gelten alle Standards, denn ein Tippfehler darf die Sicherung nie stoppen.

| Job | Standard | Nachholfenster |
|-----|----------|----------------|
| `nightly` | 03:00 | 2 h |
| `recovery-check` | alle 10 Minuten (:03) | – |
| `dyndns` | alle 5 Minuten | – |
| `previews` | alle 5 Minuten | – |
| `borg-check` | sonntags 06:00 | 24 h |
| `tools-check` | am 1. von Jan, Apr, Jul, Okt 07:00 | beliebig |
| `signups`, `signups-rebuild` | aus | – |

```sh
axiom schedule                            # alle Jobs: Zeitplan, nächster Lauf, letzter Slot und Ergebnis
axiom schedule nightly                    # ein Job mit seinen nächsten fünf Läufen
axiom schedule nightly 02:30              # Zeitplan ändern
axiom schedule nightly default            # zurück zum Standard
axiom schedule nightly catchup 3h         # Nachholfenster (0, 2h, 1d, any, default)
axiom schedule pause borg-check 3d        # anhalten (Standard 1h, höchstens 7d)
axiom schedule resume borg-check
axiom schedule run previews               # jetzt starten, wie der Takt es täte
axiom schedule check                      # Datei prüfen und zeigen, was der Takt jetzt täte
```

`axiom schedule JOB off` schaltet einen Job ab; `nightly` und `recovery-check` brauchen dafür `--force`. `axiom schedule help` zeigt alles.

Ausdrücke: `03:00`, `sun 06:00`, `mon,thu 22:15`, `weekdays 07:30`, `day 1,15 07:00 jan,jul`, `day last 03:00`, `every 10m at :05`, `every 6h at :30`, `off`. Mehrere Zeiten werden mit `;` getrennt (`06:00; 18:00`). Das Nachholfenster sagt, wie spät ein verpasster Lauf noch nachgeholt wird (z. B. nach einem Neustart um 03:00).
