#!/usr/bin/env python3
"""Opens every page of the cockpit in a headless Chrome (V-372).

Usage: scripts/page-check.py DIR [CHROME]. DIR is what the test
`the_page_for_the_browser` wrote. Fails if a script throws, the console
reports an error, or the page does not get as far as showing its data. Every
view is opened once more in the width of a phone and in German (V-733): then
it also fails if something lies over an explanation, one is missing, or the
page scrolls sideways; and if a text of the charts has no translation. And
every button of every view is pressed once, in both widths (V-736). The second
lock is open and answers with invented values; each view is opened once more
with it closed, where a question may not be repeated without end (V-775)."""

import collections
import functools
import html
import http.server
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from concurrent.futures import ThreadPoolExecutor

# As in docs/configuration.md: what the proxy forbids must not be needed.
POLICY = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
PROBE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "page-probe.js")
FRAME = b'<!doctype html><meta charset="utf-8"><body><script src="probe.js"></script>'
STATE = {"until": 1, "fresh": False, "passkeys": 0, "list": [], "browsers": [], "wait": 0, "days": 7}
# All pages together ask the same of a closed lock this often at most; the
# endless loop asked more than 500 times.
REPEATS = 100


class Lock:
    """What the service of the second lock answers, from the page's own files."""

    def __init__(self, folder, is_open):
        self.open = is_open
        self.asked = collections.Counter()
        with open(f"{folder}/resources.js", encoding="utf-8") as file:
            source = file.read()
        self.columns, self.each = (
            re.findall(r"'([\w.]+)'", re.search(rf"^const {name} = \[(.*?)\]", source, re.M)[1])
            for name in ("COLUMNS", "EACH"))
        with open(f"{folder}/res.json", encoding="utf-8") as file:
            self.keys = list(json.load(file)["hour"]["avg"])

    def window(self, start, step, count):
        lines = {key: [1 + (i + n) % 7 for i in range(count)] for n, key in enumerate(self.keys)}
        return {"start": start, "step": step, "avg": lines, "max": lines}

    def second(self, at):
        return [at, *(1 + n % 5 for n in range(len(self.columns))),
                {"matrix": [1] * len(self.each), "@docker": [1] * 6}]

    def answer(self, path, query, night=False):
        """Kind and text of the answer; None if the path is unknown."""
        now = int(time.time())
        number = lambda key: int(float(query.get(key, 0)))
        if path == "past":
            found = self.window(number("from"), number("step"), number("n"))
        elif path == "seconds":
            found = self.window(now - now % 10 - 3590, 10, 360)
            found["recent"] = [self.second(at) for at in range(now - 300, now)]
        elif path == "programs":
            found = [[at, 10, [["/usr/bin/node", 3, 1e8, 2, "matrix", 0, 1e5],
                               ["/usr/bin/dockerd", 1, 2e8, 1, "@docker", 1e6, 0]]]
                     for at in range(number("from") + 1, number("to") + 10, 10)]
        elif path == "search":
            found = {"rows": [[now - 60, "browser", "anna", "203.0.113.9", "ok", "matrix", "/api", 200,
                               12, "Firefox", "DE", 900]], "next": None}
        elif path == "stream":
            return "text/event-stream", self.stream(query, now, night)
        else:
            return None
        return "application/json", json.dumps(found)

    def stream(self, query, now, night):
        events = []
        if query.get("logs"):
            for name in query["logs"].split(","):
                events.append(("log", {"n": name, "t": "2027-01-01T00:00:01Z one\n2027-01-01T00:00:02Z two"}))
                events.append(("procs", {"n": name, "p": [["node", 12, 1e8], ["sh", None, 1e6]]}))
        elif query.get("job"):
            events.append(("anew", f"#run {now - 60} 1\n#step {now - 50} backup\n{now - 40} INFO Borg reads.\n"))
        else:
            events.append(("requests", [[now * 1000, now - 1, "browser", "anna", "203.0.113.9", "ok", "matrix",
                                         "/api", 200, 12, "Firefox", "DE", 900, "anna"]]))
            # V-748: a night that runs: the images are loaded, the backup is
            # on its way; the card has to draw it.
            run = {"name": "nightly", "live": True, "start": now - 600,
                     "steps": [["pull", now - 600, now - 480, 0], ["backup", now - 480, None, None]]}
            events.append(("state", {"at": now, "sec": self.second(now), "jobs": [run] if night else [], "locks": [], "waits": [],
                                     "phases": [[now - 470, "stopping-services"], [now - 300, "borg-create"]] if night else [],
                                     "stops": [[now - 460, "stop"], [now - 320, "start"]] if night else [],
                                     "away": []}))
        # It ends here; the browser comes back long after the page was looked at.
        return "retry: 9000000\n\n" + "".join(
            f"event: {kind}\ndata: {json.dumps(data)}\n\n" for kind, data in events)


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *args, lock, **more):
        self.lock = lock
        super().__init__(*args, **more)

    def say(self, status, kind, text):
        body = text.encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def end_headers(self):
        # The probe frames the page; nothing else may.
        framed = POLICY.replace("frame-ancestors 'none'", "frame-ancestors 'self'; frame-src 'self'")
        self.send_header("Content-Security-Policy", framed)
        super().end_headers()

    def do_GET(self):
        if self.path.startswith("/probe."):
            script = self.path.startswith("/probe.js")
            if script:
                with open(PROBE, "rb") as file:
                    body = file.read()
            else:
                body = FRAME
            self.send_response(200)
            self.send_header("Content-Type", "text/javascript" if script else "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path.startswith("/gate/") and not self.lock.open:
            self.lock.asked[self.path] += 1
            self.say(403, "text/plain", "")
        elif self.path == "/gate/state":
            self.say(200, "application/json", json.dumps(STATE))
        elif self.path.startswith("/gate/live/"):
            asked = urllib.parse.urlsplit(self.path)
            query = dict(urllib.parse.parse_qsl(asked.query))
            self.say(200, *(self.lock.answer(asked.path.removeprefix("/gate/live/"), query, "night=1" in self.headers.get("Cookie", ""))
                            or ("text/plain", "")))
        else:
            if self.path.startswith("/gate/"):
                self.path = "/gate.html" if self.path.split("?")[0] == "/gate/" else self.path[5:]
            super().do_GET()

    def do_POST(self):
        # What a pressed button asks for is accepted and does nothing.
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"{}")

    def log_message(self, *_):
        pass


