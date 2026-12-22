# Changelog

Jede Version hat dieselben Abschnitte: „Vor dem Update“ (was zu tun ist), „Neu“, „Geändert“ (verhält sich anders), „Behoben“, „Doku“, „Intern“. Ein Eintrag ist eine Zeile: Bereich, was sich ändert, Vorschlagsnummer.

## 0.10.0 (offen)

### Neu
- **Nextcloud AIO:** `AIO_ENABLED = false` für einen Server ohne Nextcloud AIO; ohne die Einstellung bleibt alles, wie es ist. `axiom check` warnt, wenn Schalter und Maschine nicht zusammenpassen. Vor dem Ausschalten den Pi aktualisieren. (V-298)

## 0.9.1 (2026-12-22)

### Vor dem Update
- Server: die `[[dyndns]]`-Einträge in `config.toml` und die Tabelle `[dyndns]` in `secrets.toml` eintragen; die Schlüssel `USER_*`, `HOSTNAME_*` und `PASSWORD_*` der zwei Hosts entfallen (V-290).
- Pi: `OFFSITE_TARGET` und `OFFSITE_PORT` in `config.toml` eintragen, sie haben keine persönliche Vorgabe mehr (V-290).

### Geändert
- **Konfiguration:** DynDNS-Hosts sind eine Liste; `OFFSITE_TARGET` ist auf dem Pi Pflicht, `OFFSITE_PORT` steht ohne Angabe auf 22. (V-290)
- **Lizenz:** GPL-3.0-or-later. (V-292)
- **Monitor:** Die Log-Prüfung meldet keine Warnungen mehr. Sofort gemeldet werden `FATAL`, `CRITICAL` und ein Fehler, der fünfmal am Tag kommt; ein einzelner Fehler steht im Nachtbericht. Die Zwei-Minuten-Regel nach einem Start (V-287) entfällt. (V-288)

### Behoben
- **Monitor:** Gleiche Fehler mit wechselnden Speicheradressen oder Abfragen zählen als dieselbe Art. (V-288)

## 0.9.0 (2026-12-22)

### Vor dem Update
- Vorher: `grep -n '^database' /etc/axiom/config.toml` darf nichts finden. `/opt/scripts` und die `[[job]]`-Tabellen für `previews` und `signups` bereithalten (V-268).
- Danach: `sudo axiom config sync`, die `[[job]]`-Tabellen eintragen, `sudo axiom check`. Befehle haben neue Namen (V-255).

### Neu
- **Prüfungen:** Wöchentlich (bei offenem Befund jede Nacht) sucht AXIOM im Nextcloud-Datenverzeichnis nach Dateien, die nicht `www-data` gehören, und meldet Anzahl, die obersten Pfade und den `chown`-Befehl. Geändert wird nichts. (V-264)
- **Sicherung:** Nach Backup und `boot recover` prüft AXIOM einmal wie nach einem Update, ob die Container oben bleiben, und meldet die, die in einer Absturzschleife hängen oder `unhealthy` sind. (V-276)
- **Monitor:** Der Monitor prüft auch alles aus `[healthcheck] urls` (Erreichbarkeit, Status unter 400 wie bei den Updates, Zertifikat). `[[monitor.http]]` braucht es nur noch für eigene Codes oder Muster. (V-273)
- **GitHub-Mirror:** Überschriebene oder gelöschte Branches und Tags bleiben im Mirror unter `refs/axiom/previous/<Zeit>/…` und werden gemeldet; gemergte und dann gelöschte Branches nicht. (V-265)
- **Nachtlauf:** Nachtbericht gekürzt (Betreiber 2026-12-22): Die Zeile „Copies: Timeshift <Zeit>“ und „Also: Nextcloud AIO backup completed“ entfallen. Fehler von Timeshift und AIO stehen weiter in eigenen Zeilen.
- **Monitor:** Totmannschalter: Mit `HEARTBEAT_URL` ruft jeder Monitorlauf eine Adresse bei einem Dienst außerhalb auf (z. B. healthchecks.io), der sich meldet, wenn die Aufrufe ausbleiben. So fällt auch ein Server ohne Strom oder Netz auf. Ohne die Einstellung passiert nichts. Anleitung in `docs/betrieb.md`. (V-028)

