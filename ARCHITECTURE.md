# Architektur

Ein Cargo-Projekt: Bibliothek (`src/lib.rs`) plus dünne CLI (`src/main.rs`), kein Workspace. Das Verhalten legen die Tests fest, die Entscheidungen stehen in `DECISIONS.md`.

## Überblick

```
 main.rs ──► cli ──► Befehl (ops/<Gruppe>) ──► Fachmodul (backup, updates, monitor, …)
                                                   │
             ┌────────────────┬──────────────┬─────┴──────┬───────────┐
           Runner          Notify/Http      history       lock/state   paths/config
     (Fremdprogramme)   (Matrix, Mail)     (SQLite)   (flock, Marker)  (Wurzel, TOML)
```

Jedes Fachmodul bekommt seine Außenwelt (Programme, HTTP, Uhr, Schlaf, Dateiwurzel) von außen. Tests tauschen sie gegen Attrappen und aufgezeichnete Ausgaben aus; produktiv sind es `SystemRunner`, `UreqHttp` und `Paths::system()`.

## Module

| Modul | Aufgabe |
|-------|---------|
| `error` | Ein Fehlertyp mit Exit-Status (1 Fehlschlag, 2 Aufruf, 3 Konfiguration) |
| `paths` | Alle Pfade (`/etc/axiom`, `/var/lib/axiom`, `/var/log/axiom`, `/run/axiom`) relativ zu einer austauschbaren Wurzel; ersetzt `AXIOM_TEST_ROOT` |
| `fsutil` | Atomares Schreiben, private Verzeichnisse, Rechteprüfung (kein Symlink, 0600/0700, Besitzer root) |
| `redact` | Geheimwerte (ab 6 Zeichen) aus jedem Text entfernen; wird von Log und Meldungen genutzt |
| `config` | `config.toml` und `secrets.toml`, Schema in Code, Typprüfung, alle Fehler gesammelt (nur Namen, nie Werte) |
| `exec` | Fremdprogramme hinter `Runner` (`SystemRunner` echt, `FakeRunner` für Tests): Zeitlimit mit Prozessgruppe, SIGTERM dann SIGKILL, `LC_ALL=C`, Wiederholung (`retry`) |
| `log` | Logzeilen im dokumentierten Format, Schwärzung, stderr-Regeln, Lauf-ID |
| `lock` | `flock`-Sperren (Wartung, Repository mit Reihenfolgeregel, Jobs); Sperrdateien bleiben bestehen |
| `state` | Laufmarker `active-run` (TOML): wird nie überschrieben, nur der Besitzer ändert oder löscht ihn; `begin` verlangt den Beweis `MaintenanceLock` |
| `history` | SQLite (WAL, `busy_timeout`), Ereignisse als Zeile mit JSON; Schreiben ist Beiwerk und warnt höchstens einmal; Schnappschuss per `VACUUM INTO` |
| `kv` | Die `key=value`-Zustandsdateien: ein Leser (nur normale Dateien) und ein strenger für Dateien, die als Beleg dienen |
| `notify` | Matrix direkt per HTTP (`Http`-Schnittstelle, `UreqHttp` echt), dann E-Mail (`mail`), dann Datei in `undelivered/`; ein Alarm, den Matrix nicht annimmt, geht zusätzlich an ntfy (`NTFY_URL`); ein Alarm trägt seinen Grund (`Why`, V-235), der Dämpfung und Weg bestimmt; Sammeln für die Nachtmeldung über zwei Senken (Info in die Fakten, Alarme in `nightly::alerts`, V-234) |
| `sent` | Verlauf der zugestellten Meldungen (Ereignis `msg`: Stufe, Betreff, Kanal) und die Auswertung `axiom notify history` (V-232) |
| `schedule` | Zeitplan-Ausdrücke, Slots (Sommerzeit-fest), Nachholfenster, `decide` (reine Funktion je Job) |
| `cli` | Argumente, Hilfe, Version, `check --config`, `health`, `history show`, `monitor`; `Clock` (Zeit und Zone als Parameter); `cli::ops` baut die echten Dienste (Log, Meldungen, Prozessaufruf); die Befehle liegen in `cli/ops/` je Gruppe (monitoring, backup, updates, system, nightly, offsite, tools, install) |
| `registry` | Verzeichnis aller Zustands-, Lauf- und Logdateien und Sperren mit Besitzer; ein Test findet Dateinamen im Quelltext, die dort fehlen; `check` meldet unbekannte Dateien |
| `health` | Gesundheitsprüfung: SMART, RAID, Kernel-Log in einem Zustandsmodell (`health-state.tsv`), Alarm nur bei neu oder verschärft; Anzeige |
| `monitor` | Überwachung: `checks` (alle Prüfungen, Ergebnisse je Schlüssel `<Bereich>:<Ding>`, parallel, nur lesend), `state` (Zähler, Schwelle, Erinnerung, Entwarnung, Zustellung, `status`/`hold`/`release`), `run` (Ruhezeiten, Sperre, Lauf, Trockenlauf), `list` (`[monitor]` aus `config.toml`), `settings`; die AIO-Abfrage kommt als `AioState` von außen (ein Aufruf, der erst bei Bedarf läuft) |
| `history` (Auswertung) | `history show` (Anzeige wie Bash, Felder in Schreibreihenfolge), Laufzeitgrenze für den Monitor, Speicherprognose mit Meldung |
| `aio` | Nextcloud AIO: Zustandsabfrage nur lesend (`inspect`, jede unklare Antwort heißt „nicht sicher“), Einordnung (`classify`, reine Funktion), Warten auf Leerlauf (`Wait::until_idle`, Schlaf und Uhr austauschbar); die Abfrage läuft über `Runner`. Der Monitor fragt sie träge (erst wenn Halt, Bootfrist und Laufmarker nicht schon schweigen) |
| `record` | Vorfall- und Beweisdateien (`incident-*.txt`, `evidence/`, Schwärzung vor dem Kürzen, die zehn neuesten je Art) und die Fakten des Nachtlaufs (`Facts`, geprüfte Datei `AXIOM_NIGHTLY_FACTS`) |
| `job` | `Env`: alles, was ein ändernder Auftrag von außen braucht (Pfade, `Runner`, Logger, `Notify`, Historie, Fakten, Uhr) |
| `storage` | Prüfung von Einhängepunkt, freiem Platz und Inodes (`mountpoint`, `df`) mit den Texten von Bash |
| `timeshift` | Nächtlicher Snapshot (Plattenprüfung, `timeshift --create`, Prüfung auf der Platte, eigene Aufbewahrung der `axiom nightly`-Snapshots), `status`, `setup` (Konfiguration ableiten, Kopie, `--dry-run`, `--restore`) |
| `lists` | Die Listen als Tabellen in `config.toml` (`[backup] targets`, `[healthcheck] urls`, `[[compose]]`): Syntaxprüfung, Existenzprüfung, Meldungen wie Bash, `lists::validate` |
| `backup` | Lokales Borg-Backup: Plattenprüfung mit Freiräumen (97 %), Dienstplan (`backup-services`), Stopp, `borg create`, Wiederherstellung mit Prüfung und Wartezeit, Frischemarker, Pflege; `Backup::run` stellt auf jedem Weg die Dienste wieder her und meldet, ob der Laufmarker „sicher" ist |
| `aio::control` | AIO steuern: Stopp und Start (`STOP_CONTAINERS`/`START_CONTAINERS` über `/daily-backup.sh` im Mastercontainer), Tagesbackup als ein Aufruf mit Backup und Updates (V-181), höchstens drei Versuche, Selbst-Update des Mastercontainers (warten oder zweiter Aufruf), Prüfung des Ergebnisses (Skriptausgabe, Borg-Container, Borg-Log, Wiederkehr in den Leerlauf), Frischemarker `last-successful-aio-backup`; verlangt `Held` (Wartungssperre plus exklusives `aio-borg`) |
| `services` | Verwaltete Compose-Dienste: Plan erfassen, in umgekehrter Reihenfolge stoppen, wiederherstellen (Wiederholung, Wartezeit, Alarm), Ruhezustand prüfen; gemeinsam für `backup` und `updates` |
| `previews` | `previews run`, `previews status`: Nextcloud-Vorschaubilder (`occ preview:pre-generate`); wartet bei laufender oder unfertiger Wartung, laufendem Nachtlauf, belegter Wartungssperre, fehlendem Docker oder AIO nicht bereit und bittet dann den Takt (`defer`) um Wiederholung; Fehlerzähler mit Alarm beim dritten Fehlschlag in Folge und Entwarnung |
| `defer` | Zurückstellung für den Takt: Datei `defer-<Job>` im Laufverzeichnis (`mark`, `clear`) |
| `dyndns` | `dyndns update [--force]`, `dyndns status`: Schnellprüfung (FRITZ!Box-UPnP und lokale IPv6) mit Datei `dyndns-quick`, Vollauf (Adressdienste, INWX je Host, Zähler je Problem in `dyndns-state`, Alarm beim dritten Fehlschlag in Folge, Entwarnung); `dyndns::addr` (Adressprüfung), `dyndns::actions` (Caddy-`remote_ip`-Datei und LiveKit-Knotenadresse, mit Wiederherstellung); die abhängigen Aktionen warten bei laufender Wartung oder AIO `busy`/`restore` |
| `reboot` | Geplanter Neustart: `reboot evaluate` (needrestart-Gründe; Blocker: unfertiger Lauf, nicht wiederhergestellte Dienste, kein Docker, AIO gestoppt oder in Wartung), `reboot run [--test]` (AIO und Dienste stoppen, Ruhezustand prüfen, Marker `planned-reboot`, `systemctl reboot`; bei Fehlschlag alles wiederherstellen); Dienste bleiben absichtlich gestoppt, die Boot-Recovery startet sie |
| `updates` | `updates pull|run|simulate|rollback`, `aio backup`: apt-Plan (`apt`: Simulation, Richtlinie, needrestart; alles oder nichts; Entfernen nur für Pakete, die derselbe Plan ersetzt, V-089), Zustandsprüfung (`gate`), Docker-Transaktion mit AIO und Compose gestoppt (`aio`), Container-Updates in zwei Stufen (`containers`: Pull vor dem Backup, Neustart mit Prüfung und Image-Rückfall danach), Rollback-Tags (`rollback`), Schlussstufen (`stages`: CrowdSec, Image-Pflege, Endpunkte, WordPress), Ablauf (`run`); jeder Ausgang stellt Dienste und AIO wieder her |
| `nightly` | `nightly`, `notify nightly-sample`: Nachtlauf (Sperre `nightly`, Fakten-Datei, Schritte in dieser Reihenfolge: `recovery` (nur bei Marker), `pull`, `backup`, `aio-backup` (eigener Schritt, V-151; `updates run` nutzt dessen heutiges Ergebnis und wiederholt es im Nachtlauf nicht), `timeshift`, `updates` (mit den Nextcloud-Apps am Schluss, V-213), `reboot`; als Kindprozesse `axiom <Befehl>` mit `AXIOM_NIGHTLY_STEP=1`; läuft eine Vollprüfung, werden die Schritte, die das Repository brauchen, still verschoben (V-150), Zusammenfassung, Meldung, `last-nightly`); `nightly::layout` (Nachtmeldung aus Fakten, Text und HTML), `nightly::state` (`last-nightly`, `settle_reboot_pending`), `nightly::measure` (Ereignisse `mnt`); Schritte hinter dem Trait `Steps` austauschbar |
| `tick` | `tick [--dry-run]`, `schedule …`: Zeitplan (`tick::conf`: Jobs, Ausdrücke, Aufholfrist), Zustand je Job (`tick::state`, Datei `schedule-state`), Entscheidung (`schedule::decide`, rein), Jobstart über `Spawner` (`setsid -f env … axiom …`, Jobsperre per `dup` an das Kind vererbt), Zurückstellung (`defer`), Heilung des Monitors; `tick::command` für die Bedienung (`check`, `pause`, `resume`, `run`, `reset`, `show`, `set`, `catchup`) |
| `recovery` | `boot recover`: Boot-Klassifizierung (`recovery::boot`: erster Start, gleicher Boot, geplanter oder ungeplanter Neustart, Marker-Prüfung), Versuchsbudget (3 je Boot, ein Alarm), Docker und Mounts abwarten, Dienstplan wiederherstellen, AIO sicherstellen, Prüfung (12×60 s), Boot festhalten, geplanten Neustart bestätigen (`last-nightly` setzen); `recovery::status` für `axiom status` (nur lesend) |
| `setup` | `setup`, `config sync`, `check`: private Verzeichnisse, fehlende Schlüssel nach dem Schema ergänzen (vorhandenes bleibt), systemd-Units, Vorabprüfung |
| `units` | Die vier systemd-Units (Takt und Monitor, je Service und Timer); `setup` schreibt sie, `setup --enable-timers` startet die Timer |
| `logrotate` | Rotation von `axiom.log` und `cron.log` (2 MiB, 30 gzip-Stände, 30 Tage), vor jedem Befehl |
| `diagnose` | `diagnose [--print]`: geschwärzter Export (erst schwärzen, dann kürzen) |
| `stateformat` | Formatnummer des Zustandsverzeichnisses; ein neuerer Stand wird verweigert (V-030) |
| `upgrade_notes` | `versions notes [Bereich]`: die Listen aus `docs/major-upgrades.md`, eingebettet |
| `timefmt` | Epoch-Sekunden in einer Zeitzone formatieren |
| `apps` | `apps update [--now]`: wöchentliche Nextcloud-App-Updates am festgelegten Wochentag, danach täglich bis zum Erfolg (`apps-last-success`); `updates run` ruft es am Ende auf |
| `borgcheck` | `backup check [--full\|--quick]`: Prüfung des Borg-Repositorys, danach Restore-Stichprobe |
| `progress` | Beobachtung langer Borg-/AIO-Aufrufe (V-171): Zustand aus `/proc`, Stillstandsalarm nach 30 Minuten, Zeile in `status` |
| `offsite` | Server-Seite der Zweitkopie: `offsite serve` (erzwungener SSH-Befehl des Pull-Benutzers, gibt `rrsync` die echte Ein- und Ausgabe; nimmt mit `axiom-result …` das Ergebnis des Pi entgegen, `last-pi-result`) und `offsite check` |
| `nightly::report` | Der Nachtbericht wartet auf die Offsite-Kopie (V-189): Zustand `night-report`, betreut vom Monitor, vom Ergebnis des Pi und vom nächsten Nachtlauf |
| `ui`, `egg` | Terminal-Ausgabe (V-079): Marken, Farben, Laufuhr und Live-Zeile nur auf einem farbfähigen Terminal, sonst zeilenorientiert; `egg` hält die stillen Easter Eggs (nie in Logs, Meldungen, JSON) |
| `roles` | Rollen `service-node` und `storage-node` (V-078): Pflichtschlüssel, Standard-Jobs, Timer, `check`, `status` |
| `pi` | Die Jobs des storage-node als Unterbefehle (`storage pull`, `storage scrub`, `disk-check --boot`); gleiche Konfiguration und gleicher Meldeweg wie überall; `pi::message` gestaltet die Meldungen, `pi::pull` zählt Fehlschläge in `/var/lib/offsite-pull/failures` (V-188) |
| `selfupdate` | `self-update`: Release holen, SHA-256 und Selbsttest prüfen, Datei per Hardlink und `rename` tauschen, `axiom.prev` als Rückfall |
| `signals` | HUP, INT, TERM werden nur vermerkt; der Prozess-Läufer stoppt das laufende Programm und liefert Exit 128 + Signal |
| `signups` | Anmeldeseite: Meldungen aus der Warteschlange, wöchentlicher Neubau (standardmäßig aus) |
| `tools` | `versions tools [check]`: Versionen der Kernwerkzeuge, SMART-Daemon |
| `dryrun` | Pläne für `--dry-run`: sammelt Tatsachen, bewertet sie, ändert nichts |
| `stateview` | `status --state [--json]`: alle Zustandsdateien lesbar anzeigen |
| `smartctl`, `dockerps`, `failedunits` | Parser für `smartctl -j`, `docker ps --format json`, `systemctl --failed`; unbekanntes Format ist ein Fehler, nie stilles „gesund“ |
| `plain`, `banner` | einfache Zahlenprüfung; die Krabbe bei `--version` auf einem Terminal |

