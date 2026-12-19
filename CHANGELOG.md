# Changelog

## Unveröffentlicht

Alles hier, einschließlich der Änderungen, die für 0.2.7 vorgesehen waren (0.2.7 wurde nie veröffentlicht), erscheint im nächsten Gesamtrelease ganz am Ende.

- docs: `docs/plan.md` aufgelöst (V-148); der Stand der Vorschläge steht allein in `docs/proposals.md`.
- feat(backup): Ein kritischer Fehler beim Sichern eines Dienstes bricht die übrigen Dienstgruppen nicht mehr ab (V-149): seine Dienste werden wieder gestartet, die anderen Gruppen werden gesichert, am Ende meldet der Lauf den Fehler und überspringt Prune und Compact; antwortet das Repository danach nicht mehr, endet die Nacht sofort, damit nichts umsonst gestoppt wird.
- feat(updates): Der Neustart nach dem Backup vergleicht die Container schon dort mit dem Stand vor dem Pull (V-136, 6): nur lesend, Ereignis `ctr` mit der echten Zeit; Rollback-Weg und Meldung der Updatestufe bleiben unverändert.
- feat(backup): Die Zusatzarchive von AIO (`-additional-docker-volumes`, `-additional-host-mounts`) werden mit ihrem Sicherungsstand aufbewahrt und aufgeräumt (V-141); der Ordner des GitHub-Mirrors kommt automatisch ins Borg-Backup, solange kein Ziel ihn schon deckt (V-144).
- feat(nightly): Die Nachtmeldung zeigt einen Wechsel des installierten Versionsstands als `Name alt → neu` mit hervorgehobenem neuen Stand (V-136).
- feat(versions): Die Meldung über eine neue Version nennt die ersten Worte der Release-Notes-Seite; Beispieldatei `debian.toml` für die neueste Debian-Version (V-093).
- refactor(backup)!: Der Altbetrieb mit zwei Borg-Repositorys ist gestrichen (V-122): ein Repository (`BORG_REPO`, das von AIO), `AIO_BORG_REPO` und `AIO_BORG_PASSPHRASE` entfallen (`axiom check` nennt sie), `axiom restore --repo` entfällt, der Pi und der Offsite-Export kennen nur noch dieses Repository, `BORG_REPO` muss `<Backup-Mount>/<Ordner>/borg` sein. Neuer Ablauf zum Aufräumen von `manual-borg` und für V-132 in `docs/betrieb.md`.
- feat(aio): `axiom check` erkennt `BORG_APPEND_ONLY=true` am Master-Container (AIO legt dann nur noch Archive an, kein Prune und kein Compact) und warnt nur noch, wenn das fehlt (V-142).
- feat(backup): Eine Definition der Dienste (V-134, V-140): `/etc/axiom/services.toml` (oder `[[service]]` in `config.toml`) ist die einzige Quelle; Sicherungsziele (`backup.targets`) und die Startreihenfolge der Compose-Dateien folgen daraus (ein Dienst startet nach denen, die er braucht), eine zweite Definition in `config.toml` neben `services.toml` ist ein Fehler. Der Entwurf von Definition, Ablauf, Zustand und Prüfung steht in `ARCHITECTURE.md`. `[[service]]` ist keine unbekannte Einstellung mehr.
- feat(alerts): Ein Baustein `Recorder::raise` (V-116): erst die Beweisdatei, dann der Vorfall mit Beweispfad und Zustand der Maschine (Last, freier Speicher, Laufzeit), die Meldung nennt beide Dateien; angeschlossen sind AIO-Backup, Previews, Borg-Prüfung, DynDNS, Sign-ups, Apps und Tools. Jeder Vorfall nennt den Zustand der Maschine. Eine Meldung, die niemand erhielt (kein Kanal), gilt bei DynDNS, Previews und der Dienstwiederherstellung nicht als gesendet und kommt beim nächsten Lauf wieder.
- feat(monitor): Die Gesundheitsprüfung geht im Monitor auf (V-133): offene Befunde von `health run` (Warnung, kritisch) sind Prüfungen `health:<Schlüssel>` mit Schwelle, Erinnerung und Entwarnung des Monitors; `health run` sendet selbst nichts mehr. `health accept` gilt auch auf dem Pi (Btrfs-Werte; `storage accept` bleibt als älterer Name). Fehlt die Backup-Platte des Pi, nennt die Meldung die letzten Kernel-Zeilen.
- feat(ui): Einheitliche Ausgabe (V-099): alle Prüflisten nutzen `[ok]`/`[fail]`/`[warn]`/`[note]` (`ui::mark_line`), lange Namenslisten werden gekürzt (`apt`), ein unbekannter Befehl nennt sein Wort statt die ganze Übersicht zu drucken; die Nachtmeldung hat einen kompakten Fuß (`Backup:`, `Copies:`, `Steps:`), die Dauer steht nur einmal.
- feat(monitor): `[[monitor.check]]` in `config.toml` schaltet eine Prüfung oder einen ganzen Bereich ab und gibt ihr eigene Schwelle und Erinnerung; die Prüfungen des Monitors selbst bleiben fest (V-119, Stufe 2).
- feat(backup): Das Manifest `last-backup-archives` hält fest, wann jedes erwartete Archiv zuletzt gesichert wurde; fehlt eines nach dem Lauf, entsteht ein Vorfall, und der Monitor meldet `backup:archives`, wenn ein konfiguriertes Archiv fehlt oder älter als das Limit ist (V-140, Teil).
- feat(backup): Der Plan der Dienste (`backup-services`) hält je Compose-Datei fest, wie weit sie ist (`found`, `stopping`, `stopped`, `starting`, `started`), jeweils vor und nach der Aktion; die Boot-Recovery startet nur, was nicht als `started` bestätigt ist, und prüft alles, bevor der Plan fällt (V-143).
- feat(backup): Mit `[[service]]` bewahrt AXIOM je Sicherungsstand auf (30 Tage, 6 Monate): alle Archive eines Laufs bleiben oder gehen gemeinsam, statt je Archivreihe getrennt (V-141, erster Teil).
- feat(backup): Die Aufbewahrung ist einstellbar: `BACKUP_KEEP_DAILY` (30) und `BACKUP_KEEP_MONTHLY` (6) in `config.toml` (V-141).
- feat(backup): Archivnamen wie bei AIO: `YYYYMMDD_HHMMSS-<host>[-<dienst>]` in UTC; alte Namen (`<host>-YYYY-MM-DD_HH-MM`) werden bei Aufbewahrung und Prüfung weiter erkannt (V-146).
- feat(backup): Liegen AXIOM und AIO im selben Repository, bewahrt AXIOM beide Archivreihen als gemeinsame Sicherungsstände auf (`borg delete` je abgelaufenem Stand, Tage und Monate über beide Reihen gewählt, je Reihe bleibt immer der jüngste Stand; fremde Archive bleiben unberührt) (V-141/V-142).
- refactor(history): Die Ereignisart `wtc` (Watchtower) heißt jetzt `ctu` (Container-Update); alte Ereignisse werden beim Öffnen des Archivs umbenannt, der Import bildet `wtc` ab (V-137).
- feat(offsite): Der Ordner des AIO-Repositorys kommt aus `AIO_BORG_REPO` statt fest `nextcloud-aio`; das Manifest meldet ihn (`aio_folder`), der Pi liest ihn von dort (V-132, Codeteil).
- feat(backup): Ein Archiv ohne eine einzige Datei wird als Vorfall gemeldet (V-140).
- feat(history): `history show` zeigt Container-Updates als Zeile „container NAME (Image, image ID) alt -> neu“; die Nachtmeldung nennt geänderte Container auch ohne Zusammenfassung statt „no report“ (V-136).
- feat(versions): Einmal am Tag hält der Monitor die tatsächlich installierte Version jeder beobachteten Software in der Historie fest (`inst`, nach einem Wechsel mit der alten Version; ein gescheitertes Lesen wird als `inst_miss` sichtbar und überschreibt nichts) (V-136).
- feat(restore): `axiom restore mount TAG --to VERZ` hängt die Archive eines Sicherungsstands als ein schreibgeschützter Baum unter den Originalpfaden ein, `axiom restore umount VERZ` löst ihn wieder (V-139).
- feat(monitor): Ein stehen gebliebener Borg-Mount wird gemeldet (`backup:restore-mount`).
- feat(backup): Zeitgrenzen von `borg create`, Aufräumen und `compact` einstellbar (`BACKUP_CREATE_LIMIT_HOURS`, `BACKUP_PRUNE_LIMIT_HOURS`, `BACKUP_COMPACT_LIMIT_HOURS`; V-119, erste Stufe)
- feat(monitor): jeder vom Takt gestartete Job speichert Zeit und Exit-Code seines letzten Laufs, der Monitor meldet fehlgeschlagene Jobs als `job:<name>` (V-116 Teil 5)
- feat(history): `history show --kind` nimmt mehrere Arten mit Komma, `--kind updates` zeigt installierte Pakete und aktualisierte Container (z. B. `--days 1` für heute, `--days 7` für die Woche; V-136 Teil 5)
- feat(check): `axiom check` warnt, wenn der AIO-Master-Container Archive kürzer behält als AXIOMs Aufbewahrung (`BORG_RETENTION_POLICY`; V-142)
- feat(borgcheck): die Restore-Stichprobe nimmt reihum das neueste Archiv je Reihe (Dienste, AIO) statt immer das neueste des Repositorys (V-122 Teil 6)
- feat(updates): ohne bestätigtes Backup von heute wird kein Container aktualisiert; schon gestartete neue Images gehen auf die alten zurück, der nächste Zug holt neu (V-147)
- feat(updates): `docker compose pull` und `apt-get update` werden bei einem vorübergehenden Fehler (Netzabbruch, DNS) nach 30 s, 2 min und 5 min wiederholt; Platte voll, Zugriff verweigert, unbekanntes Image und Zeitüberschreitung nicht (V-115 Teil 4)
- feat(storage): die Verbindung des Pi zum Server ist einstellbar: `OFFSITE_TARGET`, `OFFSITE_PORT`, `OFFSITE_KEY`, `PULL_LIMIT_HOURS`, `PULL_IDLE_MINUTES` (Standards wie bisher; V-119, erste Stufe)
- feat(storage): die Aufbewahrung des Pi ist einstellbar: `PULL_KEEP_DAILY`, `PULL_KEEP_WEEKLY`, `PULL_KEEP_MONTHLY`, `PULL_KEEP_STALE` (Standard 7/4/6/3; V-119)
- feat(nightly): `NIGHTLY_SKIP` lässt die Schritte `timeshift`, `apps` und `reboot` aus; `nightly --dry-run` nennt sie als übersprungen (V-119 Stufe 2)
- feat(timeshift): `TIMESHIFT_CREATE_LIMIT_MINUTES` (60) begrenzt die Laufzeit von `timeshift --create` (V-119)
- feat(monitor): Grenzen einstellbar: `MONITOR_BACKUP_MAX_HOURS`, `MONITOR_TLS_MIN_DAYS`, `MONITOR_MEMORY_MIN_MB`, `MONITOR_INODE_PERCENT` (V-119)
- feat(versions): der Abruf der neuesten Versionen wiederholt vorübergehende Fehler (`curl --retry 2`; V-115)
- feat(github-mirror): `axiom github-mirror run|status`, stündlicher Job des Takts: spiegelt alle eigenen GitHub-Repos (`affiliation=owner`) als `git clone --mirror` auf das Daten-RAID; Token aus einer Datei über einen Credential-Helper, nur bei eingehängtem Mount, ein fehlgeschlagenes Repo stoppt die anderen nicht, Alarm nur beim Wechsel auf Fehler (V-144).
- fix(aio): Der Marker „AIO-Backup bestätigt“ wird gesetzt, sobald Borg-Container und Protokoll die Sicherung bestätigen; ob AIO danach gesund wird, ist ein eigener Befund und lässt den Marker unberührt (V-145).
- fix(aio): Nach AIO-Start, AIO-Backup und AIO-Update wartet AXIOM auf `unhealthy` (bis zu einer Stunde, Nachtmeldung/Protokoll nennen die Dauer), statt sofort abzubrechen; solange AIO `unhealthy` ist, wird auch der Neustart verschoben (V-135).
- feat(backup): `[[service]]` in `config.toml` (V-123 A, V-134): je Dienst stoppen, sichern, starten, ein Archiv `<host>-<datum>-<dienst>`; `needs` stoppt Dienste gemeinsam, jeder behält sein Archiv; der Rest kommt als `rest` ohne Stopp; Aufräumen je Archivreihe.
- fix(updates): Ein Update, das in einer Nacht mit abgebrochener Updatestufe geschah (2026-12-18: AIO meldete nach dem Backup kurz `unhealthy`, die Container waren aber schon neu erstellt und Nextcloud auf 35.0.4 aktualisiert), blieb ungemeldet und ohne Rückweg. Jetzt merkt sich AXIOM Nextcloud-Version und Image jedes AIO-Containers in `aio-record` und vergleicht bei jedem Lauf damit, auch im Fehlerpfad; `updates pull` wertet den Merkzettel einer unfertigen Nacht aus (Namen, `:previous`, Meldung), bevor er ihn löscht; Container- und AIO-Updates stehen als Ereignis `wtc` mit Namen in der Historie (V-136, Teil). Das Abwarten von `unhealthy` und der verschobene Neustart (V-135) sind freigegeben, aber noch offen.
- feat(versions): `/etc/axiom/versions.d/*.toml` (V-093): je Software eine Datei mit Quelle der neuesten Version (GitHub-Release, Atom, Docker-Hub-Tags, URL, Befehl), Quelle der laufenden Version (Container, Compose, Befehl) und Schema (`major|minor|patch|any`); ein gemeinsamer Versionsparser ignoriert Vorabversionen; tägliche Abfrage, Befunde je Monitorlauf aus dem Ist-Zustand, neue Befunde in einer Meldung, Ereignis `version_found` im Verlauf; `axiom versions [--refresh]`; `config sync` legt Beispieldateien an, ohne Abweichendes zu überschreiben; `lists validate` prüft die Dateien. Laufende Version auch aus einer Logzeile (`log`) oder `/etc/os-release`. Die Meldungen der Versionsüberwachung gehen getrennt in den Raum `MATRIX_ROOM_VERSIONS` (ohne Angabe: Alarmraum).
- feat(nachtmeldung): Der Timeshift-Snapshot erscheint als Uhrzeit („2026-12-10 03:00“) statt als interner Name (V-099, Teil).
- feat(timeshift): `TIMESHIFT_RETRY_PAUSES` legt die Pausen zwischen den Versuchen von `timeshift --create` fest (V-115, Teil).
- fix(alarme): Einmal-Alarme der Wiederherstellung setzen ihr Flag erst nach der Zustellung; der Monitor sendet nicht zugestellte Meldungen (`undelivered/`) erneut und meldet, solange welche warten (V-116, Teil).
- feat(pi): `storage pull` zeigt an einem Terminal den laufenden Fortschritt der Übertragung (Bytes, Dateien, Rate), ohne Terminal bleibt die Ausgabe schlicht; das Ergebnis wird weiter aus den Statistiken gelesen (V-095).
- feat(monitor): Die Plattenprüfung des Pi (SMART einmal täglich, Btrfs-Zähler, Zustandsdatei für die Meldung nach dem Neustart) läuft im Monitor mit dessen Schwellen-, Erinnerungs- und Entwarnungslogik (`pi:smart`, `pi:smart-counters`, `pi:btrfs`); der Job `disk-check` entfällt, `axiom storage accept` nimmt gestiegene Zähler an, `disk-check --boot` bleibt für die Meldung nach dem Neustart (V-085).
- feat(cli): `status` zeigt zusätzlich die offenen Befunde der Gesundheitsprüfung; `check` prüft zusätzlich die Listen (samt Versionsdateien) und meldet unbekannte Einstellungen (V-091).
- feat(offsite): `storage pull` fragt unbeaufsichtigt zuerst den Server (`axiom-state`: läuft ein Lauf, welche Sicherung steht bereit) und endet sofort, wenn ein Lauf aktiv ist oder nichts Neues da ist; so genügt ein kurzer Takt wie `every 15m` ohne dauerhafte Verbindung. An einem Terminal und gegenüber einem älteren Server zieht er wie bisher (V-125).
- feat(offsite): Eine Offsite-Sitzung läuft, bis sie fertig ist oder jemand das Repository braucht. Wer es exklusiv braucht (Nachtlauf, Sicherung, AIO-Backup, Prüfung), meldet das an und wartet bis zu zwei Minuten; die Sitzung hält an, gibt Mounts und Sperren frei und meldet „offsite session paused“. Der Pi behält die Teilübertragung, setzt beim nächsten Pull fort und löst keinen Alarm aus; dasselbe gilt für `OFFSITE_MAX_SESSION_SECONDS` (V-120).
- feat(offsite): Der Pi sendet keine eigenen Erfolgsmeldungen mehr (nur Alarme); die Nachtmeldung des Servers nennt den Stand der zweiten Kopie („Offsite ✔ (pull served 22 h ago)“, bei Verspätung ⚠, nach fehlgeschlagener Sitzung ✖).
- feat(updates): Die Nachtmeldung nennt bei aktualisierten Containern die Version aus dem Image-Label `org.opencontainers.image.version` (alt → neu, oder nur neu), wenn das Image sie setzt. Die Sicherung der Images vor dem Pull merkt sich die alte Version.
- feat(status): `axiom status` zeigt bei laufenden Aufgaben, seit wann sie laufen (die Sperre schreibt ihre Startzeit), und auf dem Server das Ergebnis der letzten Offsite-Sitzung (ok oder fehlgeschlagen, Dauer, Grund; Zustandsdatei `last-offsite-session`).
- feat(nightly): Der Nachtlauf wartet auf einen laufenden Wartungslauf höchstens bis `NIGHTLY_LATEST_START` (05:00) statt eine feste Zeit; ein Lauf, der vor `NIGHTLY_WARN_AT` (08:00) gestartet wurde und dann noch läuft, wird gemeldet. Ein hartes Ende gibt es bewusst nicht.
- feat(monitor): `[[monitor.upstream]]` (V-093, Teil): einmal täglich holt der Monitor die Release-Datei eines Projekts von GitHub und meldet eine abweichende `image:`-Zeile des beobachteten Dienstes (neue Versionen der Software selbst meldet `versions.d`); Abruffehler schweigen, nach drei Wochen ohne Erfolg warnt eine Meldung. Der Rest (allgemeine Quellen und Schemata je Software) steht im Vorschlag.
- feat(restore): `axiom restore list | files ARCHIVE [TEXT] | get ARCHIVE PFAD... --to NEUESVERZEICHNIS` (V-104, nur Server): Stand wählen (`latest` gilt), Pfade suchen, einzelne Dateien zurückholen. Es wird nur gelesen (geteilte Repositorysperre) und nur in ein neues Verzeichnis geschrieben, das noch nicht existieren darf; Pfade mit `..` und Optionen als Namen werden abgelehnt. `--repo aio-borg|manual-borg` wählt das Repository.
- feat(monitor): Lastalarme (V-107): `res:load` alarmiert erst, wenn die 15-Minuten-Last `LOAD_MINUTES` (Standard 30) über der Grenze von 2 je Kern lag; `axiom monitor expect-load DAUER [--reason TEXT]` markiert eine gewollte Lastphase (bis 90 Tage, endet von selbst, `expect-load off` beendet sie): darin alarmiert nur Last über der doppelten Grenze, alle anderen Prüfungen bleiben wie sie sind; `monitor status` zeigt die Phase. Dass ein offener Befund nicht bei jedem Lauf neu gemeldet wird (stabiler Schlüssel, Erinnerung nach `MONITOR_REMIND_HOURS`, eine Entwarnung), leistet der Zustandsautomat schon.
- feat(tick,borgcheck): Warten ohne Obergrenze (Betreiber 2026-12-18): eine zurückgestellte Aufgabe (`previews`, `signups`) wird jede Minute neu gestartet, bis sie laufen kann (früher höchstens 30 min); ein neuer regulärer Slot der Aufgabe beginnt eine frische Zurückstellung. Die Borg-Prüfung wartet auf ein belegtes Repository und auf ein beschäftigtes Nextcloud AIO, solange es dauert (früher höchstens 2 h). Ausnahmen mit eigener Frist (Nachtlauf, AIO-Schritte des Updatelaufs) bleiben.
- feat(schedule): `schedule pause JOB|all [--for DAUER] [--reason TEXT]` ist ein Wartungsblocker (V-105): ohne `--for` gilt die Pause bis `schedule resume`, ohne Obergrenze und ohne `--force`; Beginn und Grund stehen im Zustand und in `schedule`/`status`. Für pausierte Jobs melden Monitor und Matrix weder einen verpassten Lauf noch eine veraltete Sicherung, ein altes Snapshot oder einen überfälligen Pi-Pull; ein echter Fehlschlag (Status failed) alarmiert weiter. Nach `resume` wird nichts nachgeholt: Veraltetes zählt ab dem Ende der Pause, bis der nächste reguläre Lauf kommt. Der Pi erfährt eine Pause des Servers nicht.
- feat(updates): `axiom apt run [--dry-run]` (V-089) ist der apt-Block des Updatelaufs für sich, auf beiden Rollen gleich; auf dem `storage-node` läuft er als Job `storage-apt` (Standard 06:00, Nachholen 6 h). Eine Entfernung ist erlaubt, wenn jedes entfernte Paket nur durch Pakete weicht, die derselbe Plan ersetzt (z. B. `libcamera0.7` durch `libcamera0.8`); jede andere Entfernung und Docker-Pakete halten den Lauf mit Meldung an. Kein Neustart: ist einer fällig, steht das in der Meldung. Der Betreiber schaltet `unattended-upgrades` auf dem Pi selbst ab (`sudo systemctl disable --now apt-daily-upgrade.timer`).
- feat(monitor): der Monitor läuft auf jeder Rolle (V-085, Teil): Timer und Takt auch auf dem `storage-node` (der Zwischenfix „kein Monitor auf dem Pi“ aus 0.2.3 entfällt); die Rolle wählt die Prüfungen. Auf dem Pi: Units, Mounts und Platz von Backup-Platte und SD-Karte, Takt, letzter Pull, fehlende Platte, „Neustart steht aus“, Temperatur. `monitor` gehört damit zu den Befehlen beider Maschinen.
- feat(timeshift): `axiom timeshift remove-incomplete NAME` entfernt das Verzeichnis eines abgebrochenen Laufs ohne `info.json` (V-112). Nur auf Namen, nie automatisch; verweigert bei echten Snapshots, im Btrfs-Modus und bei Mounts darunter.
- feat(offsite): der Pi nennt dem Server vor dem Pull seine AXIOM-Version (`axiom-hello VERSION`, ein Zeilenbefehl des erzwungenen SSH-Befehls, der keine Daten ausliefert); der Server merkt sie in `pi-version`. Weicht sie ab, steht das in `axiom status` und im Satz der Nachtmeldung (V-102). Ein älterer Server lehnt die Anfrage ab; der Pull läuft trotzdem.
- feat(storage): `storage pull`, `scrub` und `check` melden jeden Schritt als Zeile mit Uhrzeit (Sperre, Platte, Übertragung mit Zahlen, Manifest, Snapshot, Ergebnis); ohne Terminal sind es dieselben schlichten Zeilen im Log (V-095 zum Teil).
- feat(status): `status` zeigt auf beiden Maschinen „running now“ (aus den Sperren) und den Stand der zweiten Kopie: auf dem Server den zuletzt ausgelieferten Pull samt `(OVERDUE)`, auf dem `storage-node` letzten Pull, letzten Scrub, Backup-Platte und Snapshots (V-088, V-118 zum Teil). `storage pull|scrub` merken sich ihr Ergebnis in `last-pi-pull`/`last-pi-scrub`.
- feat(cli): jeder Befehl kennt seine Rolle (V-086, V-090): die Befehlstabelle in `cli/help.rs` ist die eine Quelle für Rolle, Übersicht und `help`; ein Befehl der anderen Maschine (z. B. `timeshift` auf dem Pi) endet mit Hinweis und Exit 2, `help` zeigt nur, was zur Rolle passt. Neu geordnet (V-091, Teil): `backup check`, `backup aio [run]`, `storage check`; die alten Wörter gelten weiter. `help --all` listet wirklich alle Befehle samt älteren Namen.
- fix(tick): lässt sich `cron.log` nicht öffnen, obwohl das Verzeichnis da ist, meldet der Takt das einmal deutlich (der Job startet trotzdem, seine Ausgabe geht ins Leere) (V-111).
- fix(exec): überschreitet die Ausgabe eines Programms 16 MiB, bleiben die ersten und die letzten 8 MiB erhalten, die Mitte fällt weg und ist markiert (`[output cut: …]`); `Output::is_truncated()` zeigt es den Aufrufern (V-109).
- feat(setup): die Rolle wird ausdrücklich gewählt (V-100): `axiom setup --role service-node|storage-node` (beide mit Komma), am Terminal fragt `setup` danach. Ohne `ROLES` legt `setup` nur Verzeichnisse und Dateien an, schreibt keine Units und endet mit einem Hinweis; Takt, Boot-Recovery und Zeitplan tun ohne Rolle nichts. Eine bereits gesetzte, andere Rolle wird nie überschrieben.
- feat(setup): `setup` entfernt Units, die zu keiner Rolle der Maschine gehören (Timer zuerst: stoppen, deaktivieren, Datei löschen); `check` meldet übrig gebliebene (V-087).
- feat(config): `config sync` und `setup` legen nur die Einstellungen an, die zur Rolle der Maschine gehören (V-081): eine Pi-Konfiguration bleibt kurz (`STORAGE_MOUNT` statt rund 35 Dienst-Einstellungen), die Listen-Vorlage gibt es nur auf dem Server; vorhandene Zeilen bleiben unberührt. Im Schema trägt jede Einstellung ihren `Scope` (alle, service-node, storage-node).
- refactor(backup): das Datenbank-Flag fällt weg (V-094): `database = true` in `[[compose]]`, die Liste `database-compose`, die Backup-Phase `database-pull` und der Fall `container_database` entfallen; `updates pull` zieht die Images aller verwalteten Projekte ohnehin vor dem Backup, Rückfall-Tags und Meldung der geänderten Container kommen aus dem Update-Schritt. Das Flag wird noch gelesen und ignoriert (`check` warnt), `config sync` entfernt die Zeilen, `config migrate` verschiebt `database-compose.list` nur noch nach `pre-toml/`.
- feat(pi): `axiom storage pull --dry-run` (V-071): prüft Platte und Btrfs-Aufbau, Schlüssel und ob der Server per SSH antwortet (ohne Sitzung, nichts wird ausgeliefert) und zeigt den Aufbewahrungsplan; keine Übertragung, kein Snapshot, kein Zustand, keine Meldung. Die Probe des `disk-check` übernimmt der gemeinsame Monitor (V-085, `monitor run --dry-run` gibt es schon).
- docs(claude): Regel 9 in `CLAUDE.md`: aus echten Vorfällen lernen ohne neue Dokumentart (V-117).
- feat(nightly): eine gemeinsame Borg-Zeile in der Nachtmeldung: Ziel-Repository, Gesamtgröße, neue Daten, Gesamtdauer und Zahl der Archive von AXIOM und AIO zusammen (V-127, V-128). Die AIO-Werte stammen aus der `--stats`-Ausgabe im Log des AIO-Borg-Containers; fehlen sie, steht „without the AIO archive“ dabei. Die Offsite-Logzeile nennt im gemeinsamen Betrieb nur noch ein Repository.
- feat(cli): `axiom nightly` fragt am Terminal nach, bevor die Nacht startet (V-098).
- fix(recovery): die geplante Wiederherstellungsprüfung meldet keinen Fehler mehr, wenn gerade ein anderer Wartungslauf läuft (V-124).
- fix(pi): das Alter des Server-Monitors wird gegen den Sitzungsbeginn gerechnet, nicht gegen das Ende der Übertragung (V-129).