### Geändert
- **Updates:** Das alte Image eines Updates bleibt 14 Tage als Rückfall, dann wird es gelöscht. (V-284)
- **Zeitplan:** Eigene Jobs: `[[job]]` in `config.toml` und `/opt/scripts/NAME.sh`, `axiom job list|run`, `axiom notify send`. `previews`, `signups` und `signups-rebuild` sind keine Teile von AXIOM mehr, sondern Skripte; `axiom previews …`, `axiom signups …`, `SIGNUPS_COMPOSE_FILE` und `SIGNUPS_NOTIFY_DIR` entfallen. **Nach dem Update** `/opt/scripts` einrichten und die drei `[[job]]`-Tabellen eintragen, sonst laufen Vorschaubilder, Meldungen und Neubau der Anmeldeseite nicht. (V-268)
- **Monitor:** Die Regeln je Prüfung (`[[monitor.check]]`) sind gestrichen. Steht der Schlüssel noch in `config.toml`, meldet AXIOM ihn als unbekannt. (V-269)
- **Befehle:** Befehle nach Sache geordnet, auf Server und Pi gleich: `borg check` → `backup check`; `backup aio` → `aio status`/`aio backup`; `aio start|stop` → `start|stop aio`; `storage accept` → `health accept`; `config validate`, `lists validate` → `check --config`; `tools`, `upgrade-notes` → `versions tools|notes`; `state show` → `status --state`; `apt run` → `updates run --only system` (auf dem Pi auch kurz `updates run`); `updates rollback` → `updates history`. Die alten Namen nennen eine Version lang nur noch den neuen Namen und tun nichts. (V-255)
- **Versionen:** Eine Versionsüberwachung statt zwei: Die Sprung-Hinweise der Nacht kommen aus `/etc/axiom/versions.d`; `[[monitor.version]]` und der Zustand `versions` entfallen (steht der Abschnitt noch in `config.toml`, nennt `axiom check --config` ihn als unbekannt). Neu mitgeliefert: `authelia.toml`, `mas.toml`, `lk-jwt.toml`. **Nach dem Update einmal `sudo axiom config sync`** auf dem Server, sonst fehlen deren Hinweise. Die erste Nacht merkt sich nur den Stand. (V-262)
- **Konfiguration:** Die einmaligen Übernahmen aus der Bash-Version sind entfernt: `config migrate`, `history import`, das `*.list`- und `monitor.list`-Format, der Schlüssel `database` und die Suche nach alten Cron-Zeilen. Wer sie braucht, nimmt 0.7.0. **Vor dem Update prüfen:** `grep -n '^database' /etc/axiom/config.toml` darf nichts finden; sonst vorher `axiom config sync` mit der alten Version. (V-253)

### Behoben
- **Offsite:** Der Pi nennt dem Server seine Version bei jedem Start, nicht nur beim Ziehen; der Nachtbericht meldet keine veraltete Version mehr. (V-286)\n- **Monitor:** Fehlerzeilen aus den ersten zwei Minuten nach einem Containerstart sind kein Befund. (V-287)\n- **Versionen:** Der Textauszug hinter einer neuen Version beginnt beim Text der Notizen statt beim Menü der Webseite. (V-283)
- **Updates:** Ein Container mit neuem Image, den Docker schon dreimal neu gestartet hat, gilt als defekt und geht zurück, auch wenn er gerade läuft. (V-282)
- **Monitor:** Der Upstream-Vergleich hat nie verglichen: GitHub leitet die Release-Datei auf eine Adresse ohne Versionsnummer um. Die Nummer wird nicht mehr gebraucht.
- **Versionen:** Tags von Teilprojekten (`module/banner/v2.2.0`) gelten ohne `pattern` nicht mehr als neue Version des Programms („Element Web: 2 is out“).
- **Status:** Zeitangaben liegen nie in der Zukunft; eine DynDNS-Prüfung, die während `axiom status` lief, zählt als gerade eben statt als Ausfall seit dem letzten vollen Lauf. (V-266)
- **Befehle:** Drei Meldungen nannten Befehle, die es nicht (mehr) gibt (`updates rollback`, `storage check`, `updates --dry-run`). Ein Test prüft jetzt jeden in Meldungen genannten Befehl gegen die Hilfe. (V-255)
- **Monitor:** `monitor log-sample` las mit Tagesangaben (auch dem Standard `7d`) nichts, weil Docker keine Tage kennt; die Fehlermeldung von Docker wird jetzt gezeigt.
- **Updates:** Ein abstürzendes neues Image gilt nicht mehr als gesund, nur weil `docker ps` es direkt nach dem Start als laufend zeigt; ohne Healthcheck zählt ein Container erst ab 10 s Laufzeit. (V-274)
- **Offsite:** Nach einer hart beendeten Sitzung wird der liegengebliebene Export-Mount wirklich gelöst. Die Rechteprüfung davor sah durch den Mount den Repository-Ordner und lehnte jeden weiteren Pull ab. (V-274)
- **Sicherung:** Reste abgebrochener Archive (`….checkpoint`) der eigenen Reihen, älter als ein Tag, löscht AXIOM nach einem erfolgreichen Lauf. Borg blendet sie aus, die Aufbewahrung sah sie nie. AIOs Archive bleiben unberührt, AIO räumt selbst auf. Mit Borg 1.4 an einem echten Repository geprüft. (V-247)
- **Befehle:** `updates run --dry-run` zeigt bei `--only` und `--skip` nur die gewählten Stufen; Aufbewahrung, Mounts und Wartezeiten im Plan kommen aus den Einstellungen und Konstanten des Laufs. (V-256)
- **Befehle:** `start` und `stop` lehnen ab, solange der Nachtlauf läuft. `stop` verkürzt eine längere Monitorpause nicht, `start` hebt nur die Pause von `stop` auf. (V-257)
- **Wiederherstellen:** `restore files ARCHIVE TEXT` sucht in Borg, statt die ganze Liste zu laden; die Suche geht damit auch in großen Archiven. (V-258)
- **Prüfungen:** Ein sehr langes Kernel-Protokoll sperrt die Auswertung nicht mehr aus: höchstens drei Tage zurück, bei Überlänge werden Anfang und Ende geprüft und die Lücke gemeldet (`kernel:truncated`). (V-261)
- **Offsite:** Das Manifest nennt die Sitzungsgrenze des Servers; der Pi erlaubt ein Alter bis zu dieser Grenze plus 1 h (mindestens 12 h wie bisher). (V-248)

