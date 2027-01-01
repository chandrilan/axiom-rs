#!/usr/bin/env python3
"""Opens every page of the cockpit in a headless Chrome (V-372).

Usage: scripts/page-check.py DIR [CHROME]. DIR is what the test
`the_page_for_the_browser` wrote. Fails if a script throws, the console
reports an error, or the page does not get as far as showing its data. Every
view is opened once more in the width of a phone and in German (V-733): then
it also fails if something lies over an explanation, one is missing, or the
page scrolls sideways; and if a text of the charts has no translation. And
every button of every view is pressed once, in both widths (V-736)."""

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
from concurrent.futures import ThreadPoolExecutor

# As in docs/configuration.md: what the proxy forbids must not be needed.
POLICY = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
PROBE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "page-probe.js")
FRAME = b'<!doctype html><meta charset="utf-8"><body><script src="probe.js"></script>'
STATE = {"until": 1, "fresh": False, "passkeys": 0, "list": [], "browsers": [], "wait": 0, "days": 7}


class Handler(http.server.SimpleHTTPRequestHandler):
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
        elif self.path == "/gate/state":
            body = json.dumps(STATE).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        elif self.path.startswith("/gate/live/"):
            # The browser ends a stream that is answered so, without an error.
            self.send_response(204)
            self.end_headers()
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


def look(chrome, port, page):
    path, size, lang = page
    with tempfile.TemporaryDirectory() as profile:
        done = subprocess.run(
            [chrome, "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run",
             "--enable-logging=stderr", f"--virtual-time-budget={60000 if 'press=' in path else 8000}", f"--window-size={size}",
             f"--lang={lang}", f"--user-data-dir={profile}", "--dump-dom",
             f"http://127.0.0.1:{port}/{path}"],
            capture_output=True, text=True, timeout=60, check=False)
    said = [line for line in done.stderr.splitlines() if "CONSOLE" in line]
    # Without a graphics card the map falls back to the flat one on purpose.
    bad = [line for line in said if re.search(r"Uncaught|Refused|Error|Failed", line) and "WebGL" not in line]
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
    for block in re.findall(r"const HELP(?:_TOTAL|_SPLIT|_HOST)? = \{(.*?)\n\};", sources["resources.js"], re.S):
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
    server = http.server.ThreadingHTTPServer(
        ("127.0.0.1", 0), functools.partial(Handler, directory=folder))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    # Unlocked, only "Lock" (?manage) shows the lock page; without it the
    # browser goes on to the cockpit.
    pages = [("gate/?manage", "1200,900", "en")] + [
        (f"index.html#{view}", size, lang)
        for view in views for size, lang in [("1400,1000", "en"), ("500,900", "en")]]
    pages += [(f"probe.html?view={view}", "500,900", "de") for view in views]
    pages += [(f"probe.html?view={view}&press={width}", f"{max(width + 40, 500)},900", "en")
              for view in views for width in (1400, 390)]
    with ThreadPoolExecutor(4) as pool:
        results = list(pool.map(lambda page: look(chrome, server.server_port, page), pages))
    failed = 0
    for key in untranslated(folder):
        failed += 1
        print(f"FAIL without German: {key}")
    for page, bad in results:
        print(("FAIL " if bad else "ok   ") + " ".join(page))
        for line in bad:
            failed += 1
            print("       " + line)
    sys.exit(1 if failed else 0)


main()
