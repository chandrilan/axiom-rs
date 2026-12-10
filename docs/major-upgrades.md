# Major-Upgrades: was man als Admin kurz gegenprüft

Bewusst kurz: nur die Stellen, an denen ein Major-Wechsel erfahrungsgemäß etwas ändert und AXIOM oder der Betrieb betroffen sein kann. Kein Pflichtprogramm, keine Automatik. Der Befehl `axiom upgrade-notes` (Vorschlag V-009) soll diese Listen ausgeben. AXIOM-Parser scheitern bei unbekannter Ausgabe laut (Grundsatz Phase D), ein stilles Weiterlaufen mit falschen Werten ist nicht vorgesehen.

## Nextcloud AIO (Nextcloud-Major oder AIO-Major)

Vorher
- Aktuelles AIO-Tagesbackup bestätigt (das Tor im Update-Lauf verlangt es ohnehin).
- Release-Notes der Zielversion (Nextcloud und AIO) lesen; Major-Stufen nicht überspringen, immer eine nach der anderen.
- Drittanbieter-Apps auf Kompatibilität mit der Zielversion ansehen.

Nachher
- `axiom aio status` ist `idle`; `occ status` zeigt die erwartete Version.
- Apps: `occ app:list` auf deaktivierte oder inkompatible Apps prüfen (inkompatible werden abgeschaltet).
- Admin-Übersicht in Nextcloud auf neue Sicherheits- und Einrichtungswarnungen ansehen.
- Stichprobe: Anmeldung, Sync-Client, Talk, Office-Anbindung.
- Reverse-Proxy (Caddy): Hinweise der AIO-Doku zur Zielversion (Header, `.well-known`-Pfade).
- Berührungspunkte AXIOM: `occ status`, `occ app:update --all --showonly`, `occ app:list --output=json`, Mastercontainer-Zustand per `docker inspect`. Weicht eine Ausgabe ab, scheitert AXIOM laut; dann Fixture neu aufnehmen (siehe unten).

## Debian-Release (Major)

AXIOM führt keinen Release-Wechsel aus; der Nachtlauf macht nur `dist-upgrade` innerhalb des Releases. Der Wechsel ist Handarbeit.

Vorher
- Abschnitt „Upgrading“ der Release Notes lesen.
- Frisches Timeshift-Schnappschuss und Borg-Backup; Nachtlauf in dieser Zeit nicht laufen lassen.
- Fremdquellen (Docker, CrowdSec): unterstützt das Repo die neue Release, Suite-Name in den Quellen anpassen.

Nachher
- Konfigurationsdateien: `.dpkg-dist`/`.dpkg-new` unter `/etc` prüfen (der Nachtlauf behält bei Rückfragen die alte Datei).
- `axiom tools check` lesen: neue Versionen von borg, docker, compose, needrestart, rsync, btrfs, smartctl, cscli.
- `axiom health run`: RAID, SMART, `smartd` aktiv, Mounts, Docker-Dienst.
- Ein Probelauf `axiom updates` ohne Ausführung (Simulation): erkennt der Parser die neue `apt`-Ausgabe?
- Fixtures: lesende Aufnahme (`docs/verhalten/fixtures.md`) neu laufen lassen und mit `tests/fixtures/srv` vergleichen; Abweichungen sind neue Parser-Tests.
- Pi ebenso, zeitlich getrennt vom Server.

## Werkzeug-Major

| Werkzeug | Worauf achten |
|----------|---------------|
| borg | Repo-Format und Kompatibilität zwischen Major-Linien; Server und Pi (Offsite) nicht auf unterschiedliche, untereinander unverträgliche Linien bringen; Passphrasen und Archivliste lesen |
| docker / compose | Ausgabeformat von `compose ps`, `config --services`, `inspect`; Verhalten beim Stoppen/Starten der verwalteten Dienste |
| rsync / rrsync | Format von `--stats`; Aufrufweise von `rrsync` im Offsite-Pfad |
| btrfs-progs, timeshift | Ausgabe von `btrfs`-Befehlen und Snapshot-Liste (Offsite, Aufbewahrung) |
| smartmontools | Ausgabe von `smartctl`; Basiswerte der Platten (`smart-baseline`) bleiben vergleichbar |
| cscli (CrowdSec) | Hub-Aufrufe (`hub update`, `hub upgrade`) und Dienstneustart |
| needrestart | Ausgabe von `needrestart -b -r l` (Reboot-Entscheidung) |