### Doku
- **Betrieb:** Anleitungen, Architektur und Kommentare an den Code angeglichen, erledigte Umstellungsanleitungen gestrichen, Changelog vor 0.6 auf eine Zeile je Version gekürzt. (V-259)
- **Betrieb:** Anleitung für den Totalverlust des Servers in `docs/betrieb.md`. `axiom check` erinnert, bis `RECOVERY_KIT_CHECKED` mit Datum bestätigt, dass Passphrase und Zugänge außerhalb des Servers liegen, und danach jährlich. (V-240)

### Intern
- **Tests:** „real tests“ prüfen auch den Offsite-Pull von der Pi-Seite (Btrfs, `sshd`, Abbruch mittendrin) und die Fragen an echte Programme und Dienste (`log-sample 7d`, Upstream-Vergleich, Versionsquellen, Kernel-Log). (V-278, V-281)
- **CI:** `check` und die Prüfung im Release liefen auf dem Runner aus dem Plattenplatz (mitgeschleppter `target`-Cache). Cache ohne `restore-keys`, ohne Debug-Informationen.
- **CI:** Die GitHub-Actions auf die aktuellen Versionen gehoben (Node 24). (V-277)
- **Tests:** Szenarien mit echtem Docker, Borg, rsync und echten Mounts als GitHub-Workflow „real tests“ (wöchentlich und von Hand). (V-274)
- **Code:** Doppelte Bausteine gibt es je einmal: Leser für `key=value`-Dateien (`kv`), Aufbau von `job::Env`, SSH-Argumente des Pi, `is_snapshot_name`, Dauerformat; die Schleifen über das eine Repository sind weg. Sichtbar: Nachtmeldung und Fortschritt schreiben Dauern wie der Rest (`1 h 2 min`, `1 min 40 s`). (V-254)
- **Code:** Toter Code entfernt (Logik für Units fremder Rollen, ungenutzte Pi-Funktionen, der Einstellungstyp `uuid`); `disk-check` gibt es nur noch mit `--boot`, und ein unbeaufsichtigt gescheiterter Start-Bericht alarmiert wieder. (V-252)
- **Release:** Releases macht nur noch der GitHub-Workflow (`--publish` entfällt), und er führt `make check` aus. (V-249)
- **Tests:** Mutationsprüfung entfernt (Workflow, `reports/`, `make mutants`). (V-250)

## 0.8.1 (2026-12-22)

