"""A stand-in for the live events subscription service (gate 1 `ds` cases).

Answers every request with what it received, so Rails' and Rust's requests
compare through the response: method, path, query, content type, the
StartKey header, the raw body and the bearer JWT's header and claims
(without its per-request times and id). A path ending in /notfound answers
404; /nocontent, 204. An index with a StartKey answers an EndKey.
Usage: fake_les.py HOST PORT
"""
import base64
import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit


def jwt_parts(auth):
    token = (auth or "").removeprefix("Bearer ")
    parts = token.split(".")
    if len(parts) != 3:
        return {"raw": token}
    dec = lambda p: json.loads(base64.urlsafe_b64decode(p + "=" * (-len(p) % 4)))
    try:
        claims = dec(parts[1])
    except ValueError:
        return {"raw": token}
    for k in ("iat", "nbf", "exp", "jti"):
        claims.pop(k, None)
    return {"header": dec(parts[0]), "claims": claims}


class Handler(BaseHTTPRequestHandler):
    def answer(self):
        u = urlsplit(self.path)
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode("utf-8", "replace") if n else None
        if u.path.endswith("/nocontent"):
            self.send_response(204)
            self.end_headers()
            return
        out = json.dumps({
            "method": self.command, "path": u.path, "query": u.query,
            "content_type": self.headers.get("Content-Type"), "start_key": self.headers.get("StartKey"),
            "body": body, "jwt": jwt_parts(self.headers.get("Authorization")),
        }, sort_keys=True).encode()
        self.send_response(404 if u.path.endswith("/notfound") else 200)
        self.send_header("Content-Type", "application/json")
        if self.headers.get("StartKey"):
            self.send_header("EndKey", "after-" + self.headers["StartKey"])
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    do_GET = do_POST = do_PUT = do_DELETE = answer

    def log_message(self, *args):
        pass


ThreadingHTTPServer((sys.argv[1], int(sys.argv[2])), Handler).serve_forever()
