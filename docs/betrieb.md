# Betriebshandbuch

Für den Alltag mit AXIOM: was nachts passiert, wo man nachsieht und was bei Störungen zu tun ist.

## Wie die Teile zusammenhängen

```
systemd-Timer  axiom-tick.timer   (jede Minute)   ──►  axiom tick  ──►  startet fällige Jobs
               axiom-monitor.timer (alle 10 Min.) ──►  axiom monitor run (nur lesend)

Jobs des Takts: nightly · recovery-check · dyndns · borg-check · tools-check · github-mirror · eigene aus /opt/scripts
```

Der Takt entscheidet je Minute, welche Jobs laut Zeitplan fällig sind, und startet sie in einem eigenen `systemd-run --scope`. Jeder Job hält Sperren: nie zwei verändernde Läufe gleichzeitig. Ist die Wartungssperre belegt, wird ein Lauf übersprungen oder zurückgestellt und vom Takt später wiederholt.

## Der Nachtlauf (`nightly`, 03:00)

Dauert im Regelfall 13 bis 16 Minuten. Reihenfolge:

0. Vorab: liegt ein alter Laufmarker, stellt die Recovery zuerst Dienste und AIO wieder her
1. `pull`: Container-Images aller laufenden Compose-Projekte (ohne `[updates] exclude`; V-215) laden, alte Images als Rückfall-Tags sichern; scheitert der Pull, bleibt alles wie es ist (kein Container-Update in dieser Nacht), das Backup läuft trotzdem
2. `backup`: lokales Borg-Backup (je Dienst); der Neustart der Dienste danach nutzt schon die geladenen Images
3. `aio-backup`: das Nextcloud-AIO-Tagesbackup, ein eigener Schritt (V-151)
4. `timeshift`: Snapshot (nur wenn aktiv)
5. `updates`: apt, dann `docker compose up -d` für alle Projekte, Prüfung von Containern und Endpunkten, bei Fehlern Rückfall der Images (Daten nie automatisch); die Richtlinie verlangt ein bestätigtes Backup; zuletzt die Nextcloud-Apps am festgelegten Wochentag (V-213): ging das Update nicht durch, wird es in jeder folgenden Nacht wiederholt, bis es geklappt hat; ein Fehlschlag ist nur eine Warnung
6. `reboot`: Entscheidung; wenn nötig und sicher, Neustart mit anschließender Recovery
7. **Eine** Matrix-Nachricht mit allem Wichtigen: Container-Updates zuerst, der Rest kurz

Ein fehlgeschlagener Schritt bricht die Nacht nicht ab; die Zusammenfassung nennt je Schritt `ok`, `WARNING` oder `FAILED` mit Dauer.

```sh
axiom nightly --dry-run    # Reihenfolge und übersprungene Schritte, ändert nichts
axiom notify nightly-sample   # die Nachtmeldung einmal mit Beispieldaten ansehen
axiom status                  # enthält das Ergebnis der letzten Nacht
```

Wird der Lauf unterbrochen (Signal, Absturz, Stromausfall), bleibt der Laufmarker `active-run` stehen. Der nächste Boot oder der `recovery-check` stellt Dienste und AIO wieder her; höchstens drei Versuche je Boot, dann gibt es einen Alarm.

## Wo man nachsieht

| Frage | Befehl |
|-------|--------|
| Wie geht es allem? | `axiom status` (`--json` für Maschinen) |
| Was ist passiert? | `axiom history show --days 1` (Filter: `--month`, `--kind`, `--grep`) |
| Wie groß ist das Archiv? | `axiom history status` |
| Welche Zustandsdateien gibt es? | `axiom status --state` |
| Was meldet die Gesundheitsprüfung? | `axiom health` (offene Befunde); gemeldet werden sie vom Monitor als `health:<Schlüssel>` mit Erinnerung und Entwarnung, `axiom health accept` nimmt die heutigen Werte an (auf dem Pi auch die der Backup-Platte) |
| Wann laufen die Jobs? | `axiom schedule` |
| Läuft der Monitor? | `axiom monitor status` |
| Welche Updates stehen an? | `axiom updates simulate`, `axiom updates check` |
| Welche alten Images liegen als Rückfall bereit (je Container das vorige, 14 Tage lang)? | `axiom updates history` |
| Logs | `/var/log/axiom/axiom.log`, `cron.log` (rotiert ab 2 MiB, 30 Stände, 30 Tage) |
| Etwas Merkwürdiges, das man weitergeben will | `axiom diagnose` (geschwärzter Export) |

Fehlgeschlagene verändernde Läufe legen **Vorfälle** (`incident-*.txt` im Zustandsverzeichnis) und Beweisdateien (`evidence/`, geschwärzt, höchstens 256 KiB, die zehn neuesten je Art) ab. Sie bleiben, bis man sie löscht.

## Meldungen

Matrix (direkt per HTTP) → E-Mail → Datei in `undelivered/`; ein Alarm, den Matrix nicht annimmt, geht zusätzlich an ntfy (`NTFY_URL`, freiwillig). Was in `undelivered/` liegt, sendet der Monitor nach, sobald ein Weg wieder geht. Zwei Räume: Info und Alarm. Der Monitor meldet erst ab einer Schwelle in Folge (`MONITOR_THRESHOLD`). Erinnert wird nur, wenn Daten gefährdet sind, alles zusammen höchstens einmal je `MONITOR_REMIND_HOURS`; das Übrige steht als „Still open“ im Nachtbericht (Pi: wöchentliche Erinnerung). Flattert eine Prüfung, kommt ein Alarm, den Rest zählt der Nachtbericht; eine Entwarnung kommt nur nach mehr als einem Tag einzeln. Alarme aus dem Nachtlauf stehen gesammelt oben im Nachtbericht; sofort kommt nur, was nicht warten kann (Dienst startet nicht, Backup-Platte voll, Aufruf steht still). `axiom notify history 30d` zeigt, was wie oft kam.