### Behoben
- **Monitor:** Eine sterbende Backup-Platte am Pi wird gemeldet. `smartctl` endet dann mit Status 8, und AXIOM verwarf die Ausgabe samt „FAILED“. Server und Pi lesen den Status jetzt mit derselben Funktion. Neu ist `pi:smart-read`: SMART ist seit einem Tag nicht lesbar. (V-238)
- **Monitor:** Nicht zugestellte Meldungen vermehren sich nicht mehr. Fielen alle Meldewege aus, verdoppelte jeder Monitorlauf die Dateien in `undelivered/`; nach etwa einer Stunde brach der Monitor am Zeitlimit ab, bevor er seinen Zustand gesichert hatte. Das Nachsenden läuft jetzt zuletzt, endet beim ersten Fehlschlag und sendet Gleiches einmal. (V-239)
- **Meldungen:** Scheitert Matrix, geht ein Alarm an Mail und ntfy (falls eingerichtet) statt nur an Mail. Ein Job gilt nur noch als gemeldet, wenn die Meldung ankam. Auf dem Pi nennt die Erinnerung des Monitors die zurückgehaltenen Alarme. (V-242)
- **Monitor:** Ist Docker aus, stehen Container, Stacks, Endpunkte und Logs wirklich unter dieser einen Ursache; die Liste enthielt Schlüssel, die keine Prüfung erzeugt. (V-245)
- **Befehle:** `--debug` ändert nicht mehr, welcher Befehl läuft (`axiom --debug storage pull` prüfte die Platte, statt zu ziehen). (V-246)
- **Updates:** Ein defektes neues Image kommt zurück, auch wenn die Vorprüfung rot ist. Bisher endete der Lauf an dem hängenden Container, bevor der Rollback an der Reihe war, und die nächste Nacht zog dasselbe Image wieder. Jetzt werden die schon gestarteten Images zuerst beurteilt; danach laufen die apt-Updates weiter, der Lauf gilt trotzdem als gescheitert. Lief die Update-Stufe gar nicht, setzt der nächste `updates pull` defekte Images zurück. (V-237)
- **Updates:** Kein neues Image ohne Weg zurück: Ein verschwundener Container kostet nicht mehr den Rückweg aller anderen, und ein Projekt, dessen laufendes Image sich nicht festhalten lässt, wird in dieser Nacht nicht gezogen (steht im Nachtbericht). (V-241)
- **Offsite:** Ein Export-Mount, den eine hart beendete Sitzung zurückließ, wird unter der Sitzungssperre gelöst, statt jeden weiteren Pull abzulehnen. (V-243)
- **Recovery:** Bricht die Boot-Wiederherstellung ab, weil Docker oder ein Mount fehlt, bleibt der Laufmarker stehen und die nächste Prüfung versucht es wieder. (V-244)
- **Konfiguration:** `config validate` und `check` nennen Zahlen außerhalb ihres Bereichs; bisher fiel das erst nachts im Lauf auf. Alle Bereiche stehen im Schema. Der Monitor läuft wie bisher mit dem Standardwert weiter. (V-260)

## 0.8.0 (2026-12-22)

### Neu
- **Wiederherstellen:** `axiom restore mount --all` benennt die Tagesordner lesbar: `2026-08-31` statt `20260831`. Als `TAG` gehen beide Schreibweisen.
- **Monitor:** Eine flatternde Prüfung alarmiert einmal statt bei jedem Wackler: Fällt sie binnen 6 h nach der Erholung wieder aus, ist es dasselbe Problem. Der Nachtbericht zählt mit („container x (7 times, last 20 min)“). (V-226)
- **Monitor:** Erinnerungen nur noch für gefährdete Daten (Mounts, RAID, Platten, Sicherungen, kritische Gesundheitsbefunde), alle zusammen in höchstens einer Nachricht am Tag. Das Übrige steht als „Still open: …“ im Nachtbericht; eine Maschine ohne Nachtbericht (Pi) erinnert wöchentlich. `remind_hours` je Prüfung gilt weiter. (V-227)
- **Monitor:** Eine Ursache, eine Nachricht: Was der Job, die Borg-Prüfung, der Pull oder der Nachtbericht schon gemeldet hat, meldet der Monitor nicht noch einmal (`job:…`, `borgcheck:…`, `pi:pull`, `run:missed`); es bleibt in `axiom monitor status`. Ist auch die nächste Nacht überfällig, meldet er sich doch. (V-228)
- **Monitor:** Neue Versionen und abweichende Images erinnern nicht mehr täglich; eine Version meldet sich einmal, die nächste wieder. Ohne `MATRIX_ROOM_VERSIONS` gehen Versionsmeldungen in den Info-Raum statt in den Alarmraum. (V-229)
- **Meldungen:** `axiom notify history [TAGE]` zeigt, welche Meldung wie oft kam (Ereignis `msg` im Verlauf: Stufe, Betreff, Kanal; kein Text). (V-232)
- **Monitor:** Ein selbst eingehängter Borg-Stand (`axiom restore mount`) alarmiert erst zwei Stunden vor dem nächsten Nachtlauf oder nach 24 h; `axiom monitor status` zeigt ihn sofort. (V-233)
- **Nachtlauf:** Eine Nacht, ein Alarm: Die Alarme der Schritte stehen mit Grund oben im Nachtbericht statt einzeln. Hat ein Schritt trotz guten Endes etwas zu beanstanden, ist der Bericht ein Alarm („completed, but needs attention (1)“) und wartet nicht auf den Pi. Sofort kommen nur noch: Dienst oder AIO startet nicht wieder, Backup-Platte voll, ein Aufruf steht still. Bricht die Nacht vor dem Bericht ab, sendet die Boot-Wiederherstellung (oder die nächste Nacht) das Gesammelte nach. (V-234)
- **Meldungen:** Ein Alarm braucht einen Grund: Daten gefährdet, Dienst aus, oder der Betreiber muss etwas tun; dann steht der Befehl dabei („To do: …“). Zusätzlich herabgestuft: einzelne nicht installierte Nextcloud-Apps (Alarm ab der dritten Woche), apt-Aktualisierung auf dem Pi (dritte Nacht), nicht startbare Offsite-Sitzung (zweiter Tag), nicht lesbare Nextcloud-Version und ersetzter alter Neustart-Marker (Info). (V-235)

