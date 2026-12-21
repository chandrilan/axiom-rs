# Changelog

## Unveröffentlicht

## 0.5.2 (2026-12-21)
- `feat(aio)`: V-181 — Das AIO-Tagesbackup ist wieder **ein** Aufruf: `/daily-backup.sh` mit `DAILY_BACKUP=1` und `AUTOMATIC_UPDATES=1` sichert, aktualisiert und startet AIO in einem Stopp-Start-Zyklus, wie AIOs eigener Zeitplan (Betreiber 2026-12-21: AIO-Standard annehmen). Entfallen sind der erste Aufruf ohne Updates (V-170), die zweite, kleine Sicherung, der zweite Stopp-Start und der Zwischenstart `START_CONTAINERS` samt Warnung „The AIO script left AIO stopped“ (V-176 bleibt für den Fehlerfall: nach einem gescheiterten oder unbestätigten Schritt startet AXIOM AIO ohne Updates und alarmiert). AXIOM bestätigt die Sicherung weiter danach (Skriptausgabe, Borg-Container mit Status 0, Borg-Log, AIO im Leerlauf); apt und `docker compose up` bleiben an die bestätigte Sicherung gebunden. Restrisiko: scheitert die Sicherung, tauscht AIO trotzdem seine Container-Images, nur Nextclouds eigenes Update unterbleibt (`skip.update`). Der Fortschrittsname des AIO-Aufrufs ist jetzt immer `aio-backup`; die „last time“-Dauer gilt in der ersten Nacht noch für den kürzeren alten Aufruf.
- `fix(coverage)`: V-175 — `backup coverage` meldet ein leeres anonymes Docker-Volume (64 Hexziffern als Name, nur Verzeichnisse, keine Datei) nicht mehr, wenn im selben Container unter seinem Pfad ein anderes Volume gemountet ist, das ein Backup-Ziel oder eine Ausnahme deckt (Fund 2026-12-20: Postgres 18 legt für `VOLUME /var/lib/postgresql` ein leeres Volume an, dessen ID bei jedem neuen Container wechselt). Liegt eine Datei darin oder ist das Volume darunter nicht gedeckt, bleibt es ein Fund. `docker inspect` liefert dafür Typ, Name und Zielpfad der Mounts mit.
- `feat(progress)`: V-171 — AIO-Aufruf (`aio-backup`, `aio-update`), `borg create` und `borg check` werden beobachtet: alle 10 Minuten wird gelesen, wie viel die Borg-Prozesse der Maschine (auch in den AIO-Containern) gelesen und geschrieben haben (`/proc/<pid>/io`), dazu bei AIO die laufenden Container und die letzte Logzeile des Mastercontainers. `axiom status` zeigt je laufendem Aufruf eine Zeile („progress aio-backup: running 1h 12m · borg read … written … · last time 5h 12m“); eine Gesamtgröße kennen weder Borg noch AIO, das „wie viel noch“ ist die Dauer desselben Aufrufs beim letzten Mal (`progress-last-<name>`). Bewegt sich 30 Minuten nichts, gibt es einen Incident `stalled-<name>` und einen Alarm, einmal je Stillstand; der Aufruf läuft weiter und wird nie abgebrochen.
- `feat(borgcheck)`: V-209 (Rest) — `axiom borg check` meldet auch bei Erfolg der schnellen Prüfung („AXIOM Borg check (quick) completed“, Stufe Info) und nennt in beiden Tiefen, was geprüft wurde („Depth: quick (repository structure only, no data read)“ bzw. „full (all data read and verified)“), „Errors: none“ und je Repository die Dauer.
- `feat(nightly)`: V-172 — Bricht der Schritt `updates` am AIO-Tor ab oder ist das AIO-Repository belegt, steht in der Zeile „Containers“ des Nachtberichts „Docker updates postponed: the AIO backup is not confirmed“ bzw. „… the AIO repository is busy, backup skipped“ (neue Tatsache `docker_postponed`), auch neben einer Container-Zusammenfassung, statt nur „no summary“ oder „no report“. Die Zahl der betroffenen Container fehlt bewusst: sie steht vor den Bildprüfungen nicht fest.

## 0.5.1 (2026-12-20)
- `feat(updates)`: V-209 (Teil) — Container-Images ohne Versionsschild erscheinen in der Nachtmeldung mit dem Bau-Datum vorher und nachher („built 2026-12-18 → 2026-12-20“); die Tatsache `container_update` hat dafür zwei neue Felder.