## 0.2.6 (2026-12-16)

- fix(pi): weist der Server den Offsite-Pull ab, weil eine ältere Sitzung noch läuft, zählt das nicht mehr als Verbindungsabbruch und verbraucht keinen Versuch (V-126); der Pi fragt alle 5 Minuten erneut, begrenzt durch die Gesamtfrist.

## 0.2.5 (2026-12-16)

- feat(backup,offsite): gemeinsames Borg-Repository (V-121): zeigt `BORG_REPO` auf das AIO-Repository, schreibt AXIOM seine `<hostname>-*`-Archive dorthin (Sperre `aio-borg`, AIO-Passphrase, `--lock-wait`), Offsite exportiert nur noch `nextcloud-aio`, der Pi verlangt `manual-borg` nicht mehr, Borg-Prüfung, Monitor und `status` kennen nur `aio-borg`. Ohne Änderung an `BORG_REPO` bleibt alles wie bisher.

## 0.2.4 (2026-12-15)

- feat(pi): der Offsite-Pull setzt nach einem Verbindungsabbruch (rsync 12, 30, 35, 255, „not responding“) selbsttätig fort (V-114, V-115): `--partial`, bis zu fünf weitere Versuche nach 2, 5, 15, 30 und 60 Minuten innerhalb der Gesamtfrist von 72 000 s; der Snapshot entsteht erst nach vollständigem Erfolg. Gelingt der Pull nach einer Wiederholung, meldet er „⚠️ Offsite backup OK, but the connection broke (05:56 (status 255)); the transfer was resumed and finished with attempt 2“ statt eines Alarms; erst das Scheitern aller Versuche ist ein Fehler. Die Leerlauf-Frist von rsync ist von 7200 auf 900 s verkürzt, damit der Server tote Sitzungen früher freigibt. Die übertragenen Bytes und Dateien werden über alle Versuche summiert.
- feat(timeshift): `timeshift --create` wird bei jedem Fehlschlag (Absturz oder Status ungleich 0) bis zu dreimal wiederholt, nach 1, 5 und 15 Minuten; vor jedem neuen Versuch werden Mount und freier Platz neu geprüft. Zeitüberschreitung, Startfehler und volle Platte sind endgültig. Gelingt ein späterer Versuch, gibt es einen ruhigen Vorfall (`timeshift-crash`, bei Absturz mit Kernel-Auszug, sonst `timeshift-retry`) und eine Warnzeile statt eines Alarms; der Fehlertext nennt die Zahl der Versuche (`on all 4 attempts`). Gemeinsamer Baustein: `exec::retry_growing`.
- feat(timeshift): ein von einem abgestürzten Timeshift stehengebliebener Mount `/run/timeshift/<pid>/backup` (Prozess tot) wird vor dem Snapshot freigegeben und als Vorfall `timeshift-stale-mount` vermerkt; `axiom timeshift status` zeigt ihn als `stale-mount` (V-112).
- feat(offsite): die stderr-Ausgabe von rrsync wird mitgeschrieben und unverändert an den Pi weitergereicht (stdout bleibt der Datenstrom); die Beweisdatei eines Offsite-Fehlers enthält die Mounts zu Beginn und am Ende der Sitzung und die Kernel-Meldungen der Sitzungsdauer (V-113).
- feat(alerts): Sicherheitsnetz in `cli::run` (V-116): endet ein unbeaufsichtigter Auftragsbefehl (Takt, Timer; nicht von Hand, kein Nachtlauf-Schritt, kein `--dry-run`) mit einem Fehler und hat in seinem Lauf keinen Alarm gesendet, sendet `run` selbst einen („AXIOM: a job failed without an alert“) mit dem Fehlertext. Dazu der Zähler gesendeter Alarme (`notify::alerts_sent`).
- fix(nightly): der Nachtlauf prüft die Wartungssperre einmal am Anfang (V-084). Hält sie eine von Hand gestartete Wartung, wartet er bis zu 30 Minuten (eine Logzeile) und startet dann regulär; ist sie danach noch belegt, läuft die Nacht nicht und es gibt genau eine Meldung („the nightly run did not run“) statt sieben Schrittfehlern.
- feat(monitor): „noch nie gelaufen“ ist auf einer frischen Installation kein Problem (V-101): die ersten zwei Tage nach dem ersten Monitorlauf (`monitor-first-run`) bestehen die Prüfungen „kein bestätigtes Backup“, „keine Prüfung der Borg-Repositories“ und „keine Werkzeugprüfung aufgezeichnet“. Fällt Docker aus, steht in der Meldung eine Ursache (`docker daemon`) und darunter die Folgen (Container, Stacks, Endpunkte, Logs) statt Dutzender eigener Einträge.
- fix(recovery): ein beschädigter oder nicht lesbarer Versuchszähler der Boot-Recovery (`recovery-attempts-boot-recovery`) wird nicht mehr wie null behandelt (V-110): der Zähler wird atomar geschrieben, ein unbrauchbarer Zähler beendet die automatischen Versuche dieses Boots mit einem Alarm („counter damaged“) und bleibt zur Prüfung liegen; eine fehlende Datei bleibt der normale Start bei null.