### Behoben
- **Prüfungen:** Auf einer Maschine nur mit der Rolle `storage-node` (Pi) scheitert `axiom check` nicht mehr an fehlenden `backup.targets`.
- **Prüfungen:** `progress-*` (Fortschritt langer Borg- und AIO-Aufrufe) gilt nicht mehr als unbekannte Datei; der Test der Dateiliste erkennt jetzt auch zusammengesetzte Namen.
- **Meldungen:** Herabgestuft: „borg is taking very long“ (Info); einzelne nicht gezogene Images, Updates mit Warnungen, Timeshift-Aufräumen und GitHub-Spiegel (Alarm ab der dritten Nacht); verschobene Borg-Prüfung (Alarm ab der zweiten Woche). (V-230)
- **Meldungen:** Derselbe Alarm kommt höchstens einmal je Woche statt je Tag, der Nachtbericht nennt zurückgehaltene („Alerts not repeated: …“). Alarme zu Sicherung, Offsite-Kopie und ungeplantem Neustart kommen weiter täglich, der Bericht einer gescheiterten Nacht immer. (V-231)
- **Meldungen:** „3rd night in a row“ statt „3th“. (V-236)
- **Monitor:** Ein fälliger Neustart des Pi wird nicht mehr gemeldet (Prüfung `pi:reboot-required` und der Satz in der apt-Meldung entfallen); `axiom status` auf dem Pi zeigt ihn als `restart: due`. (V-263)

## 0.7.0 (2026-12-21)

### Neu
- **Nachtlauf:** Nachtbericht und Offsite-Kopie in einer Meldung: Nach einer guten Nacht wartet der Bericht auf den Pi (20 Minuten, damit seine 15-Minuten-Abfrage sicher hineinfällt; läuft der Pull dann oder ist er gerade abgebrochen, länger, höchstens 3 Stunden) und bekommt die Zeile `Offsite: 2.70 GB new · 38m 12s · 17 snapshots · disk 40% used`. Dauert der Pull länger oder konnte der Bericht nicht warten (gescheiterte Nacht, Neustart), folgt eine eigene kurze Meldung „AXIOM offsite copy completed“. Der Pi teilt sein Ergebnis dafür über eine neue SSH-Anfrage (`axiom-result …`) mit. Ohne Pi (kein Pull in 7 Tagen) wartet nichts. (V-189)
- **Pi:** Warnungen und Fehler des Pi gehen formatiert wie der Nachtbericht in den zentralen Alarmraum (Überschrift, „Reason / Failing / Last good copy / Next“, Fußzeile); Rohausgaben von rsync, findmnt und df stehen nur noch in der Beweisdatei, deren Pfad die Meldung nennt. (V-189)
- **Offsite:** Ein Pull endet beim ersten Fehler, der nächste Start nach 15 Minuten setzt fort (`rsync --partial`); die Wiederholungen und Wartezeiten im Pull entfallen. Alarm erst ab dem dritten Fehlschlag in Folge, danach höchstens täglich, Entwarnung nach dem nächsten Erfolg. Der Server alarmiert bei einem Verbindungsabbruch nicht mehr selbst (Log, Beweisdatei und Verlauf bleiben). (V-188)
- **Wiederherstellen:** Einhängen ohne lange Pfadliste: das Repository wird **einmal** eingehängt (`<Ordner>.parts/repo`, ein Prozess statt einem je Archiv), darüber liegt je Tag weiterhin **ein** Baum mit den Originalpfaden; seine Quellen sind kurze Verweise `0:1:2…`. Damit entfallen die Längengrenze, die Ablehnung „too many for one tree“ und `LIBMOUNT_FORCE_MOUNT2`. Neu: `axiom restore mount --all [ORDNER]` zeigt alle Tage als `ORDNER/<JJJJMMTT>/`, `--for 2h` (oder `90m`, höchstens 72 h) hängt von selbst wieder aus. `restore umount` geht jetzt auch, während ein Schreiber schon auf das Repository wartet, und lehnt Ordner ab, an denen nichts eingehängt ist. (V-225, V-222)
- **Monitor:** Ein gelungener Handlauf desselben Befehls schließt den offenen Fehler eines Jobs (`job nightly ended with exit code 1`); ein gescheiterter Handlauf legt keinen neuen an. (V-223)