def look(chrome, port, page, closed=False):
    path, size, lang = page
    with tempfile.TemporaryDirectory() as profile:
        done = subprocess.run(
            [chrome, "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run",
             "--enable-logging=stderr", f"--virtual-time-budget={60000 if 'press=' in path else 40000 if 'view=live' in path else 8000}", f"--window-size={size}",
             f"--lang={lang}", f"--user-data-dir={profile}", "--dump-dom",
             f"http://127.0.0.1:{port}/{path}"],
            capture_output=True, text=True, timeout=60, check=False)
    said = [line for line in done.stderr.splitlines() if "CONSOLE" in line]
    # Without a graphics card the map falls back to the flat one on purpose.
    bad = [line for line in said if re.search(r"Uncaught|Refused|Error|Failed", line) and "WebGL" not in line]
    if closed:
        # That the lock refuses is the point; only what the page makes of it counts.
        bad = [line for line in bad if "status of 403" not in line]
    if path.startswith("probe"):
        found = re.search(r'data-probe="([^"]*)"', done.stdout)
        if not found:
            bad.append("the view on a phone did not answer")
        else:
            bad.extend(json.loads(html.unescape(found[1])))
    elif path.startswith("gate"):
        if 'id="form"' not in done.stdout:
            bad.append("the second lock does not appear")
    else:
        shown = re.search(r'<span id="age"[^>]*>(.*?)</span>', done.stdout, re.S)
        if not shown or shown[1] in ("", "Loading"):
            bad.append("the page never showed its data")
        if re.search(r">[^<]*\b(undefined|NaN|\[object Object\])\b[^<]*<", done.stdout.split("<script")[0]):
            bad.append("the page shows undefined, NaN or [object Object]")
    return page, bad