```sh
axiom notify test info "Hallo"     # Zustellung prüfen
axiom notify test alert "Hallo"
axiom monitor hold 120             # Alarme 2 Stunden still (Standard 60, höchstens 1440)
axiom monitor release              # Stille aufheben
```

## Totmannschalter einrichten (V-028)

Ein Server ohne Strom oder Netz kann sich nicht melden. Deshalb ruft jeder Monitorlauf (alle 10 Minuten) eine Adresse bei einem Dienst außerhalb auf; bleiben die Aufrufe aus, meldet sich dieser Dienst. Ohne `HEARTBEAT_URL` passiert nichts. Einrichten, zum Beispiel bei healthchecks.io (Server und Pi je ein eigener Check):

1. Konto anlegen, mit einer E-Mail-Adresse, die **nicht** auf dem eigenen Server liegt.
2. Einen Check anlegen: Period 10 Minuten, Grace 30 Minuten (ein Neustart soll nicht alarmieren).
3. Die angezeigte „Ping URL“ in `/etc/axiom/config.toml` eintragen: `HEARTBEAT_URL = "https://…"`.
4. `sudo axiom check --config && sudo axiom monitor run`; danach steht der Check beim Dienst auf „up“.

Die Adresse nicht weitergeben: Wer sie kennt, kann das Lebenszeichen vortäuschen. Eine Wartung oder `monitor hold` unterbricht die Aufrufe nicht; ein geplantes längeres Ausschalten beim Dienst pausieren.

## Dateien zurückholen

```sh
sudo axiom restore list                                   # die neuesten Archive
sudo axiom restore files latest etc/hosts                 # Pfade suchen
sudo axiom restore get latest etc/hosts --to /root/back   # in ein NEUES Verzeichnis
```

Es wird nur gelesen; ein vorhandenes Zielverzeichnis wird abgelehnt, nichts wird überschrieben. Auch als Übung gedacht.

## Vor einer Wartung

```sh
axiom schedule pause all --reason "Import"   # keine Jobs, keine Alarme für Verpasstes, bis resume
axiom schedule pause nightly --for 48h      # oder mit Ende
axiom schedule resume all          # nichts wird nachgeholt; der nächste reguläre Lauf zählt
axiom monitor hold 120             # Monitor ganz still (höchstens 24 h)
# ... Wartung ...
axiom schedule resume all
axiom monitor release
```

Verändernde Befehle (`backup run`, `updates run`, `reboot run`, `aio backup`, `start`, `stop`, `timeshift snapshot`, …) halten die Wartungssperre. Läuft gerade etwas, antworten sie mit „Lauf übersprungen“, statt sich einzumischen. `start` und `stop` lehnen außerdem ab, solange der Nachtlauf läuft. `stop` hält den Monitor 60 Minuten an (eine längere Pause bleibt länger), `start` hebt nur diese Pause wieder auf.

## Backups prüfen

```sh
axiom backup check               # das Repository, nach Datum (Standard)
axiom backup check --quick       # schneller
axiom backup check --full        # volle Prüfung
```

Der wöchentliche Lauf (`borg-check`, sonntags 06:00) enthält eine Restore-Stichprobe aus dem ganzen Archiv (`BORG_RESTORE_SAMPLE`). Eine **vollständige Wiederherstellung** von Hand zu üben, bleibt Aufgabe des Betreibers (halbjährlich). Das Repository auf dem Pi ist eine Kopie desselben Repositorys und hat dieselbe Passphrase (`BORG_PASSPHRASE`); auf dem Pi selbst liegt sie nicht.

**GitHub-Mirror (V-265):** Wird auf GitHub Historie überschrieben oder ein nicht gemergter Branch gelöscht, bleibt der alte Stand im Mirror unter `refs/axiom/previous/<Zeit>/…`, und eine Meldung nennt Repo und Ref. Ansehen: `git -C /mnt/data-raid/github-mirror/OWNER/REPO.git for-each-ref refs/axiom`.

## Totalverlust des Servers (V-240)

Der Server ist weg (Brand, Diebstahl, alle Platten defekt), nur der Pi lebt. Die Schritte sind aus dem Aufbau abgeleitet und noch nicht als Ganzes geprobt; vor allem Schritt 6 bitte einmal üben.

**Was außerhalb des Servers liegen muss** (Passwortmanager). Einmal im Jahr prüfen und das Datum als `RECOVERY_KIT_CHECKED` eintragen, sonst erinnert `axiom check`:

- die Borg-Passphrase (`BORG_PASSPHRASE`, dieselbe wie in der AIO-Oberfläche)
- der Borg-Schlüssel: `sudo borg config /mnt/data-backup/server-backup/borg key | head -c 20` zeigt auf dem Server, ob er im Repository liegt (`repokey`, Normalfall: es erscheint Text). Ist die Ausgabe leer, liegt er nur in `/root/.config/borg/keys` und muss mit `borg key export` gesichert werden.
- der Zugang zum Pi: SSH-Schlüssel, Onion-Adresse und Port (`tor-pi` aus der SSH-Konfiguration des Laptops) oder der Standort der Platte
- Zugänge zu GitHub (Repos `axiom-rs`, `docker-stacks` und `server-scripts`, das nach `/opt/scripts` geklont wird), zum Domain-Anbieter und zum Mail-Konto

**Reihenfolge:**

