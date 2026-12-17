#!/usr/bin/env python3
"""A tiny stand-in for the GitHub releases API, used by scripts/test-installers.sh.

It serves the files of one directory as the assets of a release, the way a private repository
does: the release JSON and the asset download both need `Authorization: Bearer <token>`, and a
download needs `Accept: application/octet-stream`. It never sees a real token.

  mock_github_api.py DIST_DIR PORT TOKEN LOG_FILE
"""
import json
import os
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

dist, port, token, log_file = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
names = sorted(n for n in os.listdir(dist) if os.path.isfile(os.path.join(dist, n)))
ids = {n: 1000 + i for i, n in enumerate(names)}
by_id = {v: k for k, v in ids.items()}
base = f"http://127.0.0.1:{port}"  # asset downloads redirect to http://localhost:PORT: a different host, as with GitHub, so curl must drop the token


def release_json(tag):
    return {
        "url": f"{base}/repos/o/r/releases/1",
        "assets_url": f"{base}/repos/o/r/releases/1/assets",
        "id": 1,
        "tag_name": tag,
        "name": tag,
        "assets": [
            {
                "url": f"{base}/repos/o/r/releases/assets/{ids[n]}",
                "id": ids[n],
                "name": n,
                "uploader": {"login": "bot", "url": f"{base}/users/bot"},
                "browser_download_url": f"https://example.invalid/{n}",
            }
            for n in names
        ],
    }


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def note(self, code):
        with open(log_file, "a") as f:
            f.write(f"{code} {self.command} {self.path} auth={'yes' if self.headers.get('Authorization') else 'no'}\n")

    def reply(self, code, body=b"", ctype="application/json", extra=None):
        self.note(code)
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        p = self.path.split("?")[0]
        if p.startswith("/download/"):  # the "signed" location an asset redirects to: no auth
            n = by_id.get(int(p.rsplit("/", 1)[1]))
            if n is None:
                return self.reply(404)
            return self.reply(200, open(os.path.join(dist, n), "rb").read(), "application/octet-stream")
        if self.headers.get("Authorization") != f"Bearer {token}":
            return self.reply(404, b'{"message":"Not Found"}')
        if p == "/repos/o/r/releases/latest":
            return self.reply(200, json.dumps(release_json("v9.9.9"), indent=2).encode())
        if p.startswith("/repos/o/r/releases/tags/"):
            return self.reply(200, json.dumps(release_json(p.rsplit("/", 1)[1]), indent=2).encode())
        if p.startswith("/repos/o/r/releases/assets/"):
            n = by_id.get(int(p.rsplit("/", 1)[1]))
            if n is None:
                return self.reply(404)
            if self.headers.get("Accept") != "application/octet-stream":
                return self.reply(200, json.dumps({"name": n}).encode())
            return self.reply(302, b"", extra={"Location": f"http://localhost:{port}/download/{ids[n]}"})
        return self.reply(404)


HTTPServer(("127.0.0.1", port), H).serve_forever()