## 0.5.0 (2026-12-20)
- `feat(monitor)`: V-209 (Teil) — „Monitoring: recovered“ kommt nur noch als eigene Nachricht, wenn das Problem länger als einen Tag dauerte; kürzere Erholungen stehen als eine Zeile im nächsten Nachtbericht („Monitoring recovered since the last report: …“, Datei `monitor-recovered`). Der Nachtbericht nennt bei den Nextcloud-Apps jetzt die neue Version („calendar 5.0.1“).
- `feat(coverage)`: V-211 — `sudo axiom backup coverage --ignore /PFAD "Grund"` trägt den Ausschluss in `/etc/axiom/coverage-ignore.list` ein (mit denselben Prüfungen wie beim Lesen; ein schon eingetragener Pfad bleibt unverändert)
- `fix(apps)`: V-210 — „All apps are up-to-date or no updates could be found“ gilt als leere Liste (der Schritt brach 2026-12-20 20:44 als „unknown format“ ab); ein wirklich unbekannter Text steht jetzt mit den ersten 200 Zeichen in der Meldung; ersetzt die Sonderregel „Text ohne bekannte Zeile = Formatfehler“ durch eine Liste bekannter Ausgaben. Außerdem wartet `docker compose down` bis zu 300 s je Container (vorher 120 s), das Limit des Aufrufs ist 10 min
- `refactor(cli)`: V-208 — cli.rs ist in dispatch.rs (Befehlswege) und jobs.rs (Tabelle der Alarm-Befehle, gegen die Hilfe geprüft) geteilt; der Root-Wrapper steht einmal (with_root/finish); Verhalten unverändert. Bewusst nicht umgesetzt: eine einzige Tabelle für alle Wörter und Handler (Slice-Muster mit Zusatzprüfungen lassen sich nicht ohne Verhaltensrisiko in Daten gießen)
- `feat(nightly)`: V-203 — der Nachtlauf wertet den Endzustand an einer Stelle aus (Marker, Wiederherstellungsliste, bestätigtes Backup und AIO-Backup); ersetzt den Sondertext „Marker bleibt liegen“ der Fehler-Meldung, eine Nacht mit Exit 0 überall aber unbestätigtem Zustand ist jetzt ein Alarm
- `feat(nightly)`: „Verschoben“ (laufende volle Prüfung des Repositorys) ist ein eigener Status mit Zähler statt „ok“: `StepResult.postponed` zählt die Nächte in Folge (`streak`-Schlüssel `postponed-<Schritt>`), der Nachtbericht zeigt `⏸ backup postponed (night N)` (vorher fiel die ganze Schrittzeile auf den Rohtext zurück), ein verschobener Neustart gilt nicht mehr als bestätigt. Eine zweite Nacht ohne Sicherung (`backup`, `aio-backup`) ist ein Alarm, bei den übrigen Schritten ab der dritten. Die Zählung ist nur für Nachtschritte; der Wochenjob `apps` zählt über `apps-deferred` aus V-186 weiter in Läufen (V-204).
- `refactor(marker)`: Der Laufmarker hat drei Status: `running`, `needs-recovery`, `done`. Wie ein Lauf endete, steht im neuen Feld `cause` (`incomplete`, `failed`, `interrupted`); `done` ersetzt `failed-recovered`. Marker im alten Format werden beim Lesen übersetzt (Test `a_marker_of_the_old_format_is_read_as_status_and_cause`). `last-interrupted-run` entfällt: die Wiederherstellung löscht den Marker, nennt seinen Inhalt im Protokoll und im Verlauf (`marker`) und räumt eine alte Datei auf; `axiom status` zeigt nur den aktiven Marker. Die Tabellentests aus V-206 laufen unverändert in ihrer Aussage; Eintrag in `DECISIONS.md` (V-207).
- `test(marker)`: Tabellentest der Marker-Wege. `recovery::tests::every_marker_way_ends_in_a_cleared_marker_or_a_way_back_and_a_message` geht alle Marker-Status (running, incomplete, failed, failed-recovered, interrupted) in einer gesunden und einer kaputten Welt durch (Nachtschritt und Handlauf) und prüft je Zeile: Archiv, „Nacht hat sich selbst gemeldet“, Meldung in der richtigen Stufe, und dass entweder nichts übrig bleibt und die Folgeschritte der Nacht beginnen dürfen, oder der Marker bleibt und der nächste Lauf abgewiesen wird (der Weg zurück ist die nächste Wiederherstellung). `state::tests::every_ending_leaves_a_marker_with_a_defined_way_back` deckt die Seite der Enden ab. Die Regel steht im Kommentar des Tests; eine neue Zeile ohne Weg zurück lässt ihn scheitern (V-206).
- `refactor(marker)`: Ob ein gescheiterter Lauf etwas zu reparieren hinterlässt (`RunFailure.safe`), wird dort, wo der Zustand erfragbar ist, aus der Wirklichkeit gelesen statt von der scheiternden Stelle gesetzt: im Neustart-Lauf nach der Wiederherstellung (alles wieder oben und AIO läuft; die Abbrüche meldeten „restored“ und setzten trotzdem `failed`), beim AIO-Tor der Updates (läuft AIO wieder), nach einem CrowdSec-Fehler (AIO läuft und das System ist gesund) und nach einem Container-Rückbau (alles zurückgedreht und gesund). Geprüft und mit Begründung beim alten Wert belassen: Apt-Stufe (halber Paketzustand lässt sich nicht fragen), Gesundheit während der AIO-Sicherung und Endpunktprüfung (der Befund ist selbst der unsichere Zustand), `backup` (führt den Stopp-Zustand mit) und alle `safe: true` vor dem Marker (V-205).
- `feat(selfupdate)`: Releases sind signiert: `axiom self-update` prüft zusätzlich zur SHA-256 eine Ed25519-Signatur (`axiom-<arch>.sig`, roh, 64 Byte) gegen den Schlüssel in `release-key.pub`, der im Binary steckt; ohne Schlüssel oder bei falscher Signatur wird nichts installiert, `--build` bleibt möglich. Der Release-Workflow signiert mit dem Geheimnis `AXIOM_SIGNING_KEY` der Umgebung `release` (Pflichtprüfer einstellbar). Neue direkte Abhängigkeit `ring` (steckt über `rustls` schon im Baum), Eintrag in `DECISIONS.md`. Einmalige Einrichtung des Schlüssels: `docs/betrieb.md`, „Release-Schlüssel einrichten“; bis dahin ist `release-key.pub` leer (V-193).
- `feat(nightly)`: Jeder Nachtschritt außer der Sicherung hat eine Gesamtfrist (Wiederherstellung 4 h, Abruf 3 h, AIO-Sicherung 8 h, Timeshift 3 h, Updates 8 h, Apps 4 h, Neustart 3 h). Danach bekommt der Schritt `SIGTERM` und 30 Minuten zum Aufräumen, dann `SIGKILL`; die Folgeschritte laufen, der Lauf nennt die überschrittene Frist im Log. Die Sicherung behält die Borg-Fristen ihrer Einzelbefehle (`BACKUP_*_LIMIT_HOURS`, je bis 72 h), weil eine feste Obergrenze sonst eine gültige Einstellung kappen würde. Die doppelten Konstanten `STEP_GRACE` und `STEP_STOP_GRACE` sind zu `STEP_STOP_GRACE` zusammengeführt (V-195).
- `feat(notify)`: Dritte, unabhängige Meldestufe: Hat weder Matrix noch Mail einen Alarm zugestellt, geht er per `POST` an ein ntfy-Thema (`NTFY_URL`, optional `NTFY_TOKEN`; nur Alarme, Kanal `push`). Ohne die Einstellung bleibt es bei der Datei `undelivered`. Außerdem bleibt „Matrix gestoppt“ nach einer gescheiterten Wiederherstellung nur für den einen Alarm gesetzt und gilt nicht mehr für den Rest des Prozesses (V-194).
- `fix(services)`: `docker compose down` bekommt `--timeout 120`; bisher galt die Compose-Standardfrist von 10 s für jeden Dienst ohne `stop_grace_period`, sodass eine Datenbank vor der Sicherung per `SIGKILL` enden konnte. `down` kehrt zurück, sobald die Container stehen, die längere Frist kostet also nichts. Gilt auch, wo der Reboot die Projekte stoppt. Abweichung vom Vorschlag: statt eines Prüfpunkts in `backup coverage` die Frist direkt gesetzt, das behebt die Ursache für alle Dienste; sie überschreibt ein größeres `stop_grace_period` (V-191).
- `feat(updates)`: Hält eine Entfernung ohne Ersatz den apt-Plan zurück, werden die Sicherheitspakete des Plans (Archiv `…-security`) gesondert simuliert und, wenn das ohne Entfernung und ohne Docker-Pakete geht, mit `apt-get install --no-remove` eingespielt (Server und `axiom apt run`); der Rest wartet auf den Betreiber. Geht es nicht ohne Entfernung, kommt sofort ein Alarm „security updates held back“ statt erst nach drei Nächten (V-197).
- `fix(logs)`: Die Logrotation kürzt das Log sofort nach dem letzten Lesen (die große Kopie ist vorher gesichert), statt erst nach Komprimieren und `fsync`: Zeilen, die währenddessen geschrieben werden, kommen mit in die Generation und gehen nicht mehr verloren. Es bleibt ein Fenster von Mikrosekunden zwischen letztem Lesen und Kürzen. Umbenennen und neu Öffnen kam nicht in Frage, weil Cron in `cron.log` von außen schreibt und ein laufender Nachtlauf sein Log nicht neu öffnet (V-196).
- `ci`: Neuer Workflow `check.yml` führt bei jedem Push nach `main` (außer reinen Dokumentations-Pushes) `make check` aus, also `rustfmt`, `clippy`, die Tests und `cargo deny check`; bisher liefen `clippy` und die Tests erst im Release und `deny.toml` nirgends in der CI (V-198). Der Workflow ist noch nicht auf GitHub gelaufen.
- `fix(restore)`: Ein gescheitertes `restore get` entfernt ein leeres Zielverzeichnis wieder, sodass der zweite Versuch nicht mit „exists already“ abbricht; bleibt etwas darin, sagt die Meldung, dass das Verzeichnis zu löschen oder ein neues zu wählen ist. Findet Borg (Status 1) nur einen Teil der Pfade, nennt `restore get` die wiederhergestellten und die nicht gefundenen getrennt; ist keiner im Archiv, ist es ein Fehler (V-202).
- `fix(aio)`: Die Fehlersuche im Log des AIO-Borg-Containers überspringt die Dateizeilen von `--list` (`A /…`, `M /…`, …): ein Dateiname mit „failed“ oder „could not“ macht eine erfolgreiche Sicherung nicht mehr zum Fehler und sperrt nicht mehr die Nacht (V-192). Die Statuszeile `E` (nicht lesbare Datei) und die Meldungen von Borg zählen weiter.
- `feat(updates)`: Das Tor vor den Updates nennt die fehlgeschlagenen systemd-Units im Fehler („one or more systemd units are failed: x.service“), und `[updates] ignore_units = [...]` in `config.toml` nimmt Units aus, die die Updates nicht aufhalten sollen; ist der Zustand „degraded“ nur durch solche Units verursacht, gilt er als in Ordnung. Alle anderen Units, `unhealthy` und `restarting` bleiben kritisch (V-199).
- `fix(updates)`: Der Rollback nach fehlgeschlagenen Prüfungen setzt auch Container zurück, die nach dem Update fehlen (das neue Image ließ sich nicht erstellen, Portkonflikt): sie werden mit dem `candidate`-Image neu erstellt. Antwortet Docker nicht, bleibt alles unberührt (V-200).
- `fix(monitor)`: Bei laufendem Lauf, „AIO beschäftigt/Restore“ und in der Karenz nach der Wartung schweigt der Monitor nicht mehr völlig: Platz, Einhängepunkte, RAID, SMART/Health, systemd, Tick und Meldekette werden weiter geprüft, nur die von den gestoppten Diensten abhängigen Prüfungen (Docker, Container, Stacks, Sicherungen, Last, Erreichbarkeit/TLS, Upstream) bleiben still. Halt des Betreibers und Karenz nach dem Boot schweigen weiter ganz (V-189). Erreichbarkeit und TLS bleiben in dieser Zeit bewusst still, weil Caddy und Nextcloud genau die Dienste sind, die eine Sicherung stoppt.
- `fix(alerts)`: Wöchentliche Jobs eskalieren: `streak` führt ein Fenster je Schlüssel (`apps-deferred` 8 Tage, zählt Wochen); die zurückgestellten Nextcloud-App-Updates sind ab der dritten Woche in Folge ein Alarm, ein nicht zurückgestellter Lauf setzt den Zähler zurück, und der Monitor meldet `apps:deferred` solange die Serie läuft (V-186).
- `fix(nightly)`: Eine Nacht mit gescheiterten Schritten und anschließendem Neustart meldet die Fehlschläge sofort als Alarm („… failed step(s); a reboot is pending“), nicht nur in der Info-Meldung vor dem Neustart. `reboot-pending` setzt nur noch ein Reboot-Schritt mit Exit 0; ein gescheiterter `systemctl reboot` mit übrig gebliebenem Marker ist ein Fehlschlag, und der Alarm nennt den Marker. Der Alarm „planned reboot did not happen“ enthält die Zusammenfassung der Nacht (V-190).
- `fix(alerts)`: Der Alarm „AXIOM boot recovery is incomplete“ wird nur dann zur Info, wenn die Recovery selbst den Marker einer gescheiterten, selbst berichtenden Nacht archiviert hat; ein altes `last-interrupted-run` zählt nicht mehr. Info und Alarm haben eigene Flags, die zugestellte Info unterdrückt einen späteren Alarm für denselben Vorfall nicht mehr (V-185).
- `fix(updates)`: Scheitert der AIO-Sicherungsschritt, läuft AIO danach aber wieder (gesund oder gestartet), endet der Laufmarker als `failed-recovered` statt `failed`; `updates`, `apps` und `reboot` derselben Nacht werden nicht mehr mit „unfinished AXIOM run exists“ abgewiesen (V-184).
- `fix(restore)`: `axiom restore files` bricht mit einer Meldung ab, wenn Borgs Antwort gekappt wurde (über 16 MiB), statt bei einer Suche in der gekappten Liste „nicht enthalten“ zu melden (V-201).
- `fix(updates)`: Findet die Container-Prüfung nach dem Docker-Update zu einer Compose-Datei keinen Container (andere Pfadschreibweise, Symlink), meldet AXIOM das als Alarm statt es als gesund durchgehen zu lassen (V-188).
- `fix(alerts)`: Scheitert die Recovery nach einem Nachtlauf, der selbst gescheitert war und berichtet hat, geht „AXIOM boot recovery is incomplete“ nur in den stillen Info-Raum; nach einem unterbrochenen Lauf bleibt es ein Alarm. Die Monitor-Meldung bleibt, sie meldet, was weiter ausfällt (V-183; Vorfall 2026-12-20: drei Meldungen für eine Ursache).