## 0.6.2 (2026-12-21)

### Neu
- **Wiederherstellen:** `axiom restore mount [TAG] [ORDNER]` und `umount [ORDNER]` wie `mount QUELLE ZIEL`: ohne Angaben der jüngste Tag unter `/mnt/axiom-stand`; ein einzelnes Wort mit `/` ist der Ordner, jedes andere der Tag; `--to ORDNER` bleibt. (V-224)

### Behoben
- **Wiederherstellen:** `axiom restore mount` scheiterte bei zehn Archiven mit „wrong fs type, bad option, bad superblock on overlay“ (Debian 13, Kernel 6.12): das neue Mount-Interface von util-linux lässt eine Optionszeichenfolge über 256 Zeichen lautlos scheitern, `dmesg` blieb leer. AXIOM erzwingt für den Overlay-Mount den alten Aufruf (`LIBMOUNT_FORCE_MOUNT2=always`), lehnt mehr Archive, als in eine Seite Optionen passen, vorher mit klarem Text ab, und die Fehlermeldung nennt das fehlgeschlagene Programm (`mount failed …` statt `borg failed …`). Test mit den echten Archivnamen der Nacht vom 2026-12-21. Im Fehlerfall bleibt nichts eingehängt (wie zuvor).

## 0.6.1 (2026-12-21)

### Neu
- **Nachtlauf:** Die Ergebniszeile eines gescheiterten Befehls nennt den Grund (letzte Fehlerzeile der Ausgabe statt „see the output“), und der Nachtbericht nennt Projekt und Grund eines gescheiterten Pulls („pull failed: beszel (unauthorized: authentication required); no container was updated“ statt „no report (an earlier step failed …)“; bei teilweisem Erfolg „Not pulled, left as they were: …“). Neuer Fakt `pull_failed`. Nicht umgesetzt: die Ausgabe eines Befehls vor seine Ergebniszeile zu stellen (der Grund steht nun in der Ergebniszeile). (V-220)
- **Tick:** `storage-pull` läuft auf dem Pi standardmäßig alle 15 Minuten (`every 15m at :07`) statt täglich um 04:30. Der unbeaufsichtigte Pull fragt zuerst den Server und endet sofort, wenn nichts zu holen ist; ein Fehlschlag oder eine laufende Nacht wird so binnen 15 Minuten nachgeholt. Wer einen eigenen Zeitplan in `schedule.conf` hat, behält ihn. (V-219)

### Behoben
- **Updates:** Scheitert der Pull eines Compose-Projekts, werden die übrigen trotzdem aktualisiert; das gescheiterte bleibt auf seinem alten Stand, ein Alarm „AXIOM could not pull some images“ nennt es mit Grund. `updates pull` endet nur mit Fehler, wenn gar nichts gezogen werden konnte. Bei „unauthorized: authentication required“ und „toomanyrequests“ von Docker Hub folgt nach einer Minute ein zweiter Versuch (Vorfall 2026-12-21: `henrygd/beszel`, einmalig; der Schritt `pull` scheiterte und die Nacht blieb ohne Container-Updates). (V-221)

