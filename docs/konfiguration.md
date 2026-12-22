# Konfiguration

Alles liegt in `/etc/axiom/` (root, Rechte 0700 bzw. 0600, keine Symlinks):

| Datei | Inhalt |
|-------|--------|
| `config.toml` | Einstellungen und die Listen (Backup-Ziele, Compose-Projekte, URLs, Monitor) |
| `secrets.toml` | Geheimnisse; wird nie in Logs oder Meldungen gezeigt |
| `schedule.conf` | geänderte Zeitpläne (nur Abweichungen vom Standard) |
| `timeshift-excludes.list` | Ausschlussmuster für Timeshift; `axiom setup` legt sie mit Standardwerten an, falls sie fehlt, und überschreibt sie nie |

Zahlen sind TOML-Ganzzahlen, Ja/Nein-Werte sind TOML-Booleans, ein leerer Text zählt wie „nicht gesetzt“.

```sh
axiom setup            # legt fehlende Verzeichnisse und Dateien an
axiom config sync      # ergänzt neue Schlüssel; vorhandener Inhalt bleibt byte-genau
axiom check --config   # Syntax, Rechte, Typen, Wertebereiche (nennt nur Namen, nie Werte) und die Listen samt Pfaden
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
| `OFFSITE_TARGET` | nur `storage-node`: Konto und Server, von dem der Pi die Sicherung holt (`benutzer@server`) |

**Rollen:** `service-node` führt Dienste, Wartung, Monitor und Sicherung der Maschine aus (Nachtlauf, DynDNS, Borg-Prüfung …). `storage-node` hält die Zweitkopie und prüft die Platten (`storage-pull`, `storage-scrub`, `disk-check`). Die Rolle bestimmt, welche Pflichtschlüssel gelten, welche Jobs standardmäßig laufen, welche Timer es gibt und was `axiom check` und `axiom status` zeigen; sie ändert nie, wie ein Job arbeitet.

## DynDNS

Ein Eintrag je INWX-Host in `config.toml`; das Passwort steht unter demselben Namen in `secrets.toml`. Der erste Eintrag bestätigt die Folgeaktionen (Caddy, LiveKit). Der Name (a–z, 0–9, `-`) erscheint in Meldungen und Historie.

```toml
# config.toml
[[dyndns]]
name = "home"
user = "inwx-benutzer"
hostname = "home.example.org"
```

```toml
# secrets.toml (am Ende der Datei)
[dyndns]
home = "passwort"
```

## Optionale Einstellungen

Leer oder fehlend heißt Standard. Wertebereiche prüft `axiom check --config`.

| Gruppe | Schlüssel (Standard; Bereich) |
|--------|-------------------------------|
| Meldungen | `MATRIX_ROOM_VERSIONS` (Raum für die Meldungen der Versionsüberwachung; ohne Angabe der Info-Raum), `NTFY_URL` (volle Adresse eines ntfy-Themas auf einem Dienst außerhalb des Servers; ohne Angabe gibt es keine dritte Stufe) und `NTFY_TOKEN` (Geheimnis, optional): ein Alarm, den Matrix nicht annimmt, geht zusätzlich zur Mail dorthin (V-194, V-242); Infomeldungen nie. `HEARTBEAT_URL` (Adresse eines Totmannschalters, V-028; ohne Angabe aus): jeder Monitorlauf ruft sie auf, siehe [betrieb.md](betrieb.md#totmannschalter-einrichten-v-028) |
| Notfall | `RECOVERY_KIT_CHECKED` (Datum `JJJJ-MM-TT`, nur `service-node`): wann zuletzt geprüft wurde, dass alles für einen Totalverlust außerhalb des Servers liegt; ohne Angabe oder nach einem Jahr erinnert `axiom check` (V-240) |
| Speicher | `STORAGE_MOUNT` (`/mnt/backup`): Einhängepunkt der Datenplatte für `storage pull`, `storage scrub` und die Plattenprüfung des Monitors |
| Verbindung zum Server (Pi) | `OFFSITE_TARGET` (`benutzer@server`, auf dem Pi Pflicht), `OFFSITE_PORT` (22), `OFFSITE_KEY` (`/home/pi/.ssh/offsite-backup`); `PULL_LIMIT_HOURS` (20; 1–72): Gesamtzeit eines Abrufs, `PULL_IDLE_MINUTES` (15; 1–60): so lange darf rsync ohne Daten bleiben (V-119); `PULL_KEEP_DAILY` (7; 1–365), `PULL_KEEP_WEEKLY` (4; 0–104), `PULL_KEEP_MONTHLY` (6; 0–120): so viele Tage, Wochen und Monate Schnappschüsse bleiben; `PULL_KEEP_STALE` (3; 1–30): so viele veraltete |
| Zeitgrenzen Borg | `BACKUP_CREATE_LIMIT_HOURS` (6; 1–72), `BACKUP_PRUNE_LIMIT_HOURS` (2; 1–24), `BACKUP_COMPACT_LIMIT_HOURS` (6; 1–24): so lange darf `borg create`, das Aufräumen und `compact` höchstens laufen (V-119) | 
| Aufbewahrung | `BACKUP_KEEP_DAILY` (30; 1–365) und `BACKUP_KEEP_MONTHLY` (6; 0–120): Tage und Monate, für die je der letzte Sicherungsstand bleibt; die Notfall-Aufbewahrung ist nie länger | 
| Offsite | `OFFSITE_WAIT_SECONDS` (5400; bis 7000), `OFFSITE_MAX_AGE_SECONDS` (129600; 3600–604800), `OFFSITE_PULL_OVERDUE_SECONDS` (259200; 43200–604800), `OFFSITE_MAX_SESSION_SECONDS` (28800; 600–72000; ihr Erreichen ist eine Pause, kein Fehler) |
| Nachtlauf | `NIGHTLY_SKIP` (leer; Schritte, die der Nachtlauf auslässt, durch Komma getrennt: `timeshift`, `reboot`; Sicherung, Aktualisierung und Wiederherstellung lassen sich nicht abschalten; V-119), `NIGHTLY_LATEST_START` (05:00; Uhrzeit, ab der der Nachtlauf nicht mehr auf einen Wartungslauf wartet), `NIGHTLY_WARN_AT` (08:00; läuft ein davor gestarteter Lauf dann noch, meldet der Monitor es; ein hartes Ende gibt es nicht), `NIGHTLY_RUNTIME_WARN_FACTOR` (3; 2–10), `NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES` (120; 10–720); überschreitet ein Lauf die Grenze, aber `borg` liest noch (Lesezähler wächst), alarmiert der Monitor nicht, erst bei Stillstand von 30 Minuten oder nach 12 Stunden (V-165), `MISSED_RUN_HOURS` (26; 25–168), `NEXTCLOUD_APP_UPDATE_WEEKDAY` (6; 1 = Montag … 7, 0 = aus) |
| Monitor-Grenzen | `MONITOR_BACKUP_MAX_HOURS` (36; 6–720): höchstes Alter der Sicherung, `MONITOR_TLS_MIN_DAYS` (14; 1–60): Restlaufzeit der Zertifikate, `MONITOR_MEMORY_MIN_MB` (300; 50–8192): freier Speicher, `MONITOR_INODE_PERCENT` (90; 50–99): Inode-Belegung (V-119); ein Wert außerhalb gilt als nicht gesetzt |
| Monitor | `MONITOR_THRESHOLD` (2; 1–6), `MONITOR_REMIND_HOURS` (24; 0–168, 0 = aus; nur für Probleme, die Daten gefährden), `MONITOR_MAINT_GRACE_MINUTES` (15; 0–120; ein gestoppter AIO-Kern ohne Lauf alarmiert fest nach 15 Minuten), `LOAD_MINUTES` (30; 10–720): so lange muss die Last über der Grenze liegen, bevor sie alarmiert; `axiom monitor expect-load 3w --reason "Import"` erlaubt für diese Zeit die doppelte Grenze |
| Borg und AIO | `BORG_RESTORE_SAMPLE` (ja); `BORG_REPO` ist das Repository von AIO (V-122) |
| Timeshift | `TIMESHIFT_ENABLED` (leer: ja, wenn `/etc/timeshift/timeshift.json` existiert), `TIMESHIFT_SNAPSHOT_DIR` (`/mnt/data-backup/timeshift/snapshots`), `TIMESHIFT_MIN_FREE_GIB` (20), `TIMESHIFT_CREATE_LIMIT_MINUTES` (60; 5–360: so lange darf `timeshift --create` laufen), `TIMESHIFT_KEEP_DAILY` (3, mindestens 1), `TIMESHIFT_KEEP_WEEKLY` (0), `TIMESHIFT_RETRY_PAUSES` (`"60,300,900"`: Sekunden vor dem 2., 3., 4. Versuch von `timeshift --create`, höchstens sechs Werte von 1 bis 7200) |
| DynDNS und Dienste | `ADMIN_USER`, `CADDY_EXTRA_CONF`, `LIVEKIT_ENV_FILE`, `LIVEKIT_COMPOSE_FILE`, die Hosts in `[[dyndns]]` (siehe [DynDNS](#dyndns)) |
| Selbstupdate | `GITHUB_TOKEN` (Geheimnis), `SELF_UPDATE_BUILD_USER`, `SELF_UPDATE_REPO` |
| Takt | `TICK_SYSTEMD_SCOPE` (an; Jobs laufen in einem eigenen `systemd-run --scope`) |
| GitHub-Mirror (V-144) | `GITHUB_MIRROR_DIR` (`/mnt/data-raid/github-mirror`), `GITHUB_MIRROR_MOUNT` (`/mnt/data-raid`; muss ein Mount sein, sonst läuft nichts), `GITHUB_TOKEN_FILE` (`/etc/axiom/github-token`, `chmod 600`, Fine-grained Token mit Contents: Read und Metadata: Read) |

## Listen in `config.toml`

```toml
[backup]
targets = ["/opt/docker", "/home", "/etc"]       # absolute Pfade, keine Doppelten