## 0.4.5 (2026-12-20)

- `fix(aio)`: Nach dem ersten AIO-Aufruf (nur Sicherung, ohne `AUTOMATIC_UPDATES`, seit V-170) startet AXIOM die Container selbst, wenn AIO sie gestoppt lässt (`START_CONTAINERS`, ohne Updates); ebenso nach einem gescheiterten AIO-Schritt. Bisher blieb Nextcloud nach der bestätigten Sicherung aus und der Nachtlauf lief ohne AIO weiter (V-176; Vorfall 2026-12-20: Nextcloud stundenlang aus, `updates`, `apps` und `reboot` verweigert).
- `fix(recovery)`: Eine nicht verifizierte Recovery behält ihren Laufmarker, damit der nächste Prüflauf es erneut versucht; bisher löschte sie ihn und meldete danach „nothing to recover“. Ein von Hand gestartetes `axiom boot recover` bekommt ein neues Versuchsbudget (V-177; Vorfall 2026-12-20 08:03).
- `feat(cli)`: `axiom start|stop aio|services|all` (auch `axiom aio start|stop`) schaltet von Hand ein und aus, unter der Wartungssperre; `stop` hält den Monitor 60 Minuten an, `start` hebt das wieder auf (V-178).
- `fix(monitor)`: Ein gestoppter AIO-Kern alarmiert nach 15 Minuten, ohne Karenz und Schwelle; bisher dauerte es mit Karenz und Schwelle mehr als eine Stunde, im Vorfall 2026-12-20 gar nicht (V-179).
- `fix(recovery)`: Der AIO-Start der Recovery braucht nur die Wartungssperre und wartet nicht mehr an der Repository-Sperre von `aio-borg`, die der `borg check` halten kann (V-180).
- `feat(aio)`: Dauert die AIO-Sicherung mindestens zwei Stunden bei weniger als 2 % neuen Daten, meldet AXIOM „AIO backup read everything again“ (Borg hat alles neu eingelesen, etwa nach dem Umbenennen des Repository-Ordners); Runbook-Zeile in `docs/betrieb.md` (V-182).
- `fix(status)`: Eine abgelaufene Pause steht in `axiom status` nicht mehr als „paused until …“ (Vorfall 2026-12-20: „nightly: paused until 2026-12-19 16:40“ am Morgen danach).

## 0.4.4 (2026-12-20)

- `fix(updates)`: Blockiert das AIO-Tor den Schritt `updates` oder wartet der apt-Plan, laufen die Container-Prüfung und der Bericht trotzdem: Container, die der Neustart nach der Sicherung schon mit den gezogenen Images gestartet hat, wurden bisher weder geprüft noch zurückgesetzt noch im Nachtbericht genannt (V-174; Vorfall 2026-12-20: Immich lief nach dem Neustart ungeprüft mit neuem Image, ohne Sicherung des Tages).
- `feat(report)`: Der Nachtbericht nennt bei jedem von AIO aktualisierten Container die Version (`alt → neu`, aus dem Label `org.opencontainers.image.version`); hat das Image kein Label, stehen die Image-IDs davor und danach (V-173; Betreiber 2026-12-20: der Bericht muss die einzelnen Versionen zeigen).
- `fix(monitor)`: Eine Erinnerung nennt unter „Other open problems“ kein Problem mehr, das im selben Lauf als erledigt gemeldet wird (Vorfall 2026-12-20 03:50: die Mail zählte die Immich-Container und „run duration“ als offen auf, die der Monitor im selben Lauf als wiederhergestellt sah).

## 0.4.3 (2026-12-20)

