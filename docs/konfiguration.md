# Konfiguration

Alles liegt in `/etc/axiom/` (root, Rechte 0700 bzw. 0600, keine Symlinks):

| Datei | Inhalt |
|-------|--------|
| `config.toml` | Einstellungen und die Listen (Backup-Ziele, Compose-Projekte, URLs, Monitor) |
| `secrets.toml` | Geheimnisse; wird nie in Logs oder Meldungen gezeigt |
| `schedule.conf` | geänderte Zeitpläne (nur Abweichungen vom Standard) |
| `timeshift-excludes.list` | Ausschlussmuster für Timeshift; `axiom setup` legt sie mit Standardwerten an, falls sie fehlt, und überschreibt sie nie |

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
| `ROLES` | Rollen der Maschine (V-078), Liste: `["service-node"]`, `["storage-node"]` oder beide. Pflicht ohne Standard; `config sync` legt `ROLES = []` an, bis du die Rolle einträgst (oder `axiom setup --role …`); je Rolle werden nur die passenden Einstellungen angelegt (V-081) |
| `HOSTNAME` | Name der Maschine |
| `MATRIX_URL`, `MATRIX_ROOM_INFO`, `MATRIX_ROOM_ALERT` | Matrix-Server und die zwei Räume (Info, Alarm); auf dem Pi dürfen beide derselbe Raum sein |
| `MATRIX_TOKEN` (Geheimnis) | Zugangstoken des Meldekontos |
| `EMAIL_ADDRESS` | nur `service-node`: Absender und Empfänger der Mail-Rückfallebene (ohne sie gibt es keine Mail) |
| `BORG_REPO`, `BORG_PASSPHRASE` (Geheimnis) | nur `service-node`: lokales Borg-Repository und seine Passphrase |

**Rollen:** `service-node` führt Dienste, Wartung, Monitor und Sicherung der Maschine aus (Nachtlauf, DynDNS, Borg-Prüfung …). `storage-node` hält die Zweitkopie und prüft die Platten (`storage-pull`, `storage-scrub`, `disk-check`). Die Rolle bestimmt, welche Pflichtschlüssel gelten, welche Jobs standardmäßig laufen, welche Timer es gibt und was `axiom check` und `axiom status` zeigen; sie ändert nie, wie ein Job arbeitet.

## Optionale Einstellungen

Leer oder fehlend heißt Standard. Wertebereiche prüft `axiom config validate`.