[healthcheck]
urls = ["https://example.org/status"]            # prüft nach Updates und laufend der Monitor (V-273)

[[compose]]                                       # Reihenfolge = Startreihenfolge
file = "/opt/docker/caddy/compose.yml"

[[compose]]
file = "/opt/docker/nextcloud/compose.yml"

# Dienste (V-123 A, V-134, V-140): siehe den Abschnitt „Dienste“ unten. Mit
# Diensten entfallen `targets` und `[[compose]]`: sie ergeben sich aus ihnen.

[updates]
exclude = ["/opt/docker/example/compose.yml"]     # Compose-Projekte (verwaltet oder nicht), die das Container-Update auslässt
ignore_units = ["backup-old.timer"]               # fehlgeschlagene systemd-Units, die die Updates nicht aufhalten (V-199)

[monitor]
containers = ["caddy"]                            # weitere Schlüssel: services, ignore_container,
                                                  # log_containers, log_ignore, [[monitor.upstream]],
                                                  # [[monitor.http]]
```

Ein unbekannter Schlüssel, ein Doppelter oder eine leere Pflichtliste ist ein Fehler mit Pfad und Index. Die Prüfung der Container-Logs ist aus, bis `[monitor] log_containers` Container nennt; sie sieht die Fehlerzeilen der letzten 24 Stunden an (Warnungen nie): `FATAL`, `CRITICAL` und ein Fehler, der fünfmal vorkommt, werden sofort gemeldet, ein einzelner Fehler steht im Nachtbericht (V-288), `log_ignore` (reguläre Ausdrücke) nimmt Bekanntes aus. `axiom monitor log-sample 7d` zeigt vorher, was die Logs wirklich enthalten.

## Dienste (`services.toml`)

Ohne Dienste wird alles gemeinsam gestoppt und in einem Archiv gesichert (so bleibt ein alter Aufbau gültig, mit `[backup] targets` und `[[compose]]`). Mit Diensten gibt es **eine** Definition: sie steht in `/etc/axiom/services.toml` (oder, wer keine zweite Datei will, als `[[service]]` in `config.toml`) und enthält nur `[[service]]`-Tabellen.

```toml
[[service]]
name = "nextcloud"                                # 1-40 Zeichen: Buchstaben, Ziffern, . _ -
compose = "/opt/docker/nextcloud/compose.yml"     # fehlt bei Diensten ohne Compose-Projekt
paths = ["/opt/docker/nextcloud"]                 # was gesichert wird, solange der Dienst steht
needs = ["db"]                                    # braucht den Dienst db