- `fix(alerts)`: Die Sicherheitsleine („a job failed without an alert“) ist abgestuft: bei `nightly`, `backup`, `aio`, `borg`, `timeshift`, `updates` und `reboot` bleibt es sofort ein Alarm, bei allen anderen ist der erste Tag eine Info und erst der zweite in Folge ein Alarm (V-166).
- `fix(aio)`: Ein vom AIO angekündigtes Mastercontainer-Update legt keine Beweisdatei und keinen Incident mehr an, solange das Warten auf den Ersatz-Container gelingt; sie entstehen erst, wenn es danach scheitert (V-167).
- `fix(aio)`: Scheitert der Borg-Container von AIO, nennt der Alarm seine letzten Logzeilen (ohne Pfade), zum Beispiel „Did not find borg.config file in the mastercontainer volume“ (V-168).
- `fix(report)`: Der Nachtbericht nennt auch nach gescheitertem AIO-Backup die neue Nextcloud-Version, und die Zeile „Containers“ behauptet nicht mehr, die Container seien vielleicht nicht aktualisiert worden, wenn AIO sie aktualisiert hat (V-169; Vorfall 2026-12-20).
- `fix(aio)`: Der erste Aufruf des AIO-Skripts sichert nur (ohne `AUTOMATIC_UPDATES`); der Aufruf, der die Container aktualisiert, folgt erst nach bestätigter Sicherung. AIO aktualisierte sonst seine Container auch nach einer gescheiterten Sicherung (V-170; Vorfall 2026-12-20: `borg.config` fehlte). Der zweite Aufruf sichert noch einmal, kurz, weil Borg unveränderte Daten findet.

## 0.4.2 (2026-12-20)

- `fix(backup)`: Heißt ein Dienst der `services.toml` selbst `rest`, bekommen die Pfade ohne Dienst (zum Beispiel der GitHub-Spiegel, der zur Laufzeit als Ziel dazukommt) kein zweites Archiv `...-rest`, sondern gehören zu diesem: Borg verweigerte das doppelte Archiv („already exists“, Status 2) und der Nachtschritt `backup` scheiterte, nachdem alle anderen Archive fertig waren (Vorfall 2026-12-20).
- `fix(alerts)`: „a job failed without an alert“ kommt nicht mehr, wenn ein Job nur wegen eines laufenden anderen nicht startet: ein zweiter `nightly` während der Nacht und jeder durch die Wartungssperre aufgeschobene Lauf (Backup, Updates, Apps, AIO) sind keine Störung (V-159; Vorfall 2026-12-20).

## 0.4.1 (2026-12-20)

- `fix(monitor)`: Auch die Stille des Monitors endet bei einem langen Lauf nicht mehr nach der Grenze, solange `borg` noch liest (V-165): die Dienste der gerade gesicherten Gruppe stehen absichtlich, sie melden sich nicht mehr als „container is not running“, „stack“ oder „HTTP 502“ (Vorfall 2026-12-20: Immich während der Sicherung von 350–400 GB).
- `fix(monitor)`: „run duration“ alarmiert nicht mehr, nur weil ein Lauf lang ist (V-165): solange ein `borg`-Prozess noch liest (sein Lesezähler wächst), gilt der Lauf als gesund; Alarm bei 30 Minuten Stillstand oder nach 12 Stunden. Die Standardgrenze ist großzügiger: Faktor 3 statt 2 und 120 statt 60 Minuten Reserve (`NIGHTLY_RUNTIME_WARN_FACTOR`, `NIGHTLY_RUNTIME_WARN_MARGIN_MINUTES`).

## 0.4.0 (2026-12-20)

- `feat(alerts)`: Ein unterdrückter Alarm steht mit dem Zähler („N suppressed in the last day“) im Nachtbericht (V-164).

- `fix(alerts)`: Timeshift-Fehlschlag und verweigerter Offsite-Pull alarmieren erst in der zweiten Nacht in Folge (V-157).
- `fix(backup)`: Während einer Vollprüfung des Repositorys wartet auch der Offsite-Pull des Pi, `axiom aio backup` von Hand und eine zweite `axiom borg check` ohne Alarm (V-150).
- `feat(backup)`: `axiom backup coverage` und die wöchentliche Monitor-Prüfung `backup:coverage` nennen jeden Pfad laufender Dienste (Mounts der Container, Compose-Verzeichnisse, Einhängepunkte unter `/srv` und des RAID), der in keinem Sicherungsziel liegt; bewusst Ausgeschlossenes steht mit Begründung in `/etc/axiom/coverage-ignore.list`; die Container von Nextcloud AIO gehören zur AIO-Sicherung (V-162).
- `fix(offsite)`: Der Export-Ordner `/srv/axiom-offsite-export/<Ordner>` wird vor der Sitzung selbst angelegt (root, 0700), wenn `/srv` und das Export-Verzeichnis in Ordnung sind; nach dem Umbenennen des Repository-Ordners verweigert der Server den Pull nicht mehr (V-161).
- `fix(dryrun)`: `backup run --dry-run` (und `nightly --dry-run`) zeigt mit `services.toml` den Plan des echten Laufs: je Gruppe, was gestoppt wird, welche Archive mit welchen Pfaden entstehen (auch `rest` und ausgenommene Pfade) und was wieder gestartet wird, statt „alles stoppen, ein `borg create`“ (V-155).
- `feat(nightly)`: die AIO-Sicherung ist ein eigener Nachtschritt `aio-backup` (`axiom aio backup`, zwischen `backup` und `timeshift`), damit ein Hänger dort weder die Updates noch die AXIOM-Sicherung mit anhält (V-151). `updates run` nutzt die heutige Bestätigung und wiederholt die AIO-Sicherung innerhalb des Nachtlaufs nicht (ein Docker-Plan wartet dann auf die nächste Nacht); von Hand gestartet verhält es sich wie bisher.
- `feat(borg)`: eine laufende Vollprüfung (`--verify-data`) hält das Repository nicht mehr gegen alles andere (V-150): sie meldet Start und Ende einmal in den Info-Raum, die Nachtschritte `backup`, `updates`, `apps` und `reboot` und `backup run` warten still („postponed“, kein Fehler, kein Alarm), der Monitor zählt ihre Dauer nicht als Alter der Sicherungen. Hält ein Fremdprozess das Repository (Borg-Sperre und laufender `borg`), wartet `backup run` ebenso: Info beim ersten Mal, Erinnerung nach 6 h, Alarm nach 24 h.
- `fix(alerts)`: weniger und ehrlichere Alarme (V-157, V-159, V-160, V-163). Die Sicherheitsleine („a job failed without an alert“) meldet keinen bekannten Wiederholungsfehler mehr (GitHub-Spiegel, Previews unterhalb der Schwelle). Selbstauflösende Ereignisse (aufgeschobene Updates, Reboots, App-Updates, AIO-Neustart; Backup und Apt mit Warnungen) sind beim ersten Mal Info und erst die dritte Nacht in Folge ein Alarm (`streak`); dieselbe Meldung geht höchstens einmal je 24 h hinaus (`alert-damping`); `res load` alarmiert nur, wenn der Rechner leidet; ein Alarm nach einem Stopp-Signal heißt „interrupted“ und nennt den Zustand. Folgeprobleme eines offenen „Nachtlauf überfällig“ (Backup-Alter, AIO, Timeshift, Archive, Borg-Prüfung) melden sich nicht einzeln und stehen in `axiom monitor status` unter der Ursache; das Alter der Archive und der AIO-Sicherung zählt eine Pause des Nachtlaufs jetzt mit.
- `fix(signals)`: ein Abbruch durch Strg+C oder SIGTERM während eines Werkzeugaufrufs wurde an 17 Stellen zu einem vorgetäuschten „Status 127 / could not run“ und löste Vorfall und Alarm aus (V-156, V-158). Ein Abbruch endet jetzt als `interrupted` (Exit 128 plus Signal): gemeinsame Hilfsfunktion `exec::run_or_stop`, kein Vorfall und keine Beweisdatei nach einer Stop-Anforderung, `axiom borg check` behält sein früheres Ergebnis und alarmiert nicht. Ein Test verbietet neues `Output::exited(127` außerhalb von `exec.rs`.
- `fix(recovery)`: ein gespeicherter Wiederherstellungsplan wird nicht mehr verworfen, wenn sich die Liste der verwalteten Compose-Dateien seit dem Lauf geändert hat; bleibt eine Datei übrig, wird nur der Plan der noch verwalteten Dateien wiederhergestellt, nicht mehr verwaltete werden im Protokoll genannt (V-154).
- `refactor`: die Werkzeuglisten der Probeläufe und der echten Befehle sind eine Liste (`dryrun::Command::tools`); `registry::LOCKS` nennt jetzt alle Sperren (`dyndns`, `previews`, `offsite-session`, Pi: `offsite-pull`, `offsite-scrub`, `offsite-disk-check`), ein Test prüft das gegen den Code (V-154).