- fix(timeshift): ein Absturz von `timeshift --create` (Signal, z. B. SIGSEGV) wird einmal nach einer Minute wiederholt; die Beweisdatei enthält die passenden Kernel-Meldungen (Segfault, Speicher, Platte, USB). Gelingt der zweite Versuch, bleibt es bei einem ruhigen Vorfall `timeshift-crash`; erst ein zweiter Absturz ist ein Fehler mit Alarm. Der Text nennt das Signal (`SIGSEGV`) statt nur „killed by a signal“
- fix(timeshift): ein Verzeichnis ohne lesbare `info.json` (Rest eines abgebrochenen Laufs) zählt nicht als Snapshot; `axiom timeshift status` zeigt es als `incomplete` und nennt es nie als neuesten Stand, AXIOM löscht es nicht
- fix(offsite): die Incident-Datei eines Offsite-Fehlers nennt den Pfad der Beweisdatei und die Sitzungsdauer; die Beweisdatei enthält jetzt auch Dauer und Systemzustand (vorher wurde der Pfad verworfen)
- fix(pi): die Fehlermeldung des Pi zeigt die ersten 2 und die letzten 5 Zeilen der Ausgabe (die Ursache „Timeout, server … not responding“ stand in der ersten und fiel weg)
- chore: zwei ungenutzte Importe entfernt (Clippy)