1. **Pi anhalten**, damit er nichts Leeres holt: auf dem Pi `sudo axiom schedule pause storage-pull --reason "Totalverlust"`. Der letzte gute Stand liegt auf der Pi-Platte unter `@snapshots/<Datum>/server-backup/borg` (nur lesbar); `sudo axiom status` nennt den neuesten.
2. Neuen Server aufsetzen: Debian, Docker, `borgbackup`, Platten unter den alten Pfaden einhängen (`/mnt/data-backup`, `/mnt/data-raid`).
3. Repository zurückkopieren. Über Tor dauert das lange; schneller ist es, die Platte des Pi zu holen und anzuschließen (Btrfs, nur lesend einhängen). Ziel: `/mnt/data-backup/server-backup/borg`.
4. Prüfen: `sudo borg list /mnt/data-backup/server-backup/borg` (fragt nach der Passphrase; die Frage nach dem neuen Ort des Repositorys mit `y` beantworten).
5. AXIOM installieren ([installation.md](installation.md)), dann zuerst `/etc/axiom` aus dem Archiv holen, das `/etc` enthält: `sudo borg extract /mnt/data-backup/server-backup/borg::ARCHIV etc/axiom` in einem leeren Ordner. Mit dieser Konfiguration geht `axiom restore list` und `axiom restore mount`.
6. Dienste zurückholen: `sudo axiom restore mount` zeigt den jüngsten Tag als einen Baum; die Pfade der Dienste von dort mit `cp -a` an ihren Ort kopieren, solange kein Dienst läuft. Nextcloud stellt AIO selbst wieder her (AIO-Oberfläche, Wiederherstellung aus vorhandenem Backup, derselbe Pfad und dieselbe Passphrase).
7. `sudo axiom restore umount`, die Compose-Projekte in der Reihenfolge aus `services.toml` starten, `sudo axiom check`, dann `sudo axiom setup --enable-timers`.
8. Erst nach einer guten Nacht auf dem Pi `sudo axiom schedule resume storage-pull`.

## Nur die Systemplatte ist defekt (V-270, nie geprobt)

Server und Daten- und Backup-Platten leben, nur die Platte mit `/` ist tot. Aus dem Code, der Ausschlussliste (`timeshift-excludes.list`) und dem Quelltext von Timeshift (`master`, nicht die Version des Servers) abgeleitet.

**Stand des Servers (2026-12-22):** UEFI; Systemplatte mit EFI-Partition (512 MB, vfat) und `/` (ext4), ohne eigenes `/boot` und ohne Verschlüsselung. Die Snapshots (Timeshift 24.06.6, rsync) liegen mit dem Borg-Repository auf der Backup-Platte (`/mnt/data-backup`), also nicht auf der Systemplatte; Daten liegen auf dem RAID. `/root` und `/home` fehlen im Snapshot und kommen aus Borg (Sicherungsziele in `services.toml`).

**Was Timeshift enthält** (Modus rsync): das System, also u. a. `/etc`, `/usr`, `/boot`, `/var` und `/opt`, jeweils ohne die folgenden Ausnahmen. Stand ist der Snapshot der letzten Nacht (nach der Sicherung, vor den Updates).

| Fehlt im Snapshot | Grund | Woher |
|-------------------|-------|-------|
| `/opt/docker` | AXIOM-Liste | Borg |
| `/var/lib/docker` (auch alle Volumes) | Standard von Timeshift | Images neu ziehen; Volumes nur aus Borg, wenn sie in `services.toml` stehen; Nextcloud über AIO |
| `/var/lib/containerd` | AXIOM-Liste | Images neu ziehen |
| `/root`, `/home/*` (Inhalte) | Standard von Timeshift, außer `timeshift.json` schließt sie ein (tut sie nicht) | Borg, wenn Sicherungsziel (ein Borg-Schlüssel in `/root/.config/borg` fehlt dann auch: siehe „Totalverlust“) |
| `/var/lib/axiom` (Zustand, Verlauf) | AXIOM-Liste | Borg, wenn Sicherungsziel; sonst verloren |
| `/var/log`, `/var/lib/crowdsec/data`, `/var/lib/smartmontools`, `/var/lib/apt/lists`, Caches, `/swapfile` | beide Listen | nicht nötig oder neu erzeugt (CrowdSec-Daten nur aus Borg, wenn Ziel) |
| `/mnt`, `/media`, `/srv/axiom-offsite-export` | beide Listen | liegt auf anderen Platten oder entsteht neu |

Borg enthält nur die Sicherungsziele aus `services.toml` bzw. `[backup] targets`. Immer ausgenommen sind `/opt/docker/*/log`, `/opt/docker/caddy/not-cs-log`, `/home/backup-puller/backup` und die tldr-Caches.

**Reihenfolge:**

1. Von einem Live-Stick starten (z. B. Linux Mint, Timeshift dort nicht älter als auf dem Server), im selben Modus wie der Server (UEFI oder BIOS).
2. Neue Platte partitionieren und formatieren wie die alte (GPT: EFI 512 MB vfat, Rest ext4); das macht Timeshift nicht. Die übrigen Platten nicht anfassen.
3. In Timeshift das Gerät mit den Snapshots wählen, den jüngsten Snapshot, als Ziel die neue Platte: `/`, gegebenenfalls `/boot` und `/boot/efi`, GRUB auf die neue Platte.
4. Vor dem Neustart im Ziel prüfen: `/etc/fstab` und `/etc/crypttab` (neue UUIDs, Einträge der Datenplatten noch da, Swap). Timeshift installiert GRUB neu, erzeugt aber außer bei Fedora kein neues Initramfs: Die Swap-Datei fehlt im Snapshot: `/swapfile` neu anlegen (`fallocate`, `chmod 600`, `mkswap`). Dann im `chroot` `update-initramfs -u -k all` und `update-grub` ausführen. Dort auch `systemctl disable axiom-tick.timer axiom-monitor.timer`, damit AXIOM nicht auf halbem Stand läuft.
5. Vom neuen System starten. Docker ist leer, `/var/lib/axiom` fehlt: `sudo axiom setup` (ohne `--enable-timers`).
6. `sudo axiom restore mount`, `/opt/docker` und alles Weitere aus der Tabelle mit `cp -a` zurückkopieren, solange kein Dienst läuft. Danach `sudo axiom restore umount`.
7. Compose-Projekte in der Reihenfolge aus `services.toml` starten, Nextcloud in der AIO-Oberfläche aus dem vorhandenen Backup wiederherstellen. Dann `sudo axiom check` und `sudo axiom setup --enable-timers`.