| Gruppe | Schlüssel (Standard; Bereich) |
|--------|-------------------------------|
| Speicher | `STORAGE_MOUNT` (`/mnt/backup`): Einhängepunkt der Datenplatte für `storage pull`, `storage scrub` und `disk-check` |
| Offsite | `OFFSITE_WAIT_SECONDS` (5400; bis 7000), `OFFSITE_MAX_AGE_SECONDS` (129600; 3600–604800), `OFFSITE_PULL_OVERDUE_SECONDS` (259200; 43200–604800), `OFFSITE_MAX_SESSION_SECONDS` (28800; 600–72000) |
| Nachtlauf | `NIGHTLY_LATEST_START` (05:00; Uhrzeit, ab der der Nachtlauf nicht mehr auf einen Wartungslauf wartet), `NIGHTLY_WARN_AT` (08:00; läuft ein davor gestarteter Lauf dann noch, meldet der Monitor es; ein hartes Ende gibt es nicht), `NIGHTLY_RUNTIME_WARN_FACTOR` (2; 2–10), `NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES` (60; 10–720), `MISSED_RUN_HOURS` (26; 25–168), `NEXTCLOUD_APP_UPDATE_WEEKDAY` (6; 1 = Montag … 7, 0 = aus) |
| Monitor | `MONITOR_THRESHOLD` (2; 1–6), `MONITOR_REMIND_HOURS` (24; 0–168, 0 = aus), `MONITOR_MAINT_GRACE_MINUTES` (15; 0–120), `LOAD_MINUTES` (30; 10–720): so lange muss die Last über der Grenze liegen, bevor sie alarmiert; `axiom monitor expect-load 3w --reason "Import"` erlaubt für diese Zeit die doppelte Grenze |
| Borg und AIO | `AIO_BORG_REPO` (`/mnt/data-backup/nextcloud-aio/borg`), `AIO_BORG_PASSPHRASE` (Geheimnis; leer: die Borg-Passphrase), `BORG_RESTORE_SAMPLE` (ja) |
| Timeshift | `TIMESHIFT_ENABLED` (leer: ja, wenn `/etc/timeshift/timeshift.json` existiert), `TIMESHIFT_SNAPSHOT_DIR` (`/mnt/data-backup/timeshift/snapshots`), `TIMESHIFT_MIN_FREE_GIB` (20), `TIMESHIFT_KEEP_DAILY` (3, mindestens 1), `TIMESHIFT_KEEP_WEEKLY` (0) |
| DynDNS und Dienste | `ADMIN_USER`, `CADDY_EXTRA_CONF`, `LIVEKIT_ENV_FILE`, `LIVEKIT_COMPOSE_FILE`, die Zugänge `USER_*`, `HOSTNAME_*`, `PASSWORD_*` (Geheimnis) |
| Selbstupdate | `GITHUB_TOKEN` (Geheimnis), `SELF_UPDATE_BUILD_USER`, `SELF_UPDATE_REPO` |
| Takt | `TICK_SYSTEMD_SCOPE` (an; Jobs laufen in einem eigenen `systemd-run --scope`) |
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

[updates]
exclude = ["/opt/docker/example/compose.yml"]     # verwaltete Projekte, die das Container-Update auslässt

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
axiom schedule pause borg-check --for 3d --reason "Import"   # ohne --for bis resume; Pause erscheint in schedule und status
axiom schedule resume borg-check
axiom schedule run previews               # jetzt starten, wie der Takt es täte
axiom schedule check                      # Datei prüfen und zeigen, was der Takt jetzt täte
```

`axiom schedule JOB off` schaltet einen Job ab; `nightly` und `recovery-check` brauchen dafür `--force`. `axiom schedule help` zeigt alles.

Ausdrücke: `03:00`, `sun 06:00`, `mon,thu 22:15`, `weekdays 07:30`, `day 1,15 07:00 jan,jul`, `day last 03:00`, `every 10m at :05`, `every 6h at :30`, `off`. Mehrere Zeiten werden mit `;` getrennt (`06:00; 18:00`). Das Nachholfenster sagt, wie spät ein verpasster Lauf noch nachgeholt wird (z. B. nach einem Neustart um 03:00).

## Ein gemeinsames Borg-Repository (V-121)

Zeigt `BORG_REPO` auf das AIO-Repository (`/mnt/data-backup/nextcloud-aio/borg`), schreibt AXIOM seine Archive dorthin und `manual-borg` wird weder geprüft noch zum Pi übertragen (lokal bleibt es liegen).

- Zuerst den Pi aktualisieren, dann den Server umstellen und sofort `axiom backup run` ausführen.
- In der AIO-Oberfläche stehen auch die `<hostname>-*`-Archive: für eine Nextcloud-Wiederherstellung nur `*-nextcloud-aio` wählen.

## Upstream-Prüfung (`[[monitor.upstream]]`)

```toml
[[monitor.upstream]]
name = "immich"
repo = "immich-app/immich"          # GitHub, Release-Datei `releases/latest/download/ASSET`
asset = "docker-compose.yml"
compose = "/opt/docker/immich/compose.yml"
service = "database"                # dessen image: wird verglichen
container = "immich"                # dessen Tag liefert den laufenden Major
```

Der Monitor holt die Datei einmal täglich (`curl`) und meldet eine abweichende `image:`-Zeile und einen neuen Major. Abruffehler schweigen, nach drei Wochen ohne Erfolg warnt `upstream:NAME:fetch`.