## 0.2.3 (2026-12-13)

- fix(tick): auf einem `storage-node` startet der Takt keinen Monitor mehr (auf dem Pi meldete er Server-Probleme)
- feat(help): `axiom help` neu: nach Aufgaben gruppiert, jeder Befehl mit allen Unterbefehlen, Erklärung und Maschine (Server, Pi); `axiom COMMAND --help` und `axiom help COMMAND` mit Beispielen. Übersicht und Befehlsseiten kommen aus einer Tabelle
- fix(cli): ein falscher oder unvollständiger Unterbefehl zeigt die Seite des Befehls und nennt die Eingabe. Ein Befehl ohne Unterbefehl ist kein Fehler mehr: `aio`, `dyndns`, `previews`, `tools`, `timeshift` zeigen `status`, `reboot` `evaluate`, `updates` `check`, `config` und `lists` `validate`; die übrigen zeigen ihre Seite

## 0.2.2 (2026-12-13)

- fix(cli): jedes Wort der Hilfeübersicht ist ein bekannter Befehl. `axiom apps`, `backup`, `borg`, `updates`, `aio`, `reboot`, `previews`, `dyndns`, `tools`, `config`, `storage` ohne Unterbefehl meldeten „Unknown command“; jetzt zeigen sie ihre Unterbefehle und enden mit „Missing subcommand“ (Exit 2), ohne etwas zu starten. Die lesenden Wörter laufen wie die Hilfe sagt: `axiom state` = `state show`, `axiom offsite` = `offsite check`, `axiom monitor` = `monitor status`. Ein Test prüft alle Wörter der Übersicht
- fix(cli): `offsite check` und `offsite serve` laufen nur mit der Rolle `service-node`; auf dem Pi (storage-node) kommt ein klarer Hinweis statt sechs irreführender Fehler
- fix(cli): `axiom storage-pull` und `storage-scrub` (die Jobnamen aus `schedule`) sagen jetzt „Did you mean 'axiom storage pull'?“ statt der ganzen Hilfe