**Nie geprobt** (im Repo ist keine Probe festgehalten): das Zurückspielen eines Snapshots überhaupt, erst recht vom Live-Stick auf eine leere Platte; der Start davon (GRUB, UEFI, Initramfs); das Zurückkopieren ganzer Dienste aus Borg; die Wiederherstellung von AIO auf leerem Docker. Automatisch geprüft wird nur eine Stichprobe einzelner Dateien aus Borg.

## Der Raspberry Pi

Der Pi (Zweitkopie bei Dritten) ist nur über Tor erreichbar und startet nie von selbst neu. Seine Jobs:

| Befehl | Zweck |
|--------|-------|
| `axiom storage pull` (Job `storage-pull`) | zieht die Sicherung vom Server (mit Snapshot); unbeaufsichtigt fragt er zuerst den Server („läuft ein Lauf? gibt es eine neuere Sicherung?“) und beendet sich sofort, wenn es nichts zu holen gibt; seit V-219 läuft er standardmäßig alle 15 Minuten (`every 15m at :07`); `axiom schedule storage-pull 04:30` stellt den alten Tagesslot wieder ein |
| `axiom updates run [--dry-run]` auf dem Pi (Job `storage-apt`) | apt-Updates ohne Neustart; Entfernungen nur für Pakete, die derselbe Plan ersetzt |
| `axiom storage scrub [--dry-run]` (Job `storage-scrub`) | Btrfs-Scrub, Auswertung der Gerätezähler |
| `axiom health accept` | übernimmt die SMART- und Btrfs-Werte von heute als angenommen (nach einer geprüften Warnung) |
| `axiom disk-check --boot` | die Meldung nach einem Neustart mit dem letzten Zustand davor |

Die Jobs laufen im Takt (`axiom schedule`), nicht mehr per Cron. Welche Jobs standardmäßig laufen, hängt von der Rolle ab: ein Job einer fremden Rolle steht auf `off` und lässt sich mit `axiom schedule <job> <zeit>` einschalten. Die Platte des Pi (SMART einmal täglich, Btrfs-Zähler, Einhängung) überwacht der Monitor (`monitor run`, Schlüssel `pi:smart`, `pi:smart-counters`, `pi:btrfs`); steigende Zähler melden mit Erinnerung, bis sie mit `axiom health accept` angenommen sind (V-085).

Ein guter Pull meldet sich nicht selbst: sein Ergebnis steht im Nachtbericht des Servers (Zeile `Offsite:`). Der Bericht wartet dafür 20 Minuten, bei laufendem Pull bis zu 3 Stunden; danach kommt das Ergebnis als eigene Meldung „AXIOM offsite copy completed“ (V-189). Warnungen des Pi stehen im Alarmraum; ein gescheiterter Pull erst ab dem dritten in Folge, dann höchstens täglich und mit Entwarnung (V-188). Server und Pi brauchen dafür dieselbe neue Version; bis dahin fehlt nur die Ergebniszeile.

Auf dem Server prüft `axiom offsite check` das Tor (nur lesend); `axiom offsite serve` ist der erzwungene Befehl des Pull-Benutzers und nicht für den Handgebrauch. Bleibt der Pull aus, meldet der Server nach `OFFSITE_PULL_OVERDUE_SECONDS`. Nach einem Neustart des Pi muss eine Person vor Ort die Backup-Platte einschalten; ein fälliger Neustart wird deshalb nicht gemeldet, nur `axiom status` auf dem Pi zeigt ihn (`restart: due`).

## Aufbewahrung der Sicherungen

AXIOM entscheidet allein, was bleibt: `BACKUP_KEEP_DAILY` (30) und `BACKUP_KEEP_MONTHLY` (6). AXIOMs Archive und die von AIO liegen im selben Repository und werden als gemeinsamer Sicherungsstand behandelt und gemeinsam abgelaufen (`borg delete`, danach `borg compact`). Damit AIO nicht selbst aufräumt, setzt man am Master-Container `BORG_APPEND_ONLY=true`: AIO legt dann nur noch Archive an und führt weder `prune` noch `compact` aus (AIO-Quelltext, `Containers/borgbackup/backupscript.sh`, geprüft 2026-12-19). `axiom check` warnt, solange das fehlt und AIOs Standardregel (7 Tage, wöchentlich, monatlich) weniger behält als AXIOMs Regel. Befehle (Server):

```bash
docker inspect nextcloud-aio-mastercontainer --format '{{range .Config.Env}}{{println .}}{{end}}' | grep -E 'BORG_(APPEND_ONLY|RETENTION)' || echo "nichts gesetzt"
docker inspect nextcloud-aio-mastercontainer --format '{{index .Config.Labels "com.docker.compose.project.config_files"}}'
```

In der ausgegebenen Compose-Datei unter `environment` des Master-Containers ergänzen: `BORG_APPEND_ONLY: "true"`. Danach im Ordner dieser Datei:

```bash
docker compose up -d nextcloud-aio-mastercontainer
sudo axiom check
```

## Ein Repository (V-121, V-122)

AXIOM kennt nur noch ein Borg-Repository: `BORG_REPO` zeigt auf das Repository von AIO (`<Backup-Mount>/<Ordner>/borg`), AXIOM und AIO schreiben dort hinein. `AIO_BORG_REPO` und `AIO_BORG_PASSPHRASE` gibt es nicht mehr (`axiom check` nennt sie, solange sie in der Konfiguration stehen).

## Release-Schlüssel einrichten (V-193)

