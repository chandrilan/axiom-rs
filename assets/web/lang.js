// Languages of the web cockpit. The English text is the key; {0}, {1} are the
// values in its order. German is the only translation so far.
'use strict';
const AX = (() => {
const DE = {
  // Scene, world, outside
  'Origin': 'Herkunft', 'Outwards': 'Nach außen', 'Smaller': 'Kleiner', 'Larger': 'Größer', 'Whole map': 'Ganze Karte', 'Flat': 'Flach', 'In space': 'Räumlich', 'Full screen': 'Vollbild', 'Leave full screen': 'Vollbild verlassen', 'Map': 'Karte', 'Play the night': 'Nacht abspielen', 'Pause': 'Pause', 'Time of the night': 'Zeit der Nacht',
  'Every point is a request, a good minute ago.': 'Jeder Punkt ist eine Anfrage von vor gut einer Minute.', 'Every point is a request, a moment ago.': 'Jeder Punkt ist eine Anfrage, gerade eben.', 'Drag to turn, two fingers or the right button to move, double click to go near.': 'Ziehen dreht, zwei Finger oder rechte Maustaste verschieben, Doppelklick geht nah heran.',
  'Requests, processor and temperature of the last hour': 'Anfragen, Prozessor und Temperatur der letzten Stunde', 'requests a minute': 'Anfragen pro Minute', 'temperature': 'Temperatur', '7 days': '7 Tage', 'Connections to the outside': 'Verbindungen nach außen',
  'By the lists of the address registries, which lie on the server. No address is looked up elsewhere.': 'Nach den Listen der Adressvergabestellen, die auf dem Server liegen. Keine Adresse wird anderswo nachgeschlagen.', 'Requests by country': 'Anfragen nach Land', '{0} from outside, most from {1}': '{0} von außen, die meisten aus: {1}', 'Nobody from outside': 'Niemand von außen', '{0} requests, {1} addresses, {2} attack attempts, {3} failed': '{0} Anfragen, {1} Adressen, {2} Angriffsversuche, {3} fehlgeschlagen', 'Country unknown': 'Land unbekannt',
  'Who talks to the outside': 'Wer nach außen spricht', 'Connections that began here, open at this moment, and the most at the same time in 24 hours.': 'Verbindungen, die von hier ausgingen: gerade offen und die meisten gleichzeitig in 24 Stunden.', 'The kernel does not show its table of connections, so only open TCP connections of the containers are counted, without DNS.': 'Der Kernel zeigt seine Verbindungstabelle nicht, deshalb zählen nur offene TCP-Verbindungen der Container, ohne DNS.', 'No connection was seen yet.': 'Noch keine Verbindung gesehen.', 'The server itself': 'Der Server selbst', 'up to {0} in 24 h': 'bis {0} in 24 h', 'Web and package sources': 'Web und Paketquellen', 'Mail': 'Mail', 'Other ports': 'Andere Ports', 'Time': 'Uhrzeit',
  // Static page
  'Overview': 'Übersicht', 'Server': 'Server', 'Backup': 'Backup', 'View': 'Ansicht', 'Show it simply': 'Einfach anzeigen', 'Show it exactly': 'Technisch anzeigen', 'Design: like the device': 'Design: wie das Gerät', 'Design: light': 'Design: hell', 'Design: dark': 'Design: dunkel', 'Download the raw data': 'Rohdaten herunterladen', 'Download the daily history': 'Tagesverlauf herunterladen',
  'What fails': 'Was fehlschlägt', 'The same path with the same answer is one line. Seven days.': 'Gleicher Pfad mit gleicher Antwort ist eine Zeile. Sieben Tage.', 'What is slow': 'Was langsam ist', 'Typical time per path in 24 hours, asked for at least three times.': 'Übliche Dauer je Pfad in 24 Stunden, mindestens dreimal gefragt.',
  'once, {0}': 'einmal, {0}', 'first {0}, last {1}': 'zuerst {0}, zuletzt {1}', 'asked by the server itself': 'vom Server selbst gefragt', 'No failed request in seven days.': 'Keine fehlgeschlagene Anfrage in sieben Tagen.', '{0} requests, slowest {1} ms': '{0} Anfragen, langsamste {1} ms', 'Nothing was asked for three times.': 'Nichts wurde dreimal gefragt.',
  'Without the server itself': 'Ohne den Server selbst', '{0} to yesterday': '{0} zu gestern', '{0} to last week': '{0} zur Vorwoche', '{0} times': '{0}-mal so viel', 'No access logs are set up': 'Es sind keine Zugriffslogs eingerichtet',
  'Every day since the beginning': 'Jeder Tag seit Beginn', 'Requests per day': 'Anfragen pro Tag', '{0} requests so far. Nothing is deleted, old days are packed; all data together take {1}.': '{0} Anfragen bisher. Nichts wird gelöscht, alte Tage werden gepackt; alle Daten zusammen belegen {1}.', 'All': 'Alle', 'highest {0}': 'höchstens {0}', 'The first line needs two days.': 'Die erste Linie braucht zwei Tage.',
  'How long every step takes': 'So lange dauert jeder Schritt', 'gets longer, usual were {0}': 'wird länger, üblich waren {0}', 'usual {0}': 'üblich {0}',
  'RAM': 'RAM', 'Working memory, not space on the disks. The kernel uses what is free for files and gives it back at once.': 'Arbeitsspeicher, nicht Platz auf den Platten. Was frei ist, nutzt der Kernel für Dateien und gibt es sofort wieder her.', '{0} of {1} RAM are really used': '{0} von {1} RAM sind wirklich belegt', 'Other containers': 'Andere Container', 'System and AXIOM': 'System und AXIOM', 'Files kept in RAM, free at once': 'Dateicache, sofort frei', 'Files kept in RAM': 'Dateicache', 'Empty': 'Leer', 'Empty RAM': 'Leerer RAM', 'RAM in the server': 'RAM im Server', 'RAM used': 'RAM belegt', 'Moved to the disk (swap)': 'Auf die Platte ausgelagert (Swap)',
  'The server over months': 'Der Server über Monate', 'Average of every day, the lighter area shows the lowest and highest minute.': 'Mittel jedes Tages, die helle Fläche zeigt die niedrigste und höchste Minute.',
  'Live map': 'Karte', 'Traffic': 'Zugriffe', 'One day': 'Ein Tag', 'Nights': 'Nächte', 'Storage': 'Speicher', 'Machine': 'Server', 'All values': 'Alle Werte', 'Loading': 'Lädt', 'Lock': 'Sperren',
  'Reading the state of the server': 'Der Stand des Servers wird gelesen',
  'From the access logs: who came, what the answer was, and which service gave it. Select a name to follow only that. Bands are drawn by the square root, so that small ones stay visible.': 'Aus den Zugriffslogs: wer kam, wie die Antwort ausfiel und welcher Dienst sie gab. Ein Klick auf einen Namen zeigt nur diesen Weg. Die Breite folgt der Quadratwurzel, damit auch Kleines sichtbar bleibt.',
  'How the services answered': 'So haben die Dienste geantwortet', 'Service': 'Dienst', '24 hours': '24 Stunden', 'Requests': 'Anfragen', 'Typical': 'Üblich', 'Slowest 5 %': 'Langsamste 5 %', 'Failed': 'Fehlgeschlagen', 'Sent': 'Gesendet',
  'Who looked for weak spots': 'Wer nach Schwachstellen suchte',
  'One day, everything on one axis': 'Ein Tag auf einer Zeitachse', 'Move over it: what happened at the same moment stands in one line.': 'Fahr darüber: Was im selben Moment passierte, steht untereinander.', 'Time of day': 'Uhrzeit', 'Measurements of the last 24 hours': 'Messwerte der letzten 24 Stunden',
  'What AXIOM works out from it': 'Was AXIOM daraus schließt', 'Calculated from the data on this page. Nothing here sends an alert or changes anything.': 'Berechnet aus den Daten dieser Seite. Nichts davon löst eine Meldung aus oder ändert etwas.',
  'Last night': 'Letzte Nacht', 'Replay on the map': 'Auf der Karte abspielen', 'Now': 'Jetzt', 'Stop': 'Anhalten', 'The last nights': 'Die letzten Nächte', 'Select a night to see how it went.': 'Wähle eine Nacht, um ihren Ablauf zu sehen.',
  'Used space in percent, measured every night, with a forecast where a disk grows steadily.': 'Belegter Platz in Prozent, jede Nacht gemessen, mit Vorhersage, wo eine Platte stetig wächst.',
  'Jobs': 'Aufgaben', 'Versions': 'Versionen', 'What happened': 'Was passiert ist', 'The usual range comes from the last week. What leaves it stands first.': 'Der übliche Bereich stammt aus der letzten Woche. Was ihn verlässt, steht vorn.', 'Search a value': 'Wert suchen',
  'Sections': 'Abschnitte', 'Connections shown': 'Gezeigte Verbindungen', 'Latest requests': 'Neueste Anfragen',
  // Map
  'System disk': 'Systemplatte', 'Data disk': 'Datenplatte', 'Backup disk': 'Backup-Platte', 'Second copy': 'Zweitkopie', 'Internet': 'Internet',
  '{0} requests': '{0} Anfragen', 'outside': 'außen', '{0} of {1} missing': '{0} von {1} fehlen', 'taken down': 'abgebaut', 'running': 'läuft', '{0} containers': '{0} Container', '{0} % used': '{0} % belegt', '{0} % last night': '{0} % letzte Nacht', 'not mounted': 'nicht eingehängt', 'none yet': 'noch keine',
  'Entrance': 'Eingang', 'Login': 'Anmeldung', 'Services': 'Dienste', 'Databases': 'Datenbanken', 'Disks': 'Platten', 'Off-site': 'Außer Haus', '{0} DB': '{0}-DB',
  'Behind {0}': 'Hinter {0}', 'partly': 'teilweise', 'completely': 'vollständig',
  'Everything': 'Alles', 'Dependencies': 'Abhängigkeiten', 'Backup and copies': 'Backup und Kopien',
  'Running': 'Läuft', 'Partly running': 'Läuft teilweise', 'Stopped': 'Gestoppt', 'Unhealthy': 'Nicht gesund', 'Starting': 'Startet', 'Unknown': 'Unbekannt', 'unknown': 'unbekannt', 'Nearly full': 'Fast voll', 'Mounted': 'Eingehängt',
  'between two steps': 'zwischen zwei Schritten', 'This step failed after {0}.': 'Dieser Schritt schlug nach {0} fehl.', 'This step took {0}.': 'Dieser Schritt dauerte {0}.',
  'Docker gives no answer': 'Docker antwortet nicht', '{0} needs a look': '{0} braucht einen Blick', '{0} need a look': '{0} brauchen einen Blick', 'The last backup is {0} old': 'Das letzte Backup ist {0} alt', 'No backup is known yet': 'Noch kein Backup bekannt',
  'Everything runs, one thing is open': 'Alles läuft, eine Sache ist offen', 'Everything runs, {0} things are open': 'Alles läuft, {0} Sachen sind offen', 'Everything runs. A restart is waiting.': 'Alles läuft. Ein Neustart steht an.', 'Everything runs. Nothing needs you.': 'Alles läuft. Nichts braucht dich.',
  'The last night ended at {0}: {1}.': 'Die letzte Nacht endete um {0}: {1}.', 'good': 'gut', 'failed': 'fehlgeschlagen', 'not run': 'nicht gelaufen', 'An update becomes active with the next restart.': 'Ein Update wird erst mit dem nächsten Neustart aktiv.',
  '{0} of {1}': '{0} von {1}', 'services up': 'Dienste laufen', 'since the last backup': 'seit dem letzten Backup', 'since the second copy': 'seit der Zweitkopie', 'since the last start': 'seit dem letzten Start', 'processor': 'Prozessor', 'memory': 'Speicher', 'since {0}': 'seit {0}', '{0} days': '{0} Tage',
  'Requests, 24 h': 'Anfragen, 24 h', 'Typical answer': 'Übliche Antwort', 'Processor': 'Prozessor', '{0} % of a core': '{0} % eines Kerns', 'Memory': 'Arbeitsspeicher', 'Used': 'Belegt', 'Free': 'Frei', 'Size': 'Größe', 'Last copy': 'Letzte Kopie', 'Last session': 'Letzte Sitzung', 'AXIOM there': 'AXIOM dort', 'Addresses, 24 h': 'Adressen, 24 h', 'Scanners': 'Scanner', 'Connected with': 'Verbunden mit',
  // Traffic
'Server itself': 'Server selbst', 'At home': 'Zuhause', 'Named devices': 'Benannte Geräte', 'Outside: browsers': 'Von außen: Browser', 'Outside: apps': 'Von außen: Apps', 'Outside: other programs': 'Von außen: andere Programme', 'Matrix federation': 'Matrix-Föderation', 'Attack attempts': 'Angriffsversuche', 'Bots': 'Bots', 'What the groups mean': 'Was die Gruppen bedeuten', 'unnamed': 'ohne Namen', 'The server': 'Der Server',
  'Containers and AXIOM that call a service by its public name. This traffic never leaves the house.': 'Container und AXIOM, die einen Dienst über seine öffentliche Domain aufrufen. Dieser Verkehr verlässt das Haus nicht.',
  'Every device in the home network, whatever program, also with a public IPv6 address.': 'Alle Geräte im Heimnetz, egal welches Programm, auch mit öffentlicher IPv6-Adresse.',
  'Addresses with a name in web.devices of config.toml.': 'Adressen mit einem Namen unter web.devices in config.toml.',
  'Not from home, and the program says that it is a browser.': 'Nicht aus dem Heimnetz, das Programm meldet sich als Browser.',
  'Not from home, a known app such as Nextcloud, Immich, Element or Bitwarden.': 'Nicht aus dem Heimnetz, bekannte App wie Nextcloud, Immich, Element oder Bitwarden.',
  'Not from home, any other program.': 'Nicht aus dem Heimnetz, jedes andere Programm.',
  'Matrix servers of others that exchange messages with yours.': 'Fremde Matrix-Server, die mit deinem Nachrichten austauschen.',
  'Search engines and link previews, by their own words.': 'Suchmaschinen und Linkvorschauen, nach eigener Angabe.',
  'Asked for paths that only somebody looking for weak spots wants, such as /.env.': 'Fragten nach Pfaden, die nur jemand auf Schwachstellensuche will, etwa /.env.',
  'Other services': 'Andere Dienste',
  'Answered': 'Beantwortet', 'Sent to login': 'Zur Anmeldung', 'Not found': 'Nicht gefunden', 'Refused': 'Abgewiesen', 'Cancelled by the client': 'Vom Client abgebrochen',
  'A device of yours': 'Eins deiner Geräte', 'Someone at home': 'Jemand zu Hause', 'An app': 'Eine App', 'A browser': 'Ein Browser', 'A Matrix server': 'Ein Matrix-Server', 'A bot': 'Ein Bot', 'A scanner': 'Ein Scanner', 'Someone': 'Jemand',
  'asked {0} for {1}': 'fragte {0} nach {1}', 'sent to {0}: {1}': 'schickte an {0}: {1}', 'deleted in {0}: {1}': 'löschte in {0}: {1}', 'open': 'offen',
  '{0} requests in a day, {1} % from people and their apps': '{0} Anfragen an einem Tag, {1} % von Menschen und ihren Apps', 'No requests in the last day': 'Keine Anfragen am letzten Tag',
  'requests': 'Anfragen', 'sent out': 'gesendet', 'typical answer': 'übliche Antwort', 'slowest 5 %': 'langsamste 5 %', 'unreadable lines': 'unlesbare Zeilen', 'Last hour': 'Letzte Stunde', 'Show all again': 'Wieder alles zeigen', 'Nothing matches this choice.': 'Dazu gibt es nichts.',
  '{0} requests from {1} to {2}, {3} answered. Tried {4}.': '{0} Anfragen von {1} bis {2}, {3} beantwortet. Versucht: {4}.', 'Show': 'Zeigen', 'Nobody in the last 24 hours.': 'Niemand in den letzten 24 Stunden.',
  // Day and conclusions
  'Slowest 5 % of answers': 'Langsamste 5 % der Antworten', 'Warmest disk': 'Wärmste Platte', 'Sent out': 'Gesendet', 'no planned work': 'keine geplante Arbeit', 'none': 'nichts',
  'During the backup {0} requests of people failed': 'Während des Backups schlugen {0} Anfragen von Menschen fehl', 'The backup disturbed nobody more than usual': 'Das Backup störte niemanden mehr als sonst',
  '{0} requests of people and their apps fell into the {1} of the backup, {2} % of them failed (whole day {3} %).': '{0} Anfragen von Menschen und ihren Apps fielen in die {1} des Backups, {2} % davon schlugen fehl (ganzer Tag {3} %).', 'The same time from {0} had {1}.': 'Dieselbe Zeit ab {0} hatte {1}.', 'No time of the night was clearly quieter.': 'Keine Zeit der Nacht war deutlich ruhiger.',
  'Access logs and nightly run': 'Zugriffslogs und Nachtlauf', 'Access logs': 'Zugriffslogs', 'Access logs and processor': 'Zugriffslogs und Prozessor', 'Nightly measurements': 'Nächtliche Messungen',
  '{0} attempts to find a weak spot': '{0} Versuche, eine Schwachstelle zu finden', '{0} alone sent {1} requests between {2} and {3}.': '{0} allein schickte {1} Anfragen zwischen {2} und {3}.', '{0} of them got a normal answer, worth a look.': '{0} davon bekamen eine normale Antwort, das ist einen Blick wert.', 'None of them got a normal answer.': 'Keine davon bekam eine normale Antwort.',
  '{0} sends {1} % of all data': '{0} sendet {1} % aller Daten', '{0} of {1} in 24 hours. The busiest hour began at {2}:00.': '{0} von {1} in 24 Stunden. Die belebteste Stunde begann um {2}:00.',
  'A busy processor slows the answers': 'Ein ausgelasteter Prozessor bremst die Antworten', 'Slow answers do not come from the processor': 'Langsame Antworten kommen nicht vom Prozessor', 'Over the day the two move together with a correlation of {0} (1 is always, 0 is never).': 'Über den Tag hängen beide mit {0} zusammen (1 ist immer, 0 ist nie).',
  '{0} is full in about {1} days': '{0} ist in etwa {1} Tagen voll', 'It is {0} % full. Calculated from its growth since the last cleanup, at most 30 days.': 'Sie ist zu {0} % voll. Berechnet aus dem Wachstum seit dem letzten Aufräumen, höchstens 30 Tage.', 'No disk is filling up': 'Keine Platte läuft voll', 'None has grown steadily for a week or longer, or it would take more than three years.': 'Keine ist mindestens eine Woche lang stetig gewachsen, oder es würde über drei Jahre dauern.',
  '{0} uses the most RAM': '{0} belegt den meisten RAM', '{0} of {1} in the server, then {2} with {3}. This is working memory, not space on the disks.': '{0} von {1} im Server, danach {2} mit {3}. Gemeint ist Arbeitsspeicher, nicht Platz auf den Platten.',
  'There is not enough data yet. The first conclusions come after a day.': 'Es gibt noch nicht genug Daten. Die ersten Schlüsse kommen nach einem Tag.',
  // Nights, storage, machine, values
  'No night yet': 'Noch keine Nacht', 'The night of {0} took {1}': 'Die Nacht vom {0} dauerte {1}', 'Usual are {0}.': 'Üblich sind {0}.', 'This one was clearly longer.': 'Diese war deutlich länger.', 'This one was as usual.': 'Diese war wie üblich.', '{0} failed (exit {1})': '{0} fehlgeschlagen (Code {1})',
  '{0} is the fullest, {1} %': '{0} ist am vollsten, {1} %', 'No disk can be read': 'Keine Platte ist lesbar', 'no steady growth, so no forecast': 'kein stetiges Wachstum, daher keine Vorhersage', 'full in about {0} days': 'voll in etwa {0} Tagen', 'Use of {0}': 'Belegung von {0}', 'The first line needs two nights.': 'Die erste Linie braucht zwei Nächte.', 'today': 'heute',
  'No job is planned.': 'Keine Aufgabe ist geplant.', 'own script': 'eigenes Skript', 'no result yet': 'noch kein Ergebnis', 'next {0}': 'nächstes Mal {0}', 'No software is watched.': 'Keine Software wird beobachtet.', 'notes': 'Hinweise',
  'Waiting for disks': 'Warten auf Platten', 'Load': 'Last', 'Memory used': 'Arbeitsspeicher belegt', 'Swap used': 'Swap belegt', 'Received': 'Empfangen', 'Busiest disk': 'Meistbeschäftigte Platte', 'Processor temperature': 'Prozessortemperatur', 'usual {0} to {1}': 'üblich {0} bis {1}', 'still learning': 'lernt noch', 'Containers': 'Container',
  'Failed requests, 24 h': 'Fehlgeschlagene Anfragen, 24 h', 'Access logs read': 'Gelesene Zugriffslogs', 'Compose projects': 'Compose-Projekte', 'Open findings': 'Offene Befunde', 'Watched versions': 'Beobachtete Versionen', '{0} values, {1} unusual': '{0} Werte, {1} ungewöhnlich', '{0} values, all as usual': '{0} Werte, alle wie üblich',
  'No connection, or locked': 'Keine Verbindung, oder gesperrt', 'Load again': 'Neu laden', 'Data stands still since {0}': 'Daten stehen still seit {0}', 'As of {0}': 'Stand {0}', 'The data cannot be read': 'Die Daten sind nicht lesbar', 'Does the job web run? See axiom schedule web on the server.': 'Läuft der Job web? Auf dem Server: axiom schedule web.',
  // Second lock
  'Unlock AXIOM': 'AXIOM entsperren', 'Use passkey': 'Passkey verwenden', 'Code from the authenticator app': 'Code aus der Authenticator-App', 'Unlock': 'Entsperren', 'AXIOM is unlocked': 'AXIOM ist entsperrt', 'Open the cockpit': 'Cockpit öffnen', 'Add a passkey': 'Passkey hinzufügen', 'Add another passkey': 'Weiteren Passkey hinzufügen', 'Lock this browser': 'Diesen Browser sperren',
  'This browser then stays unlocked for {0} days.': 'Danach bleibt dieser Browser {0} Tage entsperrt.', 'Until {0}, then it asks again.': 'Bis {0}, danach fragt es wieder.', 'Not accepted. The next try is possible in {0} seconds.': 'Nicht angenommen. Der nächste Versuch geht in {0} Sekunden.', 'Not accepted. Every code works only once.': 'Nicht angenommen. Jeder Code gilt nur einmal.', 'Passkeys': 'Passkeys', 'Passkey': 'Passkey', 'added {0}': 'hinzugefügt {0}', 'Delete': 'Löschen', 'Really delete': 'Wirklich löschen', 'Deleted. Browsers opened with it are locked. Remove it in the password manager of the device too.': 'Gelöscht. Damit geöffnete Browser sind gesperrt. Lösche ihn auch im Passwortmanager des Geräts.',
  'Cancelled.': 'Abgebrochen.', 'That did not work. Load the page again.': 'Das hat nicht geklappt. Lade die Seite neu.', 'Tip: with a passkey the next time needs no code.': 'Tipp: Mit einem Passkey brauchst du beim nächsten Mal keinen Code.', 'The passkey is saved.': 'Der Passkey ist gespeichert.', 'The passkey was not accepted. Unlock again and add it within ten minutes.': 'Der Passkey wurde nicht angenommen. Entsperre neu und füge ihn innerhalb von zehn Minuten hinzu.',
};
const read = k => { try { return localStorage.getItem(k) } catch { return null } };
let lang = read('axiom-lang');
const tech = read('axiom-mode') === 'exact', theme = ['light', 'dark'].includes(read('axiom-theme')) ? read('axiom-theme') : 'auto';
if (theme !== 'auto') document.documentElement.dataset.theme = theme;
if (lang !== 'de' && lang !== 'en') lang = navigator.language.toLowerCase().startsWith('de') ? 'de' : 'en';
const plain = x => x.replaceAll('\u00a0', ' ');
// t('text') or t`text with ${values}`
const t = (text, ...values) => {
  const key = plain(typeof text === 'string' ? text : text.reduce((a, b, i) => a + '{' + (i - 1) + '}' + b));
  const found = lang === 'de' && Object.hasOwn(DE, key) ? DE[key] : key;
  if (typeof text === 'string') return found === key ? text : found;
  return found.replace(/\{(\d)\}/g, (_, i) => String(values[i])).replaceAll(' %', '\u00a0%');
};
document.documentElement.lang = lang;
const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
while (walk.nextNode()) { const n = walk.currentNode, x = n.data.trim(); if (x) n.data = t(x) }
for (const a of ['aria-label', 'placeholder']) for (const e of document.querySelectorAll(`[${a}]`)) e.setAttribute(a, t(e.getAttribute(a)));
const b = document.getElementById('lang');
b.textContent = lang === 'de' ? 'English' : 'Deutsch';
b.lang = lang === 'de' ? 'en' : 'de';
b.onclick = () => { try { localStorage.setItem('axiom-lang', b.lang) } catch { return } location.reload() };
const choice = (id, key, text, next) => { const e = document.getElementById(id); if (!e) return; e.textContent = t(text); e.onclick = () => { try { localStorage.setItem(key, next) } catch { return } location.reload() } };
choice('mode', 'axiom-mode', tech ? 'Show it simply' : 'Show it exactly', tech ? 'simple' : 'exact');
choice('theme', 'axiom-theme', { auto: 'Design: like the device', light: 'Design: light', dark: 'Design: dark' }[theme], { auto: 'light', light: 'dark', dark: 'auto' }[theme]);
return { t, lang, tech, loc: lang === 'de' ? 'de-DE' : 'en-US' };
})();