## 0.2.1 (2026-12-13)

- feat(ui): Nachtlauf-Schritte haben eine Kopfzeile (`Step 3/7: backup`) und ein Abschlussergebnis; der Schritt zeichnet als eigener Prozess einen gestapelten Live-Bereich (Schritt oben, das laufende Werkzeug darunter, Werkzeuge erst nach 0,4 s). Eltern- und Kindprozess zeichnen nicht mehr gegeneinander (das Flackern); die Laufuhr läuft über die Schritte durch (`AXIOM_UI_EPOCH`); zu lange Zeilen werden der Terminalbreite angepasst
- feat(ui): statische Ausgabe (`status`, `check`, Probeläufe) auf einem Terminal mit farbigen Marken statt `[ok]`/`[fail]`, fetten Überschriften und abgesetzten Schlüsseln; Pipes, Logs, Matrix, Mail und JSON bleiben unverändert
- fix(help): `storage pull | storage scrub [--dry-run]` (nur `scrub` kennt `--dry-run`)
- fix(notify): `notify test` verlangt `jq`, `mail`, `curl` und `timeout` nicht mehr; Matrix geht über den eingebauten HTTP-Client, `mail` nur dort, wo `EMAIL_ADDRESS` gesetzt ist (auf dem Pi schlug der Test sonst fehl)

## 0.2.0 (2026-12-13)