Schnittstellen zur Außenwelt (`Runner`, `Http`, `Notify`, Uhr im `Logger`, Schlaf in `Notifier`) sind austauschbar; Tests spielen aufgezeichnete Ausgaben ein (`RoutedRunner` antwortet je Kommandozeile, `RecordingNotify` merkt sich Meldungen).

## Dienste und Sicherung als ein Entwurf (V-123, V-134, V-140, V-143)

Vier Vorschläge sind ein Ablauf, kein Satz unabhängiger Funktionen:

1. **Definition (V-134, V-140).** `services.toml` ist die einzige Quelle: je Dienst Name, optional Compose-Projekt, Pfade, `needs`. `lists::read_config` leitet daraus die Sicherungsziele und die Startreihenfolge der Compose-Dateien ab; alle anderen Teile lesen nur diese abgeleiteten Listen (`lists::entries`, `lists::service_defs_of`), niemand kennt eine zweite Definition.
2. **Ablauf (V-123).** `backup::Lists::groups` bildet aus `needs` Gruppen. Je Gruppe: stoppen, je Dienst ein Archiv sichern, starten. Ein Fehler eines Dienstes bricht die anderen nicht ab, er wird wieder gestartet.
3. **Zustand (V-143).** Der Plan (`backup-services`) hält je Compose-Datei fest, wie weit sie ist (`found` … `started`), jeweils vor und nach der Aktion; er ist die einzige Wahrheit darüber, was nach einem Absturz wieder zu starten ist (Boot-Recovery). Er nutzt dieselben Namen wie die Definition.
4. **Prüfung (V-140, V-141).** Aus der Definition folgen die erwarteten Archive; nach dem Lauf hält das Manifest `last-backup-archives` fest, was gesichert wurde, ein fehlendes oder leeres Archiv ist ein Vorfall, der Monitor prüft `backup:archives`. Die Aufbewahrung gilt je Sicherungsstand (alle Archive eines Laufs bleiben oder gehen gemeinsam).

Bewusst nicht: eine Prüfung je Pfad (`borg list` über große Archive ist teuer; ein Pfad ohne Dateien zeigt sich als leeres Archiv). Variante B von V-123 (ein Archiv über Snapshots) bleibt `later`, die Zuordnung der Definition würde sie tragen.

## Fluss eines verändernden Laufs

1. `Locks::maintenance()` (belegt: Lauf überspringen), 2. `RunState::begin` (alter Marker: Abbruch), 3. Phasen mit `set_phase`, Werkzeuge über `Runner`, Ereignisse in `History`, Meldungen über `Notifier`, 4. `finish` nach geprüften Nachbedingungen, sonst `conclude` beim Beenden.

## Prüfung mit echten Programmen (V-274)

`make check` ersetzt jedes Programm durch Antworten. Das Zusammenspiel mit Docker, Compose, Borg, rsync und echten Mounts prüft `scripts/real-tests.sh` im GitHub-Workflow „real tests“: montags und von Hand (Actions → real tests → Run workflow), nur auf dem Wegwerf-Runner. Nextcloud AIO ist nicht dabei (Platzhalter in Szenario 2, AIO-Erfolgsmarker in Szenario 7), die Pi-Seite (`storage pull`) auch nicht.
