"""Loopback Turnitin LTI 1 outcomes fake (198.18.249.12:80) for the
LtiAttachmentFixer gate. Verifies the OAuth 1 HMAC-SHA1 body signature with
the tool's secret, logs every request, and serves:
  POST /placement      outcomes JSON whose original file is /original
  POST /placement-gone outcomes JSON whose original file is /gone
  POST /original       the file, with Content-Disposition
  POST /gone           200 without Content-Disposition
  GET  /_admin/state, POST /_admin/reset"""
import base64, hashlib, hmac, json, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOST = "http://198.18.249.12"
SECRET = b"tii-secret&"
LOG = []


def enc(s):
    return urllib.parse.quote(s, safe="~")


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def send(self, status, body, headers=()):
        self.send_response(status)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/_admin/state":
            return self.send(200, json.dumps({"requests": LOG}).encode(), [("Content-Type", "application/json")])
        self.send(404, b"")

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if self.path == "/_admin/reset":
            LOG.clear()
            return self.send(200, b"{}", [("Content-Type", "application/json")])
        args = dict(urllib.parse.parse_qsl(body.decode(), keep_blank_values=True))
        sig = args.pop("oauth_signature", "")
        base = "POST&" + enc(HOST + self.path) + "&" + enc("&".join(sorted(enc(k) + "=" + enc(v) for k, v in args.items())))
        ok = sig == base64.b64encode(hmac.new(SECRET, base.encode(), hashlib.sha1).digest()).decode()
        LOG.append({"path": self.path, "signed": ok,
                    "params": {k: v for k, v in args.items() if k not in ("resource_link_id", "oauth_nonce", "oauth_timestamp", "oauth_signature")}})
        if not ok:
            return self.send(401, b"API Login failed")
        if self.path in ("/placement", "/placement-gone"):
            target = "/original" if self.path == "/placement" else "/gone"
            data = {"meta": {"date_uploaded": "2026-06-14T11:45:00Z"},
                    "outcome_originalfile": {"launch_url": HOST + target},
                    "outcome_originalityreport": {"launch_url": HOST + "/report", "numeric": {"score": "52.5"},
                                                  "breakdown": {"internet_score": "10.1", "publications_score": 5,
                                                                "submitted_works_score": 35}}}
            return self.send(200, json.dumps(data).encode(), [("Content-Type", "application/json")])
        if self.path == "/original":
            return self.send(200, b"The original essay, from Turnitin.\n",
                             [("Content-Type", "text/plain"), ("Content-Disposition", 'attachment; filename="essay/final.txt"')])
        if self.path == "/gone":
            return self.send(200, b"", [("Content-Type", "text/plain")])
        self.send(404, b"")


ThreadingHTTPServer(("", 80), H).serve_forever()