- feat(ui): einheitliche Terminal-Ausgabe (V-079): auf einem Terminal Marken (✔ ✖ ▲ •), Laufuhr und eine Live-Zeile für laufende Werkzeuge und Schritte; ohne Terminal, mit `NO_COLOR` oder `TERM=dumb` bleibt die Ausgabe zeilenorientiert (`axiom: LEVEL: Text`); die Logdatei ist unverändert und ohne Escape-Codes. Keine neue Abhängigkeit (`src/ui.rs`). Dazu ein paar stille Easter Eggs, die nur auf einem farbfähigen Terminal erscheinen (`--version`, unbekannter Befehl, versteckte Befehle, Festtage in `status`), nie in Logs, Meldungen, JSON oder Timer-Läufen.
- feat(roles): Rollen `service-node` und `storage-node` (V-078). `ROLES` in `config.toml` ist Pflicht ohne Standard; die Pflichtschlüssel `EMAIL_ADDRESS`, `BORG_REPO` und `BORG_PASSPHRASE` gelten nur für den service-node. Der Takt kennt neue Jobs `storage-pull`, `storage-scrub` und `disk-check`, ein Job einer fremden Rolle ist standardmäßig `off`. `setup`, `check`, `status`, `schedule` und die systemd-Units (Pi: nur Takt-Timer) richten sich nach den Rollen; `config migrate` trägt `service-node` ein.
- **Bruch:** `axiom offsite-pi pull|scrub|disk-check` heißt jetzt `axiom storage pull|scrub` und `axiom disk-check` (Rolle egal); der Pi liest `config.toml`/`secrets.toml` und meldet über den Matrix-Weg von AXIOM statt über `shoutrrr` und `/etc/offsite-backup.env`. Neue Einstellung `STORAGE_MOUNT` (Standard `/mnt/backup`).
- feat(updates): Container-Updates in zwei Stufen ohne Watchtower (V-080): `axiom updates pull` (neuer Nachtschritt `pull` vor dem Backup) sichert die laufenden Images als `axiom-rollback/<name>:candidate` und lädt die Images aller verwalteten Compose-Projekte; ein Fehler beendet die Stufe, die Container behalten ihre Images. `axiom updates run` startet nach dem Backup alle Projekte mit `docker compose up -d`, prüft Container und Endpunkte und setzt bei Fehlern die alten Images zurück (Daten nie automatisch). Ausschlussliste `[updates] exclude` in `config.toml`; `updates run --only|--skip system,containers` wählt die Update-Arten. Watchtower samt Compose-Prüfung entfällt; die Fakten heißen jetzt `container_*`.

## 0.1.6 (2026-12-12)

- `axiom setup` legt `timeshift-excludes.list` mit den Standardwerten an, wenn sie fehlt, und überschreibt nie eine vorhandene Datei (Betreiber 2026-12-12).
- `axiom schedule show --json` gab „Unknown job 'show'“ aus; die Übersicht kommt jetzt auch mit dem Wort `show`.
- `axiom timeshift status` meldete bei fehlender `timeshift-excludes.list` „not valid JSON“; jetzt steht dort, dass die Datei fehlt.

## 0.1.5 (2026-12-12)

- fix(self-update): die neue Programmdatei bekommt jetzt wirklich den Modus 0755. Zuvor schnitt die Umask 077 des Programms ihn auf 0700: nach `self-update` konnte nur root `axiom` starten (Timer und Takt liefen als root und waren nicht betroffen)

## 0.1.4 (2026-12-12)

- test: Testlücken geschlossen, die der Mutationslauf über den Code der Review-Fixes fand (u. a. `check_private_dirs`, Umgebungsbereinigung, `Status::complete`, Aufholen im AIO-Lauf, Watchtower-Stopp, Rollback-Abschluss); `make mutants` prüft nur noch geänderten Code (`BASE=<Commit>`), `make mutants-all` ist der optionale Gesamtlauf

- fix(tick): in der wiederholten Stunde der Sommerzeit-Rückstellung laufen Every-Jobs (`dyndns`, `previews`, `recovery-check`) weiter; vorher galten sie dort als „missed“. Der zweite Durchgang trägt im Slot-Text `#2` (V-074)

- fix(review): Befunde des Code-Reviews vom 2026-12-12 behoben:
  - **Sicherheit:** Release-Workflow übergibt die Version als Umgebungsvariable und prüft ihre Form (Shell-Injection); `check_private_dirs` verlangt den Besitzer des Prozesses, die Log-Rotation öffnet ohne Symlink-Folgen; Kindprozesse erben keine `DOCKER_*`-, `COMPOSE_*`- und `BORG_*`-Variablen des Aufrufers; `self-update` holt Release-Dateien nur von `https://api.github.com/`.
  - **Sicherung und Rückfall:** der Pi-Pull bricht ab, wenn die Stale-Markierung oder `btrfs filesystem sync` scheitert, und erkennt Symlinks als `config`/`data` nicht mehr als vollständig; `:candidate`-Tags bleiben, bis `:previous` sicher gesetzt ist; ein unklarer Watchtower-Container wird gestoppt, bevor der Lauf die Sperren freigibt; die Watchtower-Compose-Prüfung verbietet zusätzlich privilegierende Felder; die Boot-Recovery entfernt einen unbrauchbaren Dienstplan nach verifiziertem Fallback; AIOs Borg-Log wird ganz gelesen, nicht nur die letzten 100 Zeilen; die Wartezeit auf AIO nutzt aufsummierte Schritte statt der Differenz der Systemzeit.
  - **Nicht mehr still bei Fehlern:** `btrfs device stats`, unlesbare Timeshift-Konfiguration, `df -i`, `/proc/mdstat`, `docker logs`, `lsblk`, ein Scrub ohne Zähler, ein apt-Simulationstext ohne Zusammenfassung, `occ status`/`occ app:update --showonly` in unbekanntem Format, eine unlesbare Monitor-Zustandsdatei (wird nicht überschrieben) und eine unlesbare LiveKit-Env-Datei melden jetzt einen Fehler statt „alles in Ordnung“; eine nicht prüfbare Wartungssperre gilt als belegt.
  - **Weiteres:** Panik bei mehrbyteigen Endzeichen in Zeitangaben; Signal-Handler-Fehler bricht ab; Prozessgruppe wird nach Ablauf der Frist auch bei TERM-resistenten Nachfahren beendet und nach `try_wait`-Fehler aufgeräumt; `schedule` rollt die Konfiguration zurück, wenn der Zustand nicht geschrieben werden kann; `self-update` löscht die einzige Kopie der alten Binärdatei nicht mehr; Caddy-Wiederherstellung meldet den zweiten Reload; `config migrate` rollt bei Teilfehlern zurück; `history import` begrenzt die entpackte Größe; `OFFSITE_WAIT_SECONDS` höchstens 7000, `OFFSITE_MAX_SESSION_SECONDS` höchstens 72000 (passend zu den Grenzen am Pi).

- feat(dyndns): `status` zeigt „last check N min ago, last full run M min ago“; die Minutenprüfung ohne Änderung vermerkt ihre Zeit in `dyndns-quick` (`checked_at`), damit ein ruhiger Tag nicht wie ein Ausfall aussieht

- feat(cli): `axiom help` ist nach Gruppen gegliedert und passt auf einen Bildschirm; `axiom help BEFEHL` zeigt alle Formen und Schalter eines Befehls, `axiom help --all` auch die internen Befehle (V-073)

- feat(self-update): ohne `GITHUB_TOKEN` in der Konfiguration nimmt `self-update` den Token von `gh auth token` (unter `sudo` als der aufrufende Benutzer); ein Befehl genügt (V-072)

## 0.1.3 (2026-12-12)

- fix(offsite): `offsite serve` gives `rrsync` the real stdin and stdout of the SSH connection; before, the output was captured and every pull failed with rsync status 12.
- feat(cli): `axiom --version` zeigt auf einem Terminal eine kleine Krabbe (Easter Egg); in Pipes und Skripten bleibt es eine Zeile

## 0.1.2 (2026-12-12)

- feat(history): `axiom history import [DIR]` übernimmt das Bash-Archiv (`history/YYYY-MM.jsonl` und `.jsonl.xz`) einmalig in die SQLite-Datei; wiederholbar, schon vorhandene Ereignisse werden übersprungen

- feat(pi): `offsite-pi scrub --dry-run` zeigt wie Bash das Volume, den Status des letzten Scrubs (Start, Dauer, Zähler) und die Summe der Gerätezähler; die Schlusszeile steht jetzt vorn

- fix(config): die Listen-Tabellen von `config.toml` (`backup`, `healthcheck`, `compose`, `monitor`) gelten nicht mehr als „unbekannte Einstellung“ (Warnung bei jedem Befehl nach `config migrate`)
- fix(registry): `borg-check-*`, `timeshift.json.*`, `timeshift-hourly.*` und `timeshift-boot.*` gehören zu den bekannten Zustandsdateien (`check` meldete sie als unbekannt)

## 0.1.1 (2026-12-12)