[[service]]
name = "db"
compose = "/opt/docker/db/compose.yml"
paths = ["/opt/docker/db", "/var/lib/db"]

[[service]]
name = "etc"                                      # nur Pfade: wird nicht gestoppt, nur gesichert
paths = ["/etc/axiom"]
```

- **Sicherungsziele und Startreihenfolge folgen aus den Diensten.** `[backup] targets` und `[[compose]]` dürfen dann nicht mehr in `config.toml` stehen (bei `services.toml` ein Fehler mit dem Namen des Schlüssels). Gestartet wird so, dass ein Dienst nach denen kommt, die er braucht (`needs`: die Datenbank vor Nextcloud), gestoppt in umgekehrter Reihenfolge; sonst gilt die Reihenfolge der Datei.
- Dienste, die über `needs` zusammenhängen, werden gemeinsam gestoppt und nacheinander gesichert; jeder behält sein Archiv `<datum>_<zeit>-<host>-<name>` (UTC wie bei AIO). Ein Fehler bei einem Dienst stoppt die anderen nicht; er wird trotzdem wieder gestartet.
- Jede Compose-Datei und jeder Pfad gehört zu genau einem Dienst. Pfade, die zu keinem Dienst gehören, gehören in einen Dienst ohne `compose` (z. B. `rest`): so steht jedes Ziel in der Definition und die Vollständigkeitsprüfung (`backup:archives`) kennt es.
- Wer `[backup] targets` und `[[compose]]` selbst schreibt, behält deren Reihenfolge; `axiom check --config` prüft dann, dass beides zu den Diensten passt.

## Zeitplan

Standard aus dem Code; `schedule.conf` enthält nur Abweichungen. Eine Datei mit einem Fehler wird ganz ignoriert und es gelten alle Standards, denn ein Tippfehler darf die Sicherung nie stoppen.

| Job | Standard | Nachholfenster |
|-----|----------|----------------|
| `nightly` | 03:00 | 2 h |
| `recovery-check` | alle 10 Minuten (:03) | – |
| `dyndns` | alle 5 Minuten | – |
| `github-mirror` | stündlich (:17) | – |
| `borg-check` | sonntags 06:00 | 24 h |
| `tools-check` | am 1. von Jan, Apr, Jul, Okt 07:00 | beliebig |
| eigene Jobs ([unten](#eigene-jobs-job-und-optscripts)) | `time` der Tabelle | – |

```sh
axiom schedule                            # alle Jobs: Zeitplan, nächster Lauf, letzter Slot und Ergebnis
axiom schedule nightly                    # ein Job mit seinen nächsten fünf Läufen
axiom schedule nightly 02:30              # Zeitplan ändern
axiom schedule nightly default            # zurück zum Standard
axiom schedule nightly catchup 3h         # Nachholfenster (0, 2h, 1d, any, default)
axiom schedule pause borg-check --for 3d --reason "Import"   # ohne --for bis resume; Pause erscheint in schedule und status
axiom schedule resume borg-check
axiom schedule run previews               # eigener Job; jetzt starten, wie der Takt es täte
axiom schedule check                      # Datei prüfen und zeigen, was der Takt jetzt täte
```

`axiom schedule JOB off` schaltet einen Job ab; `nightly` und `recovery-check` brauchen dafür `--force`. `axiom schedule help` zeigt alles.

Ausdrücke: `03:00`, `sun 06:00`, `mon,thu 22:15`, `weekdays 07:30`, `day 1,15 07:00 jan,jul`, `day last 03:00`, `every 10m at :05`, `every 6h at :30`, `off`. Mehrere Zeiten werden mit `;` getrennt (`06:00; 18:00`). Das Nachholfenster sagt, wie spät ein verpasster Lauf noch nachgeholt wird (z. B. nach einem Neustart um 03:00).

## Eigene Jobs (`[[job]]` und `/opt/scripts`)

Eine Aufgabe ist eine Datei `/opt/scripts/NAME.sh` und eine Tabelle in `config.toml` (ganz unten, nach den anderen Tabellen oder dazwischen, nie vor den einfachen Schlüsseln):

```toml
[[job]]
name = "previews"          # Dateiname ohne .sh; a-z, 0-9, -
time = "every 5m"          # Ausdrücke wie oben; `axiom schedule` und schedule.conf ändern sie
timeout = "1h"             # z. B. 90s, 30m, 2h; höchstens 24h; Standard 1h
when_idle = true           # wartet, solange eine Wartung läuft oder unfertig ist
exclusive = false          # wie when_idle, und hält die Wartung draußen, solange das Skript läuft
alert_after = 3            # Fehlschläge in Folge bis zum Alarm; Standard 1
```

- AXIOM startet das Skript mit `bash` als root im Ordner `/opt/scripts`, mit `AXIOM_JOB=NAME`. Ordner und Datei müssen root gehören und dürfen für niemanden sonst schreibbar sein.
- Endet es mit **0**: gut. Mit **75**: „jetzt nicht“, der Takt versucht es jede Minute wieder, nichts zählt als Fehler. Mit allem anderen: Fehlschlag; nach `alert_after` in Folge ein Alarm (einmal), nach dem nächsten Erfolg eine Entwarnung. Die Ausgabe steht im Log.
- Pause, Nachholen, Monitor (`job:NAME`, `schedule:NAME`) und `axiom status` wie bei den festen Jobs. `axiom job list` zeigt, ob jedes Skript startbar ist; `sudo axiom job run NAME` startet es im Terminal.
- Eigene Meldungen: `axiom notify send info|both|alert "Betreff" "Text"` (`both` = Matrix und Mail). Geheimnisse werden geschwärzt, Steuerzeichen entfernt.

## Ein gemeinsames Borg-Repository (V-121)

`BORG_REPO` ist das Repository von AIO (`<Backup-Mount>/<Ordner>/borg`, z. B. `/mnt/data-backup/server-backup/borg`); AXIOM schreibt seine Archive dorthin. Es gibt kein zweites Repository mehr (V-122), `AIO_BORG_REPO` und `AIO_BORG_PASSPHRASE` sind entfallen.

- In der AIO-Oberfläche stehen auch die `<hostname>-*`-Archive: für eine Nextcloud-Wiederherstellung nur `*-nextcloud-aio` wählen.

## Upstream-Prüfung (`[[monitor.upstream]]`)

```toml
[[monitor.upstream]]
name = "immich"
repo = "immich-app/immich"          # GitHub, Release-Datei `releases/latest/download/ASSET`
asset = "docker-compose.yml"
compose = "/opt/docker/immich/compose.yml"
service = "database"                # dessen image: wird verglichen
```

Der Monitor holt die Datei einmal täglich (`curl`) und meldet eine abweichende `image:`-Zeile (neue Versionen der Software selbst meldet `versions.d`). Abruffehler schweigen, nach drei Wochen ohne Erfolg warnt `upstream:NAME:fetch`.

## Versionsüberwachung (`/etc/axiom/versions.d`)

Je Software eine TOML-Datei; `axiom config sync` legt Beispiele für Immich, Synapse, Element Web, LiveKit, PostgreSQL, Debian, Authelia, MAS und lk-jwt an, wenn sie fehlen, und überschreibt nie eine abweichende Datei (sie wird nur genannt). `axiom check --config` prüft die Dateien, `axiom versions` zeigt Name, laufende und neueste Version, Schema und Stand.

```toml
title = "Synapse"