Nach dem Wechsel: `axiom tools check` lesen, dann den betroffenen Bereich einmal gezielt anstoßen (`--dry-run` wo vorhanden).

## Docker-Images der Stacks (schwebende `:latest`-Tags)

Die Tags bleiben bewusst schwebend (Betreiber); gerade deshalb kommt ein Major-Sprung ohne Ankündigung. Punkte, die dabei erfahrungsgemäß brechen:

| Dienst | Worauf achten |
|--------|---------------|
| Datenbanken (Postgres, MariaDB) | Ein Major-Wechsel liest das alte Datenverzeichnis nicht mehr (Postgres) bzw. verlangt ein Upgrade der Daten; sicherer Weg: Dump, neues Volume, Restore. Der Dienst startet sonst gar nicht oder bricht ab. Vorher Backup bestätigt |
| Authelia | Konfigurationsschlüssel werden zwischen Versionen umbenannt oder entfernt; Release-Notes („Breaking changes“) lesen, Konfiguration prüfen, OIDC-Anmeldung der Apps nach dem Start probieren |
| Synapse und MAS (Matrix) | Konfigurationsmigrationen und Datenbank-Schema; Föderation und ein Anmeldetest nach dem Start; Element und Cinny gegenprüfen |
| Caddy | Caddyfile-Syntax und Plugins; `caddy validate` vor dem Neustart, Zertifikate bleiben im Volume |
| Vaultwarden | Datenbank im Backup, Tresorexport als zusätzliche Sicherheit vor Majors; Web-Tresor im Browser öffnen |
| WordPress | PHP-Version des Images, Plugins und Themes (die Nachtmeldung nennt Major.Minor-Wechsel) |
| Watchtower | Läuft selten und mit Docker-Socket-Zugriff; nach einem Lauf die Nachtmeldung lesen, ob ein Image-Major dabei war |

Nach dem Sprung: Container läuft und ist gesund, Anmeldung über Authelia funktioniert, die Endpunkt-Prüfungen im Update-Lauf sind grün.

## Externe Dienste und Zugänge

- **FRITZ!Box**: Ein FRITZ!OS-Update kann die SOAP-Antworten ändern (DynDNS liest die WAN-Adresse darüber); danach `axiom dyndns status`.
- **INWX-API, IP-Dienste**: Schnittstellenänderungen oder Abschaltungen zeigen sich als DynDNS-Fehler; Anbieterhinweise (Mail) lesen.
- **Mail-Anbieter** (geplanter Wechsel von GMX): SMTP-Ziel, Anmeldeverfahren und Ersatzkette der Meldungen (Matrix → Mail → Datei) mit einer Testmeldung prüfen.
- **Matrix-Zustellung**: Nach Synapse-Major eine Testmeldung auslösen, weil die wichtigste Meldung darüber läuft.
- **GitHub**: Deploy-Keys und Release-Download des Selbstupdates; Zugriff nach Änderungen der Anmeldeverfahren probieren.

## Raspberry Pi

- Pi-OS-Release (Debian-Basis) wie beim Server: Release Notes, Werkzeugliste (`axiom tools check` auf dem Pi), Offsite-Lauf einmal beobachten.
- `rsync`/`rrsync`, `btrfs` und `borg` auf Server und Pi müssen zueinander passen (siehe Werkzeug-Major).
- Firmware oder Bootloader des Pi: danach Neustart und `offsite-pi`-Disk-Check.

## Lebensende (End of Life)

Kein Major-Wechsel, aber derselbe Anlass: Debian-Release, Nextcloud-Major und die PHP-Version darin bekommen irgendwann keine Sicherheitsupdates mehr. Ein bis zwei Mal im Jahr kurz nachsehen, ob eine der laufenden Versionen ausläuft, und den Wechsel rechtzeitig einplanen, statt ihn unter Druck zu machen.

## AXIOM selbst

- Rust-Toolchain und Abhängigkeiten: `cargo deny` meldet bekannte Lücken; Edition und Toolchain nur bewusst anheben (`rust-toolchain.toml`).
- `self-update`: vorheriges Binary bleibt als Rückfall; nach einem Update einen Lesebefehl (`axiom status`) ausführen, bevor der nächste Nachtlauf kommt.
- Zustands- und Konfigurationsformate (SQLite-Schema, TOML): Änderungen immer mit Migration und Sicherungskopie des Alten (wie bei `config migrate`).