### Intern
- **Release:** V-218 entfällt (Betreiber 2026-12-21): der Release-Lauf bricht ohne Pflichtprüfer nicht mehr ab; GitHub bietet ihn für ein privates Repository eines kostenlosen Kontos nicht an.
- **Release:** Der Release-Lauf baut x86_64 und aarch64 gleichzeitig (Matrix) statt nacheinander; geprüft wird einmal vorab (`verify`), nur der letzte Job (`publish`) läuft in der Umgebung `release` und signiert. V-218 — Dieser Job bricht vor dem Signieren ab, wenn die Umgebung keinen Pflichtprüfer hat (2026-12-21 lief 0.6.0 ohne Freigabe durch); kann GitHub nicht gefragt werden, warnt er und läuft weiter. (V-217)

## 0.6.0 (2026-12-21)

### Neu
- **Nachtlauf:** Die Nextcloud-App-Updates sind kein eigener Nachtschritt mehr: `axiom updates run` ruft `apps update` am Ende auf (nur mit den System-Updates). Fällig ist es am Wochentag und an jedem Tag danach, bis ein Update gelungen ist (`/var/lib/axiom/apps-last-success`; ein fehlender Eintrag zählt als „noch nie“, also einmal beim ersten Lauf nach der Umstellung). Ein Fehlschlag ist eine Warnung im Log, die Update-Nacht gilt weiter als erfolgreich; die eigenen Meldungen der App-Updates (auch Alarm bei halb aktualisierten Apps) bleiben. Der Nachtlauf hat 7 statt 8 Schritte, `NIGHTLY_SKIP=apps` entfällt (aus schaltet `NEXTCLOUD_APP_UPDATE_WEEKDAY=0`), die Frist des Schritts `updates` steigt auf 12 h. (V-213)
- **Sicherung:** Scheitert das `borg create` einer Gruppe, startet ihre Dienste nicht mehr mit dem für die Nacht gezogenen Image: vor dem Start zeigt die Referenz (`image:tag`) wieder auf das alte Image (`candidate`-Tag), `compose up` legt die Container daraus an (`containers::hold_old_images`). Vorher liefen sie zunächst mit dem neuen Image, bis `updates run` sie zurücksetzte. Das `up -d` der Update-Stufe bleibt: es ist für Projekte ohne Backup-Gruppe nötig und für gesicherte ein No-op. (V-212)
- **Log:** Jeder Befehl, der etwas ändert (`docker compose down|up|pull`, `docker image prune`, `systemctl restart`, `apt-get install|dist-upgrade`, `borg create|prune|compact`, `cscli hub update`, `docker exec` außer Abfragen), steht immer im Terminal und in `axiom.log`, auch wenn er unter zwei Sekunden dauerte (`exec::changes_state`); nur Abfragen (`ps`, `inspect`, `is-active`) bleiben bei schnellem Ablauf unsichtbar. Compose-Aufrufe heißen `docker compose down matrix` statt mit dem ganzen Pfad. Zusätzlich je Stopp und Start eine Zeile „Stopped N Compose project(s): …“ / „Started …“; das doppelte „Pulling images“-Zeilenpaar des Pulls entfällt. (V-216)
- **Updates:** Die installierten apt-Pakete stehen im Log: eine Zeile „apt: N package(s) installed.“, je Paket „apt: name alt -> neu“ (mit „(security)“), ab 20 Paketen der Rest als Zahl. (V-214)

### Behoben
- **Nachtlauf:** Nachtmeldung — (1) „N of M updated“ zählt die genannten Container, auch die aus einer unfertigen Vornacht (vorher „1 of 30“ mit drei Zeilen); (2) die Zahl der Archive stammt aus dem Backup (neuer Fakt `backup_count`) statt pauschal 1 für das eigene Backup: „10 archives“ statt „2 archives“; (3) die Backup-Zeile lautet „Backup: 1.15 TB (7.20 GB new) · 33m 28s · 10 archives“ und addiert alle Archive der Nacht samt AIO, ohne das alleinstehende „AIO ✔“ und ohne das Wort „Borg“; (4) die Meldung „AXIOM containers updated in a night that did not finish“ heißt „AXIOM found containers updated after an unfinished night“ und erklärt, was zu tun ist; (5) die Fußzeile der Ankündigung vor dem Neustart wiederholt nicht mehr „restart pending“. Die aufgezeichneten Fälle in `tests/fixtures/nightly-layout` sind bewusst neu erzeugt (`cargo test regenerate_the_recorded_cases -- --ignored`).
- **Updates:** Die Container-Updates gelten für **alle** laufenden Compose-Projekte des Servers, nicht nur für die in `services.toml` verwalteten. `updates pull` und die Update-Stufe finden die übrigen über die Labels der laufenden Container (`com.docker.compose.project.config_files`), ziehen sie mit `compose pull --ignore-buildable <laufende Dienste>` und starten nur diese Dienste mit `up -d --no-deps` neu; die Prüfung, die Nachtmeldung und der Rückfall auf die alten Images erfassen sie wie die verwalteten. Das AIO-Masterprojekt bleibt bei AIO. Ein laufendes Projekt, das nicht aktualisiert werden kann (relativer Pfad, Datei fehlt, mehrere Dateien), meldet „AXIOM container update skipped projects“ (Alarm) mit dem Grund. `updates.exclude` darf jetzt jedes Compose-Projekt nennen. Ursache der Lücke: V-080 (2026-12-13) hatte Watchtower, das alle Container des Hosts erfasste, durch die verwaltete Liste ersetzt; caddy, beszel, searxng und website-gamma wurden seitdem nicht mehr aktualisiert. (V-215)