- `chore(setup)`: die Standard-Ausschlussliste des Timeshift-Schnappschusses nennt `/opt/axiom/**` nicht mehr (den Ordner gibt es seit dem Rust-Umstieg nicht mehr). Bereits angelegte Listen bleiben unverändert.

## 0.3.1 (2026-12-19)

- `fix(borg)`: nach dem Umbenennen des Repository-Ordners fragte Borg „Repository was previously located at …, continue?“ und brach ohne Antwort ab (Wiederherstellung, Prüfung, Backup). AXIOM setzt jetzt `BORG_RELOCATED_REPO_ACCESS_IS_OK=yes` für seine Borg-Aufrufe; das Umbenennen ist ein dokumentierter Vorgang (V-132).
- `docs`: Änderungen zu 0.3.0 siehe unten; die Umstiegsschritte in `docs/betrieb.md` gelten unverändert.

## 0.3.0 (2026-12-19)

Dieses Release fasst alles seit 0.2.6 zusammen; 0.2.7 wurde nie veröffentlicht, seine Änderungen stehen hier mit. **Es enthält einen Bruch in der Konfiguration (ein Borg-Repository statt zwei): bitte zuerst „Beim Umstieg“ lesen.**

### Überblick

- **Ein Borg-Repository statt zwei.** AXIOM und AIO schreiben in dasselbe Repository; der Altbetrieb mit `manual-borg` ist gestrichen. AIOs eigenes Aufräumen schaltet `BORG_APPEND_ONLY=true` ab, AXIOM räumt allein auf.
- **Dienstweises Backup.** Eine Definition der Dienste (`services.toml`) steuert Sicherungsziele und Startreihenfolge; jeder Dienst wird einzeln gestoppt, gesichert und wieder gestartet, mit eigenem Archiv. Ein Fehler bei einem Dienst hält die anderen nicht mehr auf.
- **Sicherungsstände als Einheit.** Alle Archive eines Laufs (AXIOM und AIO, auch AIOs Zusatzarchive) werden gemeinsam aufbewahrt oder gelöscht; `axiom restore mount` zeigt einen ganzen Stand als einen Dateibaum.
- **Nachvollziehbare Container- und AIO-Updates.** Ohne bestätigtes Backup von heute ändert sich kein Container; jede Änderung wird erkannt, mit Namen und Versionen gemeldet und hat einen Rückweg.
- **Versionsüberwachung für alles Selbstgebaute** (`versions.d`): neueste gegen laufende Version, auch für Immich, Synapse, Element, LiveKit, PostgreSQL und Debian, mit einem Auszug der Release-Notes in der Meldung.
- **Gesteuerte zweite Kopie auf dem Pi.** Der Pi fragt kurz beim Server an und zieht nur, wenn etwas Neues da ist und nichts gerade das Repository braucht.
- **Alarme mit Beweisdatei.** Jede Meldung über einen Fehler nennt eine Beweisdatei und einen Vorfall mit dem Zustand der Maschine; nicht zugestellte Meldungen kommen wieder.
- **Der Monitor läuft auf jeder Rolle** und übernimmt die Gesundheits- und Plattenprüfung; fast alle Grenzen sind einstellbar.
- **GitHub-Mirror** aller eigenen Repositories auf das Daten-RAID, im Borg-Backup mitgesichert.
- **Bedienung:** jeder Befehl kennt seine Rolle, alle Prüflisten sehen gleich aus, die Nachtmeldung ist kompakt und nennt Versionswechsel.

### Beim Umstieg (Bruch)

Die Schritte mit fertigen Befehlsblöcken stehen in `docs/betrieb.md` („Repository-Ordner umbenennen und Altbetrieb aufräumen“, „Aufbewahrung der Sicherungen“). Kurz:

1. **Server und Pi mit `sudo axiom self-update` aktualisieren.** Ein älterer Pi versteht den neuen Server weiter; die neue Version meldet dem Server ihre Version.
2. **`AIO_BORG_REPO` und `AIO_BORG_PASSPHRASE` entfallen.** Es gibt nur noch `BORG_REPO`, und das ist das Repository von AIO, in der Form `<Backup-Mount>/<Ordner>/borg`. Die alten Zeilen löschen (`axiom check` nennt sie, solange sie stehen). Ein bisheriger Betrieb mit zwei Repositorys muss vorher auf ein gemeinsames Repository umgestellt sein.
3. **`axiom restore --repo …` entfällt**, ebenso die Repository-Namen `manual-borg` in Sperren und Zustandsdateien; es gibt nur noch das Repository von AIO.
4. **`BORG_APPEND_ONLY: "true"` am AIO-Master-Container setzen**, damit AIO nichts mehr aufräumt (sonst warnt `axiom check`).
5. **Optional: den Ordner umbenennen** (z. B. `server-backup` statt `nextcloud-aio`); AXIOM liest den Ordner jetzt aus `BORG_REPO`, auch der Pi (er nimmt ihn aus dem Manifest des Servers).
6. **Nach einer Wiederherstellungsprobe und einem erfolgreichen Nachtlauf mit Pull den alten Ordner `manual-borg` auf Server und Pi entfernen.**
7. **Weitere Änderungen mit Wirkung:** Archivnamen sind jetzt `YYYYMMDD_HHMMSS-<host>[-<dienst>]` in UTC (alte Namen werden weiter erkannt). Das Datenbank-Flag (`database = true`, `database-compose.list`) entfällt und wird nur noch ignoriert; `config sync` entfernt die Zeilen. Der Job `disk-check` des Pi geht im Monitor auf (`disk-check --boot` bleibt). `unattended-upgrades` auf dem Pi schaltet der Betreiber selbst ab (`sudo systemctl disable --now apt-daily-upgrade.timer`). Die Ereignisart `wtc` heißt `ctu`; alte Ereignisse werden beim Öffnen des Archivs umbenannt.

### Backup und Wiederherstellung