Die Release-Dateien heißen jetzt kurz `axiom-x86_64` und `axiom-aarch64` (je mit `.sha256`); der Release-Text kommt aus diesem Changelog. Inhalt sonst wie 0.1.0, das nie installiert wurde.

- chore(release): Dateinamen `axiom-<arch>` statt `axiom-<arch>-linux-musl`; `self-update` sucht die neuen Namen; Release-Text aus `CHANGELOG.md` statt automatischer Liste

## 0.1.0 (2026-12-12)

Erster Release (V-004): statisch gelinkte Dateien für x86_64 und aarch64 über GitHub-Release; enthält alles Folgende.

- feat: `history show` überspringt beschädigte Zeilen und zählt sie (V-050); übrig gebliebene Prozesse eines Befehls bekommen nach dessen Ende ein SIGTERM (V-053); gemeinsame Prüfung `plain::positive` für einfache Zahlen (V-054); der History-Schnappschuss entsteht gleich mit Modus 0600 (V-055)
- feat(borgcheck): die Prüfung wartet auf AIO vor der Sperre; die Restore-Stichprobe kommt aus dem ganzen Archiv (V-063); `systemctl --failed` als JSON
- fix(backup): Dienste im Zustand restarting oder paused kommen in den Wiederanlauf-Plan (V-061)
- fix(timeshift): `setup` behandelt ein unlesbares Snapshot-Verzeichnis nicht mehr als „keine Snapshots“, und jeder Fehler nach dem Austausch der Konfiguration nennt den Rückweg mit `--restore` (V-069)
- fix(aio): `stop` wartet bis AIO den gestoppten Zustand meldet; nach dem Austausch des Mastercontainers gilt „läuft nicht“ erst nach einer Karenzzeit von 5 Minuten als fertig, solange die Sperrdatei nie als laufend gesehen wurde (V-068)
- fix(selfupdate): `axiom.prev` wird erst ersetzt, nachdem die neue Binärdatei an ihrem Platz ist; scheitert ein Schritt, bleibt die ältere Version erhalten; ein Build mit älterer Version warnt sichtbar (V-067)
- fix(diagnose): Incident-Dateien werden erst geschwärzt und dann gekürzt; JSON-Felder (`"password": "…"`), Werte in Anführungszeichen und Werte aus mehreren Wörtern werden vollständig geschwärzt (V-066)
- feat(signups): der Nachbau hält die Wartungssperre während des gesamten Builds, ein Nachtlauf startet nicht daneben (V-065)
- feat(health): das Kernel-Log wird über alle Boots gelesen (`-b all`), nicht nur über den aktuellen (V-058)
- feat(health): NVMe-Platten werden über ihr Gesundheits-Log beurteilt (Warnbits, Reserve, Verschleiß, Medienfehler), die Temperatur kommt auch aus `temperature.current`, und Exit-Bit 8 zählt auch ohne ATA-Tabelle (V-057)
- feat(health): SMART-Befunde und Basiswerte tragen Modell plus die letzten 4 Zeichen der Seriennummer; zwei gleiche Platten teilen sich nichts mehr, die alten Schlüssel enden beim ersten Lauf, die Basis wird einmal neu angelegt (V-056)
- feat(backup): die Datenbank-Images werden vor dem Stoppen der Dienste gezogen, die Ausfallzeit enthält die Pull-Zeit nicht mehr (V-060)
- fix(signals): nach einem Signal laufen Aufräumbefehle weiter (Dienste und AIO wiederherstellen, Offsite aushängen, Meldungen, Beweise); übersprungene Nachtschritte zählen als fehlgeschlagen (Review 2026-12-12)
- fix(offsite): ein nicht startbares `rrsync` meldet Vorfall und Alarm
- fix(health): ein fehlgeschlagener oder zu langer `journalctl`-Lauf ist „nicht lesbar“, nicht „keine Meldungen“; eine `MESSAGE` mit `null` blockiert die Prüfung nicht
- fix(signups): fremde Dateien in der Warteschlange belegen die 20 Plätze nicht mehr
- fix(config): `config sync` ergänzt auch Dateien mit einer Zeile `[…` in einem mehrzeiligen Wert
- test: echte JSON-Ausgaben von Server und Pi als Fixtures (`tests/fixtures/{srv,pi}/json/`)
- feat: maschinenlesbare Ausgabe statt Textparser (V-027): `smartctl -j` (Server und Pi), `lsblk -J`, `borg create --json`, `borg list --json`, `docker ps --format json`, `ip -j`, `journalctl -o json`, `btrfs --format json device stats`; ein unbekanntes Format wird laut gemeldet (Health: Warnung, Backup: Vorfall, Pi: einmalige Meldung)

- feat(tick): Jobs starten standardmäßig in einem eigenen systemd-Scope (V-046, Betreiber 2026-12-12); `TICK_SYSTEMD_SCOPE = false` schaltet es ab; `check` meldet ein fehlendes `systemd-run` als Fehler, solange der Scope an ist
- feat(schedule): `day last` (letzter Tag des Monats); `schedule set` weist darauf hin, wenn ein Intervall den Tag nicht teilt (V-051)

- fix: Schreibfehler der Rollback-Liste, des WordPress- und des Versionsstands werden als Warnung geloggt (V-049); der Takt meldet, wenn `cron.log` fehlt (V-052)

- fix(pi): Beweisdateien werden nach dem Zeitstempel aufgeräumt (nicht nach dem Namen), die gerade geschriebene bleibt, gleiche Sekunde überschreibt nichts
- fix(dyndns): der INWX-Hostname darf nur Buchstaben, Ziffern, Punkt und Bindestrich enthalten

- refactor: Nachtschritte als eine Liste `nightly::STEPS` (V-045), Verzeichnis `registry` der Zustandsdateien und Sperren mit Wächtertest (V-044), `cli/ops.rs` in ein Modul je Befehlsgruppe geteilt (V-043)
- feat(check): `axiom check` meldet nicht eingeschaltete Timer und alte Cron-Zeilen (V-047)
- feat(versions): Versionsquellen per `[[monitor.version]]` frei konfigurierbar (Container-Label, Log-Muster oder Befehl; V-048)
- feat(tick): Schalter `TICK_SYSTEMD_SCOPE` startet Jobs in einem eigenen systemd-Scope (V-046, Standard aus)

- chore: Skelett (Cargo-Projekt, `make check`, Pre-Push-Hook, CLAUDE.md)
- feat: Grundgerüst (Phase B): Konfiguration (TOML), Fehler und Exit-Codes, Pfade, Schwärzung, Log, Prozessaufruf mit Zeitlimit, Sperren, Laufmarker, Historie (SQLite), Meldungen (Matrix, Mail, Datei), Zeitplan (Ausdrücke, Slots, Entscheidung), CLI (`version`, `help`, `config validate`)
- feat: Health (Phase C, Schritt 1): SMART, RAID, Kernel-Log, Zustandsdatei, `axiom health [status]`
- feat: History-Anzeige (Phase C, Schritt 1): `axiom history show`, Laufzeitgrenze, Speicherprognose; `Clock` im CLI
- feat: Monitor (Phase C, Schritt 1): alle Prüfungen (Docker, Stacks, systemd, Speicher, RAID, Ressourcen, Backups, Borg-Check, Tool-Review, Taktgeber, Offsite-Pull, Timeshift, HTTP, TLS, Laufmarker), Zustandsautomat mit Schwelle, Erinnerung und Entwarnung, Ruhezeiten, Lauf mit Sperre, `axiom monitor status|hold|release|run --dry-run`
- feat: `axiom monitor run`, `axiom health run` und `axiom health accept` in der CLI; Monitor-Prüfungen laufen in eigenen Threads mit 120-s-Frist (`hang:<Prüfung>`)
- fix(health): RAID-Hinweis „recovering“ statt „recoverying“ (V-007)
- feat(history): `axiom history status` zeigt die SQLite-Datenbank (Größe, Ereignisse, ältestes und neuestes); `history pack` entfällt (V-008)
- feat(aio): Nextcloud-AIO-Zustandsabfrage (`axiom aio status`, nur lesend), Warten auf Leerlauf; `monitor run` fragt AIO erst, wenn nichts früher schweigt (Phase C, Schritt 2)
- feat(timeshift): `axiom timeshift snapshot|status|setup [--dry-run|--restore FILE]`; Snapshot mit Plattenprüfung, Prüfung auf der Platte und eigener Aufbewahrung; Vorfall-, Beweis- und Faktendateien (`record`), `job::Env`, `storage` (Phase C, Schritt 2)
- feat(backup): `axiom backup run` (Plattenprüfung mit Notaufbewahrung, Dienstplan, Stopp und Wiederherstellung, `borg create`/`prune`/`compact`, Datenbank-Images im Nachtlauf, Frischemarker, Vorfälle und Meldungen); `lists` (Listenprüfung); `Notify::set_matrix_stopped`; Test `quiet_reasons_in_order` unabhängig von der Uhr