`axiom self-update` installiert ein Release nur, wenn dessen Ed25519-Signatur zum Schlüssel in `release-key.pub` passt, der im Binary steckt; die Prüfsumme allein beweist nur, dass die Datei vollständig ist. Solange kein Schlüssel eingebaut ist, geht nur `sudo axiom self-update --build`. Einmalige Einrichtung auf dem eigenen Rechner (der private Schlüssel verlässt ihn nur als GitHub-Geheimnis):

```bash
openssl genpkey -algorithm ed25519 -out axiom-release.pem
# öffentlicher Schlüssel als 64 Hexzeichen in die Datei des Repos (Zeile unter den Kommentaren):
printf '%s\n' "$(openssl pkey -in axiom-release.pem -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')" >> release-key.pub
# privaten Schlüssel als Geheimnis der Umgebung "release" hinterlegen (Umgebung `release` anlegen):
gh secret set AXIOM_SIGNING_KEY --env release --repo chandrilan/axiom-rs < axiom-release.pem
shred -u axiom-release.pem
git add release-key.pub && git commit -m "feat(selfupdate): release key" && git push origin main
```

Die Umgebung `release` hält den Signierschlüssel. Ein Pflichtprüfer (*Settings → Environments → release → Required reviewers*) ist möglich, aber nicht nötig: bei einem privaten Repository eines kostenlosen Kontos bietet GitHub ihn nicht an (Betreiber 2026-12-21, V-218 entfällt). Beide Architekturen werden gleichzeitig gebaut (V-217); der Lauf startet nur von Hand (`workflow_dispatch`).

Der Workflow `release` läuft in der Umgebung `release`. Das erste signierte Release wird noch von Hand oder per `--build` installiert, danach prüft jede Maschine selbst.

## Einen Sicherungsstand durchsuchen (V-139)

`sudo axiom restore mount [TAG] [ORDNER]` hängt die Archive eines Tages (AXIOM je Dienst und AIO) als einen Baum ein, schreibgeschützt und unter den ursprünglichen Pfaden; ohne Angaben der jüngste Tag (`latest`) unter `/mnt/axiom-stand`, z. B. `sudo axiom restore mount 2026-12-18 /mnt/stand` (V-224; `--to ORDNER` geht weiter). `sudo axiom restore mount --all` zeigt alle Tage auf einmal, je Tag ein Baum `/mnt/axiom-stand/<JJJJ-MM-TT>/` (V-222). Jedes Archiv einzeln liegt unter `<ORDNER>.parts/repo/<Archiv>`; später entstandene Archive erscheinen erst nach neuem Einhängen.

Danach wieder `sudo axiom restore umount [ORDNER]`: Solange etwas eingehängt ist, ist das Repository für Schreiber gesperrt und der Nachtlauf wartet. `--for 2h` hängt von selbst aus; ist dann noch ein Programm im Baum, bleibt er eingehängt. Der Monitor alarmiert zwei Stunden vor dem Nachtlauf oder nach 24 h (`backup:restore-mount`).

## Typische Störungen

Jede Meldung über einen Fehler nennt unten ihre Beweisdatei (`evidence/…`) und den Vorfall (`incident-…`) im Zustandsverzeichnis; der Vorfall nennt den Beweis und den Zustand der Maschine zum Zeitpunkt (Last, freier Speicher, Laufzeit). Kam eine Meldung bei niemandem an, sendet AXIOM sie beim nächsten Lauf erneut (DynDNS, Previews, Dienstwiederherstellung), der Monitor sendet `undelivered/` erneut.