[[component]]          # mehrere Teile: je ein [[component]] mit `name`
notify = "minor"       # major | minor | patch | any (Standard: major)
pattern = '...'        # optional: Regex, Gruppe 1 ist der Versionstext
notes = "https://github.com/element-hq/synapse/releases/tag/{latest}"
latest = { from = "atom", url = "https://github.com/element-hq/synapse/releases.atom" }
running = { from = "container", container = "synapse" }
```

Quellen der neuesten Version (`latest.from`): `github-release` (`repo`), `atom` (`url`), `registry` (`image`, Docker Hub; nur reine Zahlen-Tags, sonst `pattern`), `url` (`url` und `pattern`), `command` (`program`, `args`). Quellen der laufenden Version (`running.from`): `container` (`container`, optional `label`; sonst der Tag des Images), `log` (`container`; `pattern` mit Gruppe 1 = Version, die neueste passende Zeile der letzten 500 Logzeilen zählt), `os-release` (`VERSION_ID` aus `/etc/os-release`), `compose` (`file`, `service`), `command`. Vorabversionen (rc, beta, alpha, pre, dev …) zählen nie als neueste Version.

Die Befunde gehen in den Matrix-Raum `MATRIX_ROOM_VERSIONS` (optional; ohne Angabe in den Info-Raum), getrennt von den übrigen Meldungen des Monitors. Die neuesten Versionen werden einmal täglich geholt, die Befunde (`versions:NAME:update`) bei jedem Monitorlauf aus Cache und laufender Version neu abgeleitet; neue Befunde eines Laufs gehen in einer Meldung hinaus, jede Version einmal; danach stehen sie im Nachtbericht. Abruffehler schweigen, nach drei Wochen ohne Erfolg meldet `versions:NAME:fetch`. Eine neue neueste Version steht zusätzlich als Ereignis `version_found` im Verlauf.