## Vor 0.6 (eine Zeile je Version; Einzelheiten in der Git-Historie)

- **0.5.2** (2026-12-21): AIO-Tagesbackup wieder ein Aufruf mit Backup und Updates (V-181); Fortschritt für lange Aufrufe (V-171); ehrlichere Meldungen zu `borg check`, AIO-Tor und leeren Volumes.
- **0.5.1** (2026-12-20): Container-Images ohne Versionsschild erscheinen in der Nachtmeldung mit ihrem Digest.
- **0.5.0** (2026-12-20): signierte Releases; dritte Meldestufe ntfy; Fristen je Nachtschritt; Laufmarker mit drei Status; `backup coverage --ignore`; CI-Workflow `check`; viele Korrekturen an Rollback, Recovery und Alarmen.
- **0.4.5** (2026-12-20): `start|stop aio|services|all`; AIO-Start der Recovery ohne Repository-Sperre; Alarm für gestoppten AIO-Kern.
- **0.4.4** (2026-12-20): Container-Stufe läuft auch bei blockiertem AIO-Tor; Versionen im Nachtbericht.
- **0.4.3** (2026-12-20): abgestufte Alarme; AIO-Fehler mit Logzeilen; erster AIO-Aufruf sichert nur.
- **0.4.2** (2026-12-20): Dienst namens `rest`; kein Fehlalarm bei zurückgestellten Jobs.
- **0.4.1** (2026-12-20): „run duration“ alarmiert nur noch bei Stillstand.
- **0.4.0** (2026-12-20): `backup coverage`; AIO-Sicherung als eigener Nachtschritt; weniger und ehrlichere Alarme; Abbruch durch Signale sauber; Borg-Vollprüfung blockiert nicht mehr alles.
- **0.3.1** (2026-12-19): Borg-Rückfrage nach dem Umbenennen des Repository-Ordners beantwortet.
- **0.3.0** (2026-12-19): **Bruch:** ein Borg-Repository statt zwei; `services.toml`, Sicherung je Dienst, Sicherungsstände als Einheit, `restore mount`, `versions.d`, GitHub-Mirror, Monitor auf jeder Rolle.
- **0.2.6** (2026-12-16): belegte Offsite-Sitzung zählt nicht als Fehler.
- **0.2.5** (2026-12-16): gemeinsames Borg-Repository mit AIO möglich (V-121).
- **0.2.4** (2026-12-15): Pull setzt nach Abbruch fort; Wiederholungen und Aufräumen bei Timeshift; Sicherheitsnetz für stille Job-Fehlschläge.
- **0.2.3** (2026-12-13): kein Monitor-Start auf dem Pi; neue Hilfe.
- **0.2.2** (2026-12-13): alle Befehlswörter der Hilfe bekannt; `offsite` nur auf dem Server.
- **0.2.1** (2026-12-13): übersichtlichere Terminal-Ausgabe; `notify test` ohne Zusatzwerkzeuge.
- **0.2.0** (2026-12-13): **Bruch:** Rollen `service-node`/`storage-node`, `storage pull|scrub`; Container-Updates ohne Watchtower.
- **0.1.6** (2026-12-12): Korrekturen an Timeshift-Ausschlüssen und `schedule show`.
- **0.1.5** (2026-12-12): `self-update` setzt den Modus 0755.
- **0.1.4** (2026-12-12): Befunde eines Code-Reviews behoben; Hilfe nach Gruppen.
- **0.1.3** (2026-12-12): `offsite serve` reicht die SSH-Verbindung an `rrsync` durch.
- **0.1.2** (2026-12-12): Übernahme des Bash-Archivs; Listen in `config.toml` korrigiert.
- **0.1.1** (2026-12-12): kürzere Dateinamen der Releases.
- **0.1.0** (2026-12-12): erster Release, AXIOM in Rust.