| Symptom | Nachsehen / tun |
|---------|-----------------|
| Nachtbericht „The Pi runs AXIOM …, update the older one“, obwohl beide aktuell sind (2026-12-22) | Bis 0.8.1 meldete der Pi seine Version nur beim Ziehen. Ab 0.9.0 bei jedem Start, also alle 15 Minuten |
| `log matrix-auth-service: … Failed to fetch provider metadata` kurz nach dem nächtlichen Neustart (2026-12-22) | Authelia war noch nicht oben. Ein einzelner Fehler klingelt nicht mehr, er steht im Nachtbericht (V-288) |
| `[[monitor.upstream]]` meldet nie etwas, im `--dry-run` steht nur `upstream:NAME:fetch`, kein `…:image` (2026-12-22) | Bis 0.8.1 las AXIOM die Release-Nummer aus der Zieladresse, die GitHub nicht mehr liefert. Behoben danach |
| „Element Web: 2 is out“ (2026-12-22) | Release eines Teilprojekts (`module/banner/v2.2.0`), keine neue Version. Behoben nach 0.8.1; `axiom monitor hold` hilft nicht, die Meldung kommt einmal |
| `monitor log-sample` meldet bei jedem Container „cannot read the log“ (2026-12-22) | Bis 0.8.1: Docker kennt keine Tage. Mit `sudo axiom monitor log-sample 168h` statt `7d` aufrufen; behoben danach. Die Meldung nennt jetzt Dockers eigenen Fehlertext |
| Ein abstürzendes neues Image gilt nach dem Update als gesund und bleibt (GitHub-Test 2026-12-22) | Behoben mit V-274: direkt nach `compose up` steht ein solcher Container auf `running\|Up Less than a second`; erst ab 10 s Laufzeit (oder `healthy`) gilt er als gesund. Von Hand: `axiom updates history` |
| „Offsite transfer refused: … has too broad permissions“ bei jedem Pull nach einer hart beendeten Sitzung (GitHub-Test 2026-12-22) | Behoben mit V-274: der liegengebliebene Mount wird gelöst, bevor die Ordnerrechte geprüft werden. Ältere Version: `sudo umount /srv/axiom-offsite-export/<Ordner>` |
| Nextcloud-Papierkorb: „Failed to remove item from trashbin“, Ordner bleiben hängen (2026-12-22, Gruppenordner) | Dateien darin gehören nicht `www-data` (2026-12-22: `plan.py` aus docker-stacks hatte als root entpackt, dort seit 2026-12-22 behoben); `occ files:scan` ändert daran nichts. Prüfen: `sudo docker exec nextcloud-aio-nextcloud find /mnt/ncdata ! -user www-data`; nur diese übergeben (`… ! -user www-data -exec chown www-data:www-data {} +`, kein `chown -R` über alles: neue ctime, Borg liest alles neu), dann erneut löschen. Seit V-264 meldet AXIOM das selbst (`health:nextcloud:owner`, wöchentlich) |
| Echte Geheimnisse in einer Test-Fixture im Repo (2026-12-22: Aufzeichnung von `docker inspect` mit den Authelia- und SMTP-Werten) | Werte sofort am Dienst neu setzen (Entfernen aus dem Repo reicht nicht), Fixture schwärzen. `tests/fixtures_no_secrets.rs` lässt `make check` seither scheitern |
| Dienste nach der Nacht nicht oben | `axiom status`, dann `axiom boot recover`; Vorfall und Beweise im Zustandsverzeichnis |
| „Wartungssperre belegt“ | `axiom status` zeigt den Lauf; nicht von Hand in `/run/axiom/locks` eingreifen |
| Nach Strg+C oder `systemctl stop` steht „Status 127“, „could not run“ oder ein Vorfall | Behoben mit V-158: ein Abbruch endet als `interrupted` (Exit 128 plus Signal), ohne Vorfall und ohne Alarm; `axiom backup check` behält dabei sein früheres Ergebnis. Steht trotzdem ein Vorfall nach einem Abbruch, ist es ein Fehler: Auszug als Fixture melden |
| „AXIOM: a job failed without an alert“ mit „Another nightly run is active; this run was not started.“ (2026-12-20, zweiter Start während der Nacht) | Seit 0.4.1 keine Meldung mehr: ein Job, der nur wegen eines laufenden anderen nicht startet (Nachtsperre, Wartungssperre), zählt als bekannter Fehlschlag (`note_known_failure`); kommt die Meldung mit anderem Text, ist es ein echter stiller Fehlschlag |
| „Borg create failed with critical exit status 2 for rest“, Beweisdatei: „Archive …-rest already exists“ (2026-12-20, 0.3.1; Dienst `rest` plus Spiegel-Ziel) | Seit 0.4.1 hängt AXIOM die Pfade ohne Dienst an das Archiv eines Dienstes `rest` an; bei anderen Namen: Archivnamen eines Laufs müssen eindeutig sein, `sudo axiom backup run --dry-run` zeigt die Archive je Gruppe |
| AIO-Sicherung scheitert mit „Did not find borg.config file in the mastercontainer volume“ (Borg-Container Exit 1; 2026-12-20) | AIO ließ dann trotzdem die Container-Updates laufen; seit 0.4.3 sichert der erste Aufruf nur, die Updates folgen erst nach bestätigter Sicherung. `borg.config` ist die Kopie der Repo-Datei `config` unter `/mnt/docker-aio-config/data/` im Mastercontainer; ohne sie verweigert AIO jede Sicherung |
| Nextcloud nach dem Nachtlauf aus: `axiom aio status` meldet `stopped`, im Log „AIO is stopped; refusing to continue maintenance.“, `boot recover` sagt „nothing to recover“ (2026-12-20, 0.4.3) | Zwei Ursachen. Der erste AIO-Aufruf ohne `AUTOMATIC_UPDATES` (V-170, seit 0.5.2 gibt es nur noch einen Aufruf mit Backup und Updates, V-181) ließ AIO nach der Sicherung gestoppt; AXIOM startet AIO nach einem gescheiterten oder unbestätigten AIO-Schritt selbst (V-176, `START_CONTAINERS`, ohne Updates). Eine nicht verifizierte Recovery löschte ihren Laufmarker und fand beim nächsten Prüflauf nichts mehr (V-177); seit V-177 bleibt er stehen und der nächste Prüflauf versucht es erneut (drei Versuche je Boot, ein von Hand gestartetes `boot recover` bekommt ein neues Budget). Von Hand: `sudo axiom start aio` (ohne Updates; `sudo axiom stop aio` stoppt, hält den Monitor 60 Minuten an), danach `axiom aio status` und `axiom boot recover` |
| Die AIO-Sicherung dauerte Stunden (2026-12-20: 3 h 40 min, 722 GB gelesen, 0,9 GB neu), die Nachtmeldung „AIO backup read everything again“ erscheint (V-182) | Borg hat die ganzen Daten neu eingelesen, vermutlich weil sein Cache nach dem Umbenennen des Repository-Ordners nicht mehr passte (nicht belegt). Einmalig und harmlos; die nächste Sicherung ist wieder kurz. Ab zwei Stunden bei unter 2 % neuen Daten meldet AXIOM das selbst; bleibt die nächste Sicherung ebenfalls lang, `docker logs nextcloud-aio-borgbackup` ansehen |
| Eine Monitor-Mail führt unter „Other open problems“ Probleme auf, die schon behoben sind (2026-12-20) | Bis 0.4.2 stand ein im selben Lauf erledigtes Problem noch in der Liste, die Meldung „recovered“ folgte; ab 0.4.3 wird es nicht mehr genannt |
| Nachtbericht ohne Container-Updates, obwohl Container nach der Sicherung neu erstellt wurden (2026-12-20) | Der Neustart nach der Sicherung startet die vorher gezogenen Images; bis 0.4.2 prüfte nur der Schritt `updates` sie, und der brach am AIO-Tor ab. Ab 0.4.3 läuft die Container-Stufe auch dann: ohne Sicherung des Tages gehen sie auf das alte Image zurück |
| „run duration: a run has been active for N min“ (2026-12-20, 350–400 GB neue Daten aus Nextcloud in Immich, Phase `borg-create`) | Seit V-165 nur noch bei Stillstand (30 Minuten ohne Lesefortschritt von `borg`) oder nach 12 Stunden; sonst arbeitet der Lauf und endet von selbst (`sudo axiom status`, `sudo iostat -dxm 5 3`) |
| „backup:coverage“: N Pfade in keinem Sicherungsziel (Vorfall-Klasse: neuer Dienst oder neues Volume fehlt still im Backup, 2026-12-19) | `sudo axiom backup coverage` nennt die Pfade und den Dienst; jeden Pfad in `services.toml` oder die Sicherungsziele aufnehmen oder mit `sudo axiom backup coverage --ignore /pfad "Grund"` ausschließen (V-211); die Prüfung läuft wöchentlich, solange sie grün ist, sonst bei jedem Lauf |
| Compose-Projekt (z. B. caddy, searxng) wird nicht aktualisiert, sein Container ist Tage alt (Vorfall-Klasse: Update-Abdeckung schrumpft still; V-080 ersetzte Watchtower durch die verwaltete Liste, 2026-12-21) | Seit V-215 zieht und startet `updates` alle laufenden Compose-Projekte, nicht nur die verwalteten. Ein Projekt, das nicht aktualisiert werden kann (relativer Pfad, Datei fehlt, mehrere Dateien), meldet „AXIOM container update skipped projects“ mit dem Grund; Datei reparieren oder in `[updates] exclude` eintragen. Alter prüfen: `docker ps --format 'table {{.Names}}\t{{.RunningFor}}\t{{.Image}}'` |
| „offsite transfer refused: /srv/axiom-offsite-export/<Ordner> is missing“, der Pi meldet rsync-Status 12 (2026-12-19, nach dem Umbenennen des Repository-Ordners) | AXIOM legt den Ordner seit V-161 vor der Sitzung selbst an (root, 0700), solange `/srv` und `/srv/axiom-offsite-export` in Ordnung sind; bleibt die Meldung, nennt sie den eigentlichen Mangel (Eigentümer, Rechte, Datei statt Ordner) |
| Sieben offene Probleme in `axiom status` nach einer Pause oder einem ausgefallenen Nachtlauf (2026-12-20) | Eine Ursache: `run missed`; die Folgen (`backup manual-borg`, `aio-borg`, `timeshift`, `archives`, `borgcheck`) stehen in `axiom monitor status` darunter und melden sich nicht einzeln. Ein gewollter Aufschub: `sudo axiom schedule pause nightly --for 2d --reason "…"`; das Alter der Sicherungen zählt dann ab dem Ende der Pause |
| „a job failed without an alert … no error text“ stündlich (GitHub-Spiegel, 2026-12-19) | Behoben mit V-159: ein schon gemeldeter Fehler wird von der Sicherheitsleine nicht wiederholt; der Grund steht in `axiom github-mirror status` |
| Sicherung, Updates und Pull „pausieren“, `AXIOM Borg data verification started` im Info-Raum (V-150) | Eine Vollprüfung läuft (bis 72 h); `axiom backup check` zeigt sie, der Nachtbericht nennt die Schritte „postponed“. Es ist nichts zu tun; nach dem Ende holt der nächste Nachtlauf auf. Hängt sie, nennt der Alarm „borg is taking very long“ die Grenze |
| `AXIOM backup waits for a foreign process` (V-150) | Ein von Hand gestartetes `borg` hält das Repository (Prozess steht in der Meldung); AXIOM wartet, erinnert nach 6 h und alarmiert nach 24 h. Beenden oder fertig werden lassen; AXIOM greift nicht in fremde Prozesse ein |
| Monitor meldet `job:<name>` | Der vom Takt gestartete Job endete beim letzten Lauf mit Fehlercode (Datei `job-result-<name>` im Zustandsverzeichnis); `axiom history` und der Vorfallsordner zeigen den Grund; der nächste erfolgreiche Lauf löscht die Meldung |
| Monitor still, obwohl etwas kaputt ist | `axiom monitor status`: steht ein `hold`? `axiom monitor release` |
| Takt läuft nicht | `systemctl status axiom-tick.timer`, `axiom check`, `axiom schedule check` |
| Fehler in `schedule.conf` | der Takt nimmt dann alle Standards; `axiom schedule check` zeigt die Zeile |
| Neue Version verursacht Probleme | `sudo axiom self-update --rollback` |
| `self-update` meldet „No release key“ oder „does not match … under the release key“ | kein oder ein anderer Schlüssel im Binary als der des Release: Einrichtung unter „Release-Schlüssel einrichten“; bis dahin `sudo axiom self-update --build` |
| Nachtbericht „pull: FAILED (exit status 1)“ nach etwa 25 s, danach „Containers no report“ (2026-12-21: `henrygd/beszel` meldete `unauthorized: authentication required`) | Kein Container-Update in dieser Nacht, Backup lief weiter. Grund im Log: `grep -n -B2 -A6 'failed after' /var/log/axiom/axiom.log \| tail -40` (die `OUT`-Zeilen stehen nach der Ergebniszeile). `unauthorized` bei einem öffentlichen Image: meist kurzzeitig bei Docker Hub (2026-12-21: derselbe Pull klappte danach, keine Anmeldung nötig); sonst Anmeldung in `/root/.docker/config.json` abgelaufen oder Image umgezogen/privat; `sudo docker pull <voller Name>` zeigt es sofort. Seit 0.6.1 (V-220, V-221) nennt der Bericht Projekt und Grund, ein zweiter Versuch folgt nach einer Minute, und die übrigen Projekte werden trotzdem aktualisiert. Von Hand: `sudo axiom updates pull` |
| Offsite-Pull bricht nach über einer Stunde ab (Pi: „Timeout, server … not responding“, Server: rrsync Status 13 etwa 14 Minuten später, kein „session closed“ in `journalctl -u ssh`) | Der Router trennt täglich kurz (am Heimanschluss gegen 05:56, mit neuer IP und neuem IPv6-Präfix) und reißt lange Netzvorgänge ab. Es ist nichts zu tun: der nächste Start nach höchstens 15 Minuten setzt fort, gemeldet wird erst der dritte Fehlschlag in Folge (V-188). Prüfen, wenn es öfter vorkommt: `/var/lib/offsite-pull/evidence` auf dem Pi, Router-Ereignisse, `grep -i dyndns /var/log/axiom/axiom.log` auf dem Server |
| „AXIOM updates blocked by AIO state“ mit `state: unhealthy` direkt nach dem AIO-Backup (2026-12-18: AIO ersetzte den Mastercontainer, Nextcloud war beim Prüfen noch im Hochfahren), danach „Monitoring: run missed“ | Zuerst `axiom status` und `axiom boot recover` (der unfertige Lauf-Marker blockiert den nächsten Lauf); danach `docker inspect --format '{{json .State.Health}}' nextcloud-aio-apache` und `nextcloud-aio-nextcloud`, `axiom aio status`. Ist alles wieder `healthy` und `occ status` zeigt `maintenance: false`, war es das Hochfahren; AXIOM wartet auf `unhealthy` heute nicht und startete in dieser Nacht trotzdem neu (Vorschlag: V-135). Was AIO geändert hat, zeigen die Image-IDs vor dem Lauf im Log (`grep -F <Lauf-ID> /var/log/axiom/axiom.log`) gegen `docker inspect` jetzt; seit 2026-12-18 merkt sich AXIOM Version und Images selbst (`aio-record`) und meldet ein Update beim nächsten Lauf, `updates pull` auch das einer unfertigen Nacht (umgesetzt, V-136: `aio-record`, Ereignis `wtc`) |
| „backup aio-borg: no confirmed AIO backup for 36 h“, obwohl AIO „Daily backup successful“ meldete (2026-12-18 16:20) | Der Marker wird erst nach der Prüfung `unhealthy → idle` nach dem Backup gesetzt; brach sie ab (V-135), blieb er alt. Mit V-135 wartet AXIOM; bis dahin: `axiom status`, `docker inspect` der AIO-Container prüfen, und ob im AIO-Protokoll „Daily backup successful“ steht. Seit V-145 wird der Marker schon nach der Borg-Bestätigung gesetzt |
| „AXIOM app update failed … unknown format (occ app:update --showonly)“ (2026-12-20: occ sagte „All apps are up-to-date or no updates could be found“) | Die Meldung zeigt jetzt die ersten Zeichen der Ausgabe; `sudo docker exec -u www-data nextcloud-aio-nextcloud php occ app:update --all --showonly` zeigt den Text selbst. Bekannte „alles aktuell“-Texte gelten als leere Liste (V-210) |
| „mount: … wrong fs type, bad option, bad superblock on overlay“ bei `axiom restore mount` (2026-12-21, zehn Archive, Debian 13 mit Kernel 6.12; die Meldung hieß fälschlich „borg failed“, `dmesg` blieb leer) | Das neue Mount-Interface von util-linux liefert bei einer Optionszeichenfolge über 256 Zeichen `EINVAL` ohne Kernel-Meldung. Seit V-225 baut AXIOM den Baum aus kurzen Verweisen (`lowerdir=0:1:2…`), die Grenze ist damit weit weg; Fehlermeldungen nennen das fehlgeschlagene Programm. Von Hand mit langen Pfaden: `sudo env LIBMOUNT_FORCE_MOUNT2=always mount …`; dann steht der Grund in `dmesg` |
| Zustandsformat „zu neu“ | die Datei wurde von einer neueren Version geschrieben; nur `self-update`, `diagnose` und `check` laufen noch |
| Ein langer Borg- oder AIO-Aufruf läuft „ohne dass sich etwas tut“ (2026-12-20, 19-Minuten-AIO-Aufruf) | `sudo axiom status` zeigt eine Zeile `progress <name>: running … · borg read … written …` (alle 10 Minuten neu); bewegt sich 30 Minuten nichts, kommt der Alarm „a long call shows no progress“ und der Incident `stalled-<name>`. Der Aufruf wird nicht abgebrochen. Die Zeile nennt auch, wie lange derselbe Aufruf beim letzten Mal dauerte; eine Gesamtgröße kennt keiner der beiden |
| `backup coverage` meldet ein Volume „in no backup target“, das leer ist und bei jedem neuen Container eine neue ID hat (2026-12-20, `immich-postgres`, 8 KB) | Ein Image mit `VOLUME`-Zeile (Postgres ab 18: `/var/lib/postgresql`) legt ein anonymes Volume an, obwohl die Daten im benannten Volume darunter liegen. Seit V-175 meldet `coverage` ein solches leeres Volume nicht mehr, solange das Volume darunter gedeckt ist; enthält es eine Datei, bleibt es ein Fund (dann liegen Daten dort, die kein Backup erreicht) |
| `config.toml: duplicate key` nach dem Eintragen eines Werts (2026-12-22) | Der Schlüssel steht schon leer (`""`) in der Datei: die leere Zeile entfernen oder dort ausfüllen |

## Große Versionssprünge

`axiom versions notes` zeigt Checklisten für Debian, Nextcloud und andere Dienste (Quelle: [major-upgrades.md](major-upgrades.md)). Die Nachtmeldung weist auf Major-Sprünge von Nextcloud hin und auf Sprünge jeder Software in `/etc/axiom/versions.d`, die seit der letzten Nacht installiert wurden (bei `notify = "major"` nur Major, sonst auch Minor; V-262); das ist ein Hinweis, kein Alarm.