- **Ein Repository** (V-122): `BORG_REPO` ist das Repository von AIO, `AIO_BORG_REPO`/`AIO_BORG_PASSPHRASE` entfallen. Sicherung, Prüfung, Offsite, Pi, Monitor und Status kennen nur noch dieses Repository; `BORG_REPO` muss `<Backup-Mount>/<Ordner>/borg` sein. Die Restore-Stichprobe der Borg-Prüfung nimmt reihum das neueste Archiv je Reihe (Dienste, AIO) statt immer das neueste des Repositorys.
- **Eine Definition der Dienste** (V-134, V-140): `/etc/axiom/services.toml` (oder `[[service]]` in `config.toml`) ist die einzige Quelle; Sicherungsziele (`backup.targets`) und die Startreihenfolge der Compose-Dateien folgen daraus (ein Dienst startet nach denen, die er braucht), eine zweite Definition in `config.toml` neben `services.toml` ist ein Fehler. Der Entwurf steht in `ARCHITECTURE.md`.
- **Je Dienst stoppen, sichern, starten** (V-123 A): ein Archiv je Dienst; `needs` stoppt Dienste gemeinsam, jeder behält sein Archiv; was kein Dienst besitzt, kommt als `rest` ohne Stopp.
- **Ein Fehler eines Dienstes hält die anderen nicht auf** (V-149): scheitert `borg create` für einen Dienst kritisch, werden seine Dienste wieder gestartet und die übrigen Gruppen trotzdem gesichert; am Ende meldet der Lauf den Fehler und überspringt Prune und Compact. Antwortet das Repository danach nicht mehr, endet die Nacht sofort, damit nichts umsonst gestoppt wird.
- **Archivnamen wie bei AIO** (V-146): `YYYYMMDD_HHMMSS-<host>[-<dienst>]` in UTC; alte Namen (`<host>-YYYY-MM-DD_HH-MM`) werden bei Aufbewahrung und Prüfung weiter erkannt.
- **Aufbewahrung je Sicherungsstand** (V-141): alle Archive eines Laufs bleiben oder gehen gemeinsam. Die Regel (30 Tage, 6 Monate) gilt auch für AIOs Archive, einschließlich `-additional-docker-volumes` und `-additional-host-mounts`; fremde Archive bleiben unberührt. Einstellbar mit `BACKUP_KEEP_DAILY` und `BACKUP_KEEP_MONTHLY`. Danach läuft `borg compact`.
- **Zeitgrenzen einstellbar:** `BACKUP_CREATE_LIMIT_HOURS`, `BACKUP_PRUNE_LIMIT_HOURS`, `BACKUP_COMPACT_LIMIT_HOURS` (V-119).
- **Das Manifest `last-backup-archives`** hält fest, wann jedes erwartete Archiv zuletzt gesichert wurde; fehlt eines nach dem Lauf, entsteht ein Vorfall, und der Monitor meldet `backup:archives`. Ein Archiv ohne eine einzige Datei wird als Vorfall gemeldet (V-140).
- **Der Plan der Dienste** (`backup-services`, V-143) hält je Compose-Datei fest, wie weit sie ist (`found`, `stopping`, `stopped`, `starting`, `started`), vor und nach der Aktion; die Boot-Recovery startet nur, was nicht als `started` bestätigt ist, und prüft alles, bevor der Plan fällt.
- **Wiederherstellen:** `axiom restore list | files ARCHIVE [TEXT] | get ARCHIVE PFAD... --to NEUESVERZEICHNIS` (V-104, nur Server) wählt einen Stand (`latest` gilt), sucht Pfade und holt einzelne Dateien zurück; es wird nur gelesen (geteilte Repositorysperre) und nur in ein neues Verzeichnis geschrieben, Pfade mit `..` und Optionen als Namen werden abgelehnt.
- **Ansicht eines ganzen Stands:** `axiom restore mount TAG --to VERZ` hängt die Archive eines Sicherungsstands als ein schreibgeschützter Baum unter den Originalpfaden ein, `axiom restore umount VERZ` löst ihn wieder (V-139). Ein stehen gebliebener Borg-Mount wird gemeldet (`backup:restore-mount`).
- **GitHub-Mirror** (V-144): `axiom github-mirror run|status`, ein stündlicher Job des Takts (nur `service-node`): spiegelt alle eigenen GitHub-Repos (`affiliation=owner`) als `git clone --mirror` auf das Daten-RAID. Das Token liegt in einer Datei und wird über einen Credential-Helper gegeben, der Job läuft nur bei eingehängtem Mount, ein fehlgeschlagenes Repo stoppt die anderen nicht, Alarm nur beim Wechsel auf Fehler. Der Mirror-Ordner kommt automatisch ins Borg-Backup, solange kein Sicherungsziel ihn schon deckt.

### AIO

- **`BORG_APPEND_ONLY=true` am Master-Container** (V-142): AIO legt dann nur noch Archive an, kein Prune und kein Compact; AXIOM räumt allein auf. `axiom check` erkennt die Variable und warnt nur noch, wenn sie fehlt und AIOs Standardregel weniger behält als AXIOMs Regel.
- **Marker „AIO-Backup bestätigt“** (V-145): wird gesetzt, sobald Borg-Container und Protokoll die Sicherung bestätigen; ob AIO danach gesund wird, ist ein eigener Befund und lässt den Marker unberührt.
- **Auf `unhealthy` warten** (V-135): nach AIO-Start, AIO-Backup und AIO-Update wartet AXIOM bis zu einer Stunde (Nachtmeldung und Protokoll nennen die Dauer), statt sofort abzubrechen; solange AIO `unhealthy` ist, wird auch der Neustart verschoben.
- **Updates in einer abgebrochenen Nacht bleiben nicht mehr unbemerkt** (V-136): am 2026-12-18 blieben ein Nextcloud-Update (auf 35.0.4) und neu erstellte Container ungemeldet und ohne Rückweg. AXIOM merkt sich Nextcloud-Version und Image jedes AIO-Containers in `aio-record` und vergleicht bei jedem Lauf damit, auch im Fehlerpfad; `updates pull` wertet den Merkzettel einer unfertigen Nacht aus (Namen, `:previous`, Meldung), bevor er ihn löscht.

### Offsite und Raspberry Pi

- **Kurzer Takt statt Dauerverbindung** (V-125): `storage pull` fragt unbeaufsichtigt zuerst den Server (`axiom-state`: läuft ein Lauf, welche Sicherung steht bereit) und endet sofort, wenn ein Lauf aktiv ist oder nichts Neues da ist; so genügt ein Takt wie `every 15m`. An einem Terminal und gegenüber einem älteren Server zieht er wie bisher.
- **Sitzungen, die Platz machen** (V-120): eine Offsite-Sitzung läuft, bis sie fertig ist oder jemand das Repository braucht. Wer es exklusiv braucht (Nachtlauf, Sicherung, AIO-Backup, Prüfung), meldet das an und wartet bis zu zwei Minuten; die Sitzung hält an, gibt Mounts und Sperren frei und meldet „offsite session paused“. Der Pi behält die Teilübertragung, setzt beim nächsten Pull fort und löst keinen Alarm aus; dasselbe gilt für `OFFSITE_MAX_SESSION_SECONDS`.
- **Ordner des Repositorys** (V-132): der Ordner (`<Backup-Mount>/<Ordner>/borg`) kommt aus `BORG_REPO`; der Offsite-Export nutzt ihn, das Manifest meldet ihn (`aio_folder`), der Pi liest ihn von dort.
- **Nur Alarme vom Pi:** der Pi sendet keine eigenen Erfolgsmeldungen mehr; die Nachtmeldung des Servers nennt den Stand der zweiten Kopie („Offsite ✔ (pull served 22 h ago)“, bei Verspätung ⚠, nach fehlgeschlagener Sitzung ✖).
- **Der Pi nennt seine Version** (V-102): `axiom-hello VERSION` ist ein Zeilenbefehl des erzwungenen SSH-Befehls, der keine Daten ausliefert; der Server merkt sie in `pi-version`. Weicht sie ab, steht das in `axiom status` und in der Nachtmeldung. Ein älterer Server lehnt die Anfrage ab; der Pull läuft trotzdem.
- **Fortschritt sichtbar** (V-095): `storage pull`, `scrub` und `check` melden jeden Schritt als Zeile mit Uhrzeit (Sperre, Platte, Übertragung mit Zahlen, Manifest, Snapshot, Ergebnis); an einem Terminal zeigt `storage pull` den laufenden Fortschritt (Bytes, Dateien, Rate), ohne Terminal bleibt die Ausgabe schlicht.
- **`axiom storage pull --dry-run`** (V-071): prüft Platte und Btrfs-Aufbau, Schlüssel und ob der Server per SSH antwortet (ohne Sitzung, nichts wird ausgeliefert) und zeigt den Aufbewahrungsplan; keine Übertragung, kein Snapshot, kein Zustand, keine Meldung.
- **Einstellbar** (V-119): die Verbindung des Pi zum Server (`OFFSITE_TARGET`, `OFFSITE_PORT`, `OFFSITE_KEY`, `PULL_LIMIT_HOURS`, `PULL_IDLE_MINUTES`; Standards wie bisher) und die Aufbewahrung des Pi (`PULL_KEEP_DAILY`, `PULL_KEEP_WEEKLY`, `PULL_KEEP_MONTHLY`, `PULL_KEEP_STALE`; Standard 7/4/6/3).

