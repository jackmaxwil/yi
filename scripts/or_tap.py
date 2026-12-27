#!/usr/bin/env python3
"""Record every request Yi sends OpenRouter, and every reply, on the way through.

Run the tap, then point a custom provider at it. Its baseUrl keeps `openrouter.ai`
in the path, so Yi treats it as OpenRouter and sends the `provider` routing object:

    python3 scripts/or_tap.py OUT_DIR [PORT]          # PORT defaults to 8787
    "providers": {"ortap": {"baseUrl": "http://127.0.0.1:8787/openrouter.ai/api/v1",
                            "apiKeyEnv": "OPENROUTER_API_KEY", "models": [{"id": "..."}]}}

Request N lands in OUT_DIR/NNN.json and its streamed reply in OUT_DIR/NNN.resp, so
`jq .provider OUT_DIR/*.json` shows the hosts each request asked for and skipped.
Only the auth, content and attribution headers are forwarded; the key is never written.
"""

import http.server
import itertools
import pathlib
import sys
import urllib.error
import urllib.request

UPSTREAM = "https://openrouter.ai"
FORWARDED = ("authorization", "content-type", "accept", "http-referer", "x-title")
OUT = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else None
COUNTER = itertools.count()


class Tap(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        stem = OUT / f"{next(COUNTER):03d}"
        stem.with_suffix(".json").write_bytes(body)
        headers = {k: v for k, v in self.headers.items() if k.lower() in FORWARDED}
        url = UPSTREAM + self.path.replace("/openrouter.ai", "", 1)
        try:
            reply = urllib.request.urlopen(urllib.request.Request(url, body, headers, method="POST"), timeout=600)
        except urllib.error.HTTPError as error:
            reply = error
        self.send_response(reply.status)
        self.send_header("Content-Type", reply.headers.get("Content-Type", "application/json"))
        self.end_headers()
        with stem.with_suffix(".resp").open("wb") as saved:
            while chunk := reply.read1(65536):
                saved.write(chunk)
                self.wfile.write(chunk)
                self.wfile.flush()

    def do_GET(self):
        self.send_response(404)
        self.end_headers()

    def log_message(self, *_):
        pass


if __name__ == "__main__":
    if OUT is None:
        sys.exit(__doc__)
    OUT.mkdir(parents=True, exist_ok=True)
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 8787
    print(f"or_tap: http://127.0.0.1:{port}/openrouter.ai/api/v1 -> {UPSTREAM}, writing {OUT}", flush=True)
    http.server.ThreadingHTTPServer(("127.0.0.1", port), Tap).serve_forever()
