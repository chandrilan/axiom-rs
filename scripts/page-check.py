#!/usr/bin/env python3
"""Opens every page of the cockpit in a headless Chrome (V-372).

Usage: scripts/page-check.py DIR [CHROME]. DIR is what the test
`the_page_for_the_browser` wrote. Fails if a script throws, the console
reports an error, or the page does not get as far as showing its data."""

import functools
import http.server
import json
import re
import shutil
import subprocess
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor

# As in docs/configuration.md: what the proxy forbids must not be needed.
POLICY = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
STATE = {"until": 1, "fresh": False, "passkeys": 0, "list": [], "browsers": [], "wait": 0, "days": 7}


class Handler(http.server.SimpleHTTPRequestHandler):
    def end_headers(self):
        self.send_header("Content-Security-Policy", POLICY)
        super().end_headers()

    def do_GET(self):
        if self.path == "/gate/state":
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

    def log_message(self, *_):
        pass


def look(chrome, port, page):
    path, size, lang = page
    with tempfile.TemporaryDirectory() as profile:
        done = subprocess.run(
            [chrome, "--headless=new", "--no-sandbox", "--disable-gpu", "--no-first-run",
             "--enable-logging=stderr", "--virtual-time-budget=8000", f"--window-size={size}",
             f"--lang={lang}", f"--user-data-dir={profile}", "--dump-dom",
             f"http://127.0.0.1:{port}/{path}"],
            capture_output=True, text=True, timeout=60, check=False)
    said = [line for line in done.stderr.splitlines() if "CONSOLE" in line]
    # Without a graphics card the map falls back to the flat one on purpose.
    bad = [line for line in said if re.search(r"Uncaught|Refused|Error|Failed", line) and "WebGL" not in line]
    if path.startswith("gate"):
        if 'id="form"' not in done.stdout:
            bad.append("the second lock does not appear")
    else:
        shown = re.search(r'<span id="age"[^>]*>(.*?)</span>', done.stdout, re.S)
        if not shown or shown[1] in ("", "Loading"):
            bad.append("the page never showed its data")
        if re.search(r">[^<]*\b(undefined|NaN|\[object Object\])\b[^<]*<", done.stdout.split("<script")[0]):
            bad.append("the page shows undefined, NaN or [object Object]")
    return page, bad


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
        for view in views for size, lang in [("1400,1000", "en"), ("500,900", "de")]]
    with ThreadPoolExecutor(4) as pool:
        results = list(pool.map(lambda page: look(chrome, server.server_port, page), pages))
    failed = 0
    for page, bad in results:
        print(("FAIL " if bad else "ok   ") + " ".join(page))
        for line in bad:
            failed += 1
            print("       " + line)
    sys.exit(1 if failed else 0)


main()