### Updates und Versionen

- **Kein Container-Update ohne Backup** (V-147): ohne bestätigtes Backup von heute wird kein Container aktualisiert; schon gestartete neue Images gehen auf die alten zurück, der nächste Zug holt neu.
- **Vergleich schon beim Neustart des Backups** (V-136): der Neustart nach dem Backup vergleicht die Container mit dem Stand vor dem Pull (nur lesend, Ereignis `ctr` mit der echten Zeit); Rückweg und Meldung der Updatestufe bleiben unverändert.
- **Wiederholung bei vorübergehenden Fehlern** (V-115): `docker compose pull` und `apt-get update` werden nach 30 s, 2 min und 5 min wiederholt (Netzabbruch, DNS); Platte voll, Zugriff verweigert, unbekanntes Image und Zeitüberschreitung nicht. Auch der Abruf der neuesten Versionen wiederholt (`curl --retry 2`).
- **Versionen in der Meldung:** die Nachtmeldung nennt bei aktualisierten Containern die Version aus dem Image-Label `org.opencontainers.image.version` (alt → neu, oder nur neu), wenn das Image sie setzt. `history show` zeigt Container-Updates als Zeile „container NAME (Image, image ID) alt -> neu“; geänderte Container ohne Zusammenfassung heißen nicht mehr „no report“.
- **Installierte Versionen:** einmal am Tag hält der Monitor die tatsächlich installierte Version jeder beobachteten Software in der Historie fest (`inst`, nach einem Wechsel mit der alten Version; ein gescheitertes Lesen wird als `inst_miss` sichtbar und überschreibt nichts); die Nachtmeldung zeigt einen Wechsel als `Name alt → neu` mit hervorgehobenem neuen Stand (V-136).
- **`history show --kind`** nimmt mehrere Arten mit Komma; `--kind updates` zeigt installierte Pakete und aktualisierte Container (`--days 1` für heute, `--days 7` für die Woche).
- **`/etc/axiom/versions.d/*.toml`** (V-093): je Software eine Datei mit Quelle der neuesten Version (GitHub-Release, Atom, Docker-Hub-Tags, URL, Befehl), Quelle der laufenden Version (Container, Compose, Befehl, Logzeile, `/etc/os-release`) und Schema (`major|minor|patch|any`). Ein gemeinsamer Parser ignoriert Vorabversionen; die Abfrage läuft täglich, Befunde kommen je Monitorlauf aus dem Ist-Zustand, neue Befunde in einer Meldung, Ereignis `version_found` im Verlauf. `axiom versions [--refresh]` zeigt die Tabelle; `config sync` legt Beispiele für Immich, Synapse, Element Web, LiveKit, PostgreSQL und Debian an, ohne Abweichendes zu überschreiben; `lists validate` prüft die Dateien. Die Meldung nennt die ersten Worte der Release-Notes-Seite, die Meldungen der Versionsüberwachung gehen getrennt in den Raum `MATRIX_ROOM_VERSIONS` (ohne Angabe: Alarmraum).
- **`[[monitor.upstream]]`:** einmal täglich holt der Monitor die Release-Datei eines Projekts von GitHub und meldet eine abweichende `image:`-Zeile des beobachteten Dienstes; Abruffehler schweigen, nach drei Wochen ohne Erfolg warnt eine Meldung.
- **`axiom apt run [--dry-run]`** (V-089): der apt-Block des Updatelaufs für sich, auf beiden Rollen gleich; auf dem `storage-node` als Job `storage-apt` (Standard 06:00, Nachholen 6 h). Eine Entfernung ist erlaubt, wenn jedes entfernte Paket nur durch Pakete weicht, die derselbe Plan ersetzt (z. B. `libcamera0.7` durch `libcamera0.8`); jede andere Entfernung und Docker-Pakete halten den Lauf mit Meldung an. Kein Neustart: ist einer fällig, steht das in der Meldung.

### Überwachung, Alarme und Meldungen

- **Ein Baustein für Alarme** (V-116): `Recorder::raise` schreibt erst die Beweisdatei, dann den Vorfall mit Beweispfad und Zustand der Maschine (Last, freier Speicher, Laufzeit); die Meldung nennt beide Dateien. Angeschlossen sind AIO-Backup, Previews, Borg-Prüfung, DynDNS, Sign-ups, Apps und Tools. Eine Meldung, die niemand erhielt (kein Kanal), gilt bei DynDNS, Previews und der Dienstwiederherstellung nicht als gesendet und kommt beim nächsten Lauf wieder; Einmal-Alarme der Wiederherstellung setzen ihr Flag erst nach der Zustellung, der Monitor sendet nicht zugestellte Meldungen (`undelivered/`) erneut und meldet, solange welche warten.
- **Fehlgeschlagene Jobs:** jeder vom Takt gestartete Job speichert Zeit und Exit-Code seines letzten Laufs, der Monitor meldet fehlgeschlagene Jobs als `job:<name>`.
- **Die Gesundheitsprüfung geht im Monitor auf** (V-133): offene Befunde von `health run` (Warnung, kritisch) sind Prüfungen `health:<Schlüssel>` mit Schwelle, Erinnerung und Entwarnung des Monitors; `health run` sendet selbst nichts mehr. `health accept` gilt auch auf dem Pi (Btrfs-Werte; `storage accept` bleibt als älterer Name). Fehlt die Backup-Platte des Pi, nennt die Meldung die letzten Kernel-Zeilen.
- **Der Monitor läuft auf jeder Rolle** (V-085): Timer und Takt auch auf dem `storage-node`; die Rolle wählt die Prüfungen. Auf dem Pi: Units, Mounts und Platz von Backup-Platte und SD-Karte, Takt, letzter Pull, fehlende Platte, „Neustart steht aus“, Temperatur. Die Plattenprüfung (SMART einmal täglich, Btrfs-Zähler, Zustandsdatei für die Meldung nach dem Neustart) läuft mit der Schwellen-, Erinnerungs- und Entwarnungslogik des Monitors (`pi:smart`, `pi:smart-counters`, `pi:btrfs`); `axiom storage accept` nimmt gestiegene Zähler an.
- **`[[monitor.check]]` in `config.toml`** (V-119): schaltet eine Prüfung oder einen ganzen Bereich ab und gibt ihr eigene Schwelle und Erinnerung; die Prüfungen des Monitors selbst bleiben fest. Einstellbare Grenzen: `MONITOR_BACKUP_MAX_HOURS`, `MONITOR_TLS_MIN_DAYS`, `MONITOR_MEMORY_MIN_MB`, `MONITOR_INODE_PERCENT`.
- **Lastalarme** (V-107): `res:load` alarmiert erst, wenn die 15-Minuten-Last `LOAD_MINUTES` (Standard 30) über der Grenze von 2 je Kern lag; `axiom monitor expect-load DAUER [--reason TEXT]` markiert eine gewollte Lastphase (bis 90 Tage, endet von selbst, `expect-load off` beendet sie): darin alarmiert nur Last über der doppelten Grenze; `monitor status` zeigt die Phase.
- **Einheitliche Ausgabe** (V-099): alle Prüflisten nutzen `[ok]`/`[fail]`/`[warn]`/`[note]`, lange Namenslisten werden gekürzt (`apt`), ein unbekannter Befehl nennt sein Wort statt die ganze Übersicht zu drucken. Die Nachtmeldung hat einen kompakten Fuß (`Backup:`, `Copies:`, `Steps:`), die Dauer steht nur einmal; der Timeshift-Snapshot erscheint als Uhrzeit statt als interner Name; eine gemeinsame Borg-Zeile nennt Ziel-Repository, Gesamtgröße, neue Daten, Gesamtdauer und Zahl der Archive von AXIOM und AIO zusammen (V-127, V-128; fehlen die AIO-Werte, steht „without the AIO archive“ dabei).