def untranslated(folder):
    """The texts of the charts and of `tr('…')` that German does not have."""
    text = r"'((?:[^'\\]|\\.)*)'"
    sources = {}
    for name in os.listdir(folder):
        if name.endswith(".js"):
            with open(os.path.join(folder, name), encoding="utf-8") as file:
                sources[name] = file.read()
    known = {found.replace("\\'", "'") for found in re.findall(text + r":\s*'", sources.pop("lang.js"))}
    wanted = []
    for block in re.findall(r"const HELP(?:_\w+)? = \{(.*?)\n\};", sources["resources.js"], re.S):
        wanted += re.findall(r"(?:^  \w+: |\[id, )" + text, block, re.M)
    # The titles of the charts and of their lines.
    wanted += re.findall(r"^  \['[\w.]+', " + text, sources["resources.js"], re.M)
    for source in sources.values():
        wanted += re.findall(r"\btr\(" + text + r"\)", source)
    return sorted({key.replace("\\'", "'") for key in wanted} - known)


def main():
    folder = sys.argv[1]
    names = ["google-chrome", "chromium", "chromium-browser"]
    chrome = sys.argv[2] if len(sys.argv) > 2 else next(filter(None, map(shutil.which, names)), None)
    if not chrome:
        sys.exit("No Chrome or Chromium found.")
    with open(f"{folder}/app.js", encoding="utf-8") as file:
        views = re.findall(r"'(\w+)'", re.search(r"const VIEWS = \[(.*?)\]", file.read())[1])
    locks = [Lock(folder, is_open) for is_open in (True, False)]
    ports = []
    for lock in locks:
        server = http.server.ThreadingHTTPServer(
            ("127.0.0.1", 0), functools.partial(Handler, directory=folder, lock=lock))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        ports.append(server.server_port)
    # Unlocked, only "Lock" (?manage) shows the lock page; without it the
    # browser goes on to the cockpit.
    pages = [("gate/?manage", "1200,900", "en")] + [
        (f"index.html#{view}", size, lang)
        for view in views for size, lang in [("1400,1000", "en"), ("500,900", "en")]]
    pages += [(f"probe.html?view={view}", "500,900", "de") for view in views]
    pages += [("probe.html?view=live&night=1", "500,900", "de")]
    pages += [(f"probe.html?view={view}&press={width}", f"{max(width + 40, 500)},900", "en")
              for view in views for width in (1400, 390)]
    shut = [(f"index.html#{view}", "1400,1000", "en") for view in views]
    shut += [("probe.html?view=resources&press=1400", "1440,900", "en"),
             ("probe.html?view=resources&back=closed", "500,900", "de")]
    pages += [("probe.html?view=resources&back=open", "500,900", "de")]
    with ThreadPoolExecutor(4) as pool:
        results = list(pool.map(lambda page: look(chrome, ports[0], page), pages))
        results += [((*page, "(lock closed)"), bad)
                    for page, bad in pool.map(lambda page: look(chrome, ports[1], page, True), shut)]
    failed = 0
    for key in untranslated(folder):
        failed += 1
        print(f"FAIL without German: {key}")
    for path, times in locks[1].asked.items():
        if times > REPEATS:
            failed += 1
            print(f"FAIL the closed lock was asked {times} times: {path}")
    for page, bad in results:
        print(("FAIL " if bad else "ok   ") + " ".join(page))
        for line in bad:
            failed += 1
            print("       " + line)
    sys.exit(1 if failed else 0)


main()