- feat(previews): `axiom previews run|status` (Phase C, Schritt 2): Vorschaubilder mit Wartebedingungen, Zurückstellung für den Takt (`defer`), Fehlerzähler mit Alarm und Entwarnung; `Locks::is_held`
- feat(dyndns): `axiom dyndns update [--force]` und `axiom dyndns status` (Phase C, Schritt 2): Schnellprüfung, Vollauf mit Adressdiensten und INWX (Zugangsdaten nur über stdin), Caddy-`remote_ip`-Datei und LiveKit-Knotenadresse mit Prüfung und Wiederherstellung, Problemzähler mit Alarm und Entwarnung
- feat(reboot): `axiom reboot evaluate` und `axiom reboot run [--test]` (Phase C, Schritt 2): Gründe aus needrestart, Blocker, AIO und Dienste gestoppt, Ruhezustand geprüft, Marker `planned-reboot`, Neustart; Abbruch und Fehlschlag stellen alles wieder her; `Managed::leave_stopped/mark_stopped`, `Control::restore_all`/`verify_quiescence` gemeinsam genutzt
- feat(updates): `axiom updates run|simulate|rollback` und `axiom aio backup` (Phase C, Schritt 2): apt-Plan mit Richtlinie (alles oder nichts, nie Entfernen), Docker-/containerd-Transaktion mit gestopptem AIO und gestoppten Compose-Diensten, Watchtower mit Rollback-Tags, CrowdSec, Endpunktprüfung, WordPress-Version; AIO-Stopp, -Start und Tagesbackup mit Ergebnisprüfung (`aio::control`); `services` gemeinsam mit `backup`; Vorschläge V-010 bis V-012 offen
- feat(nightly): `axiom nightly` und `axiom notify nightly-sample` (Phase C, Schritt 3): Nachtlauf mit Schritten als Kindprozesse, Fakten-Datei, Nachtmeldung im Layout (Text und HTML, byte-gleich zu Bash geprüft), `last-nightly`, Messungen (`mnt`), Speicherprognose und Health-Lauf; die Ankündigung des Neustarts trägt die Nachtmeldung
- feat(tick): `axiom tick [--dry-run]` und `axiom schedule …` (Phase C, Schritt 3): Zeitplan-Konfiguration, Zustand je Job, Aufholen, Zurückstellung, Jobstart per `setsid` mit vererbter Jobsperre, Heilung des Monitors; Vorschläge V-013 und V-014 offen
- feat(recovery): `axiom boot recover` und `axiom status` (Phase C, Schritt 3): Boot-Klassifizierung, Versuchsbudget, Docker, Mounts, Dienstplan, AIO, Prüfung, Bestätigung des geplanten Neustarts; Statusbericht (lesend)
- chore: `make check` ist nur noch bei Änderungen über die Dokumentation hinaus Pflicht; der Pre-Push-Hook überspringt reine Doku-Pushes (Betreiber 2026-12-11)
- docs: Vorschläge V-034 (Fehler und Warnungen von Authelia, MAS und lk-jwt per Matrix, Ausnahmen zuerst erfassen), V-035 (Versionssprung-Wächter für Authelia, MAS, Synapse) und V-036 (weitere Meldequellen)
- feat(cli): `--dry-run` für `backup run`, `updates run`, `reboot run [--test]`, `boot recover`, `apps update [--now]` und `aio backup` (V-015): Voraussetzungen und Sperren prüfen, Plan zeigen, nichts ändern; Exit 1, wenn der echte Lauf nicht starten würde
- feat(selfupdate): `axiom self-update [--check|--build|--rollback]` (V-018, V-030): Release-Binary von GitHub mit SHA-256-Prüfung, Selbsttest, Tausch ohne Lücke und `axiom.prev`; Erstinstallation aus einer anderen Datei; Bau als unprivilegierter Benutzer; Vorschläge V-038 und V-039 offen
- feat(signups): `axiom signups notify` (Meldungen der Anmeldeseite: nur JSON, bereinigt und gekürzt, höchstens 20 Dateien je Lauf, Matrix und Mail bei neuen Konten) und `axiom signups rebuild` (wöchentlicher Neubau, nie neben einer Wartung, Zurückstellung für den Takt); Takt-Jobs `signups` und `signups-rebuild`, Standard `off`; gemeinsame Wartebedingung `defer::maintenance_wait_reason` mit `previews`
- feat(diagnose): `axiom diagnose [--print]` (Phase C, Schritt 4): geschwärzter Export in acht Abschnitten (Überblick, Konfigurationsschlüssel ohne Werte, Status, Zeitplan und Timeshift, Vorfälle, System, Docker, Log-Auszug); jeder Abschnitt wird erst geschwärzt, dann gekürzt (Gesamtgrenze 40 KB), Datei 0600 unter `<state>/diagnostics/`, die neuesten 5 bleiben
- feat(cli): `axiom notify test [info|alert] [TEXT]` und `axiom lists validate [--syntax-only]`
- fix(exec): Ausgabe je Strom auf 16 MiB begrenzt; ein Enkelprozess mit offener Pipe hält den Lauf nicht mehr fest (Review F-001, F-002)
- fix: Schwärzung auch bei vergifteter Sperre (F-009); temporäre Dateien exklusiv angelegt (F-005)
- fix(updates): Watchtower-Compose darf `WATCHTOWER_CLEANUP=false` haben (V-031)
- docs: umgesetzte Vorschläge gelöscht; V-040 bis V-042 neu; Review-Datei entfernt
- feat: `--dry-run` für verändernde Befehle (V-015), `self-update` mit Prüfsumme, Selbsttest und `--rollback` (V-018, V-030), `signups`, `diagnose`, `notify test`, `lists validate`
- fix: Review vom 2026-12-11 (F-001, F-002, F-005, F-009), `WATCHTOWER_CLEANUP=false` ist erlaubt (V-031)
- feat: Rotation der Logdateien, `setup`, `check`, `config sync`, `config migrate`, Listen in `config.toml` (V-026), kurze Geheimnisse werden verweigert (V-041), Befehlsverlauf
- feat: `updates check` (V-033), `nightly --dry-run` (V-042), Logordner in den Borg-Ausschlüssen (V-037)
- feat: `SELF_UPDATE_REPO` (V-040), Formatnummer des Zustands (V-030), Versionssprung-Hinweise und `upgrade-notes` (V-009, V-035)
- feat(monitor): Log-Prüfung auf Fehler und Warnungen, aus bis konfiguriert, `monitor log-sample` (V-034)
- feat: systemd-Units für Takt und Monitor, Boot-Recovery durch den Takt, `setup --enable-timers` (V-017, V-020, V-021); `monitor:cron` heißt `monitor:timer`
- test: Eigenschaftstests mit `proptest` (V-029); build: `scripts/release.sh`, `make release` (V-004)