### Nachtlauf und Zeitplan

- **`NIGHTLY_SKIP`** lässt die Schritte `timeshift`, `apps` und `reboot` aus; `nightly --dry-run` nennt sie als übersprungen (V-119). `axiom nightly` fragt am Terminal nach, bevor die Nacht startet (V-098).
- **Der Nachtlauf wartet auf einen laufenden Wartungslauf** höchstens bis `NIGHTLY_LATEST_START` (05:00); ein Lauf, der vor `NIGHTLY_WARN_AT` (08:00) gestartet wurde und dann noch läuft, wird gemeldet. Ein hartes Ende gibt es bewusst nicht.
- **Warten ohne Obergrenze:** eine zurückgestellte Aufgabe (`previews`, `signups`) wird jede Minute neu gestartet, bis sie laufen kann; ein neuer regulärer Slot beginnt eine frische Zurückstellung. Die Borg-Prüfung wartet auf ein belegtes Repository und auf ein beschäftigtes Nextcloud AIO, solange es dauert. Ausnahmen mit eigener Frist (Nachtlauf, AIO-Schritte des Updatelaufs) bleiben.
- **`schedule pause JOB|all [--for DAUER] [--reason TEXT]`** ist ein Wartungsblocker (V-105): ohne `--for` gilt die Pause bis `schedule resume`; Beginn und Grund stehen im Zustand und in `schedule`/`status`. Für pausierte Jobs melden Monitor und Matrix weder einen verpassten Lauf noch eine veraltete Sicherung, ein altes Snapshot oder einen überfälligen Pi-Pull; ein echter Fehlschlag alarmiert weiter. Nach `resume` wird nichts nachgeholt. Der Pi erfährt eine Pause des Servers nicht.
- **Timeshift:** `TIMESHIFT_RETRY_PAUSES` legt die Pausen zwischen den Versuchen von `timeshift --create` fest, `TIMESHIFT_CREATE_LIMIT_MINUTES` (60) begrenzt dessen Laufzeit (V-115, V-119); `axiom timeshift remove-incomplete NAME` entfernt das Verzeichnis eines abgebrochenen Laufs ohne `info.json` (V-112) – nur auf Namen, nie automatisch, verweigert bei echten Snapshots, im Btrfs-Modus und bei Mounts darunter.

### Bedienung, Rollen und Konfiguration

- **Jeder Befehl kennt seine Rolle** (V-086, V-090): die Befehlstabelle in `cli/help.rs` ist die eine Quelle für Rolle, Übersicht und `help`; ein Befehl der anderen Maschine (z. B. `timeshift` auf dem Pi) endet mit Hinweis und Exit 2, `help` zeigt nur, was zur Rolle passt. Neu geordnet: `backup check`, `backup aio [run]`, `storage check`; die alten Wörter gelten weiter. `help --all` listet alle Befehle samt älteren Namen.
- **`status`** zeigt auf beiden Maschinen „running now“ (aus den Sperren, mit Startzeit) und den Stand der zweiten Kopie (V-088, V-118): auf dem Server den zuletzt ausgelieferten Pull samt `(OVERDUE)` und das Ergebnis der letzten Offsite-Sitzung, auf dem `storage-node` letzten Pull, letzten Scrub, Backup-Platte und Snapshots; dazu die offenen Befunde der Gesundheitsprüfung. `storage pull|scrub` merken sich ihr Ergebnis in `last-pi-pull`/`last-pi-scrub`.
- **`check`** prüft zusätzlich die Listen (samt Versionsdateien), meldet unbekannte Einstellungen und übrig gebliebene Units (V-091).
- **Die Rolle wird ausdrücklich gewählt** (V-100): `axiom setup --role service-node|storage-node` (beide mit Komma), am Terminal fragt `setup` danach. Ohne `ROLES` legt `setup` nur Verzeichnisse und Dateien an, schreibt keine Units und endet mit einem Hinweis; Takt, Boot-Recovery und Zeitplan tun ohne Rolle nichts. Eine gesetzte, andere Rolle wird nie überschrieben. `setup` entfernt Units, die zu keiner Rolle der Maschine gehören (V-087).
- **`config sync` und `setup`** legen nur die Einstellungen an, die zur Rolle gehören (V-081): eine Pi-Konfiguration bleibt kurz (`STORAGE_MOUNT` statt rund 35 Dienst-Einstellungen), die Listen-Vorlage gibt es nur auf dem Server; vorhandene Zeilen bleiben unberührt.
- **Das Datenbank-Flag fällt weg** (V-094): `database = true` in `[[compose]]`, die Liste `database-compose`, die Backup-Phase `database-pull` und der Fall `container_database` entfallen; `updates pull` zieht die Images aller verwalteten Projekte ohnehin vor dem Backup. Das Flag wird noch gelesen und ignoriert (`check` warnt), `config migrate` verschiebt `database-compose.list` nur noch nach `pre-toml/`.

### Fehlerbehebungen

- `fix(tick)`: lässt sich `cron.log` nicht öffnen, obwohl das Verzeichnis da ist, meldet der Takt das einmal deutlich (der Job startet trotzdem) (V-111).
- `fix(exec)`: überschreitet die Ausgabe eines Programms 16 MiB, bleiben die ersten und die letzten 8 MiB erhalten, die Mitte fällt weg und ist markiert (`[output cut: …]`); `Output::is_truncated()` zeigt es den Aufrufern (V-109).
- `fix(recovery)`: die geplante Wiederherstellungsprüfung meldet keinen Fehler mehr, wenn gerade ein anderer Wartungslauf läuft (V-124).
- `fix(backup)`: **Fehler in der Aufbewahrung, vor der Veröffentlichung gefunden (V-108):** jedes `borg create` setzte seinen Zeitstempel selbst, die Archive der Dienste einer Nacht hatten verschiedene Stempel, die Aufbewahrung hielt je Tag nur eines und löschte die Archive der übrigen Dienste. Jetzt trägt ein Lauf einen festen Stempel, und die Aufbewahrung rechnet je Dienstreihe (`<Rechner>-<Dienst>`, bei AIO je Name); der Notfall-Prune löscht ebenfalls je Sicherungsstand statt per Glob.
- `fix(backup)`: bricht eine Nacht kritisch ab, stehen die bis dahin angelegten Archive im Manifest und in den Archivfakten; die Bestätigung je Dienst vergleicht exakt (`<Stempel>-<Rechner>-<Dienst>`), nicht mehr per Namensende.
- `fix(github-mirror)`: der stündliche Spiegel nimmt die Wartungssperre; läuft gerade Nachtlauf oder Backup, wartet er auf die nächste Stunde, statt Dateien unter `borg create` zu ändern (V-152).
- `fix(pi)`: das Alter des Server-Monitors wird gegen den Sitzungsbeginn gerechnet, nicht gegen das Ende der Übertragung (V-129).
- Die Korrekturen zu AIO (Marker, `unhealthy`, abgebrochene Nacht) stehen unter „AIO“, die zu den Alarmen unter „Überwachung“.

### Intern und Dokumentation

- Die Ereignisart `wtc` (Watchtower) heißt jetzt `ctu` (Container-Update); alte Ereignisse werden beim Öffnen des Archivs umbenannt, der Import bildet `wtc` ab (V-137).
- `docs/plan.md` ist aufgelöst (V-148); der Stand der Vorschläge steht allein in der Statusspalte von `docs/proposals.md`. Abgelehnte Vorschläge stehen mit Begründung in `DECISIONS.md`.
- Regel 9 in `CLAUDE.md`: aus echten Vorfällen lernen, ohne neue Dokumentart (V-117).
- `docs/betrieb.md`: Befehlsblöcke zum Umstieg, zur Aufbewahrung und zum Umbenennen des Repository-Ordners; `DECISIONS.md`: Untersuchung des dienstweisen Backups (V-106) und die Entscheidungen dieses Releases.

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

