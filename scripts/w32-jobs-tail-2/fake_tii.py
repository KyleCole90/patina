"""Loopback Turnitin LTI 1 outcomes fake (198.18.249.12:80) for the
LtiAttachmentFixer gate. Verifies the OAuth 1 HMAC-SHA1 body signature with
the tool's secret, logs every request, and serves:
  POST /placement      outcomes JSON whose original file is /original
  POST /placement-gone outcomes JSON whose original file is /gone
  POST /original       the file, with Content-Disposition
  POST /gone           200 without Content-Disposition
  GET  /_admin/state, POST /_admin/reset
and, with TLS on 443 as api.turnitin.fake.test (cert from the gate CA), the
legacy Turnitin::Client API at /api.asp: each request's fid/fcmd and params
are logged; the answer is <rcode> from POST /_admin/seed {"fid": "4",
"rcodes": [206, 41]} (consumed in order), else 21/41/51/61 by fid, with an
assignment id, an object id and originality scores."""
import base64, hashlib, hmac, json, re, ssl, sys, threading, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOST = "http://198.18.249.12"
SECRET = b"tii-secret&"
LOG = []
SEEDED = {}
DEFAULT_RCODE = {"2": 21, "4": 41, "5": 51, "6": 61}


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

    def legacy(self, params):
        params = {k: v for k, v in params.items() if k != "md5"}
        fid = params.get("fid", "")
        LOG.append({"path": "/api.asp", "method": self.command, "params": params})
        queue = SEEDED.get(fid) or []
        rcode = queue.pop(0) if queue else DEFAULT_RCODE.get(fid, 1)
        body = (f"<returndata><rcode>{rcode}</rcode><rmessage>fake rcode {rcode}</rmessage>"
                "<assignmentid>8</assignmentid><objectID>9001</objectID>"
                "<originalityscore>43</originalityscore><web_overlap>13</web_overlap>"
                "<publication_overlap>20</publication_overlap><student_paper_overlap>10</student_paper_overlap>"
                "</returndata>").encode()
        return self.send(200, body, [("Content-Type", "application/xml")])

    def do_GET(self):
        if self.path == "/_admin/state":
            return self.send(200, json.dumps({"requests": LOG}).encode(), [("Content-Type", "application/json")])
        u = urllib.parse.urlsplit(self.path)
        if u.path == "/api.asp":
            return self.legacy(dict(urllib.parse.parse_qsl(u.query, keep_blank_values=True)))
        self.send(404, b"")

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if self.path == "/_admin/reset":
            LOG.clear()
            SEEDED.clear()
            return self.send(200, b"{}", [("Content-Type", "application/json")])
        if self.path == "/_admin/seed":
            seed = json.loads(body or b"{}")
            SEEDED.setdefault(str(seed["fid"]), []).extend(seed["rcodes"])
            return self.send(200, b"{}", [("Content-Type", "application/json")])
        if self.path == "/api.asp":
            ctype = self.headers.get("Content-Type", "")
            fields = {}
            if "multipart" in ctype:
                for m in re.finditer(rb'name="([^"]+)"(?:; filename="[^"]*")?\r\n(?:Content-Type: [^\r]*\r\n)?\r\n(.*?)\r\n--', body, re.S):
                    fields[m.group(1).decode()] = m.group(2).decode(errors="replace")
            else:
                fields = dict(urllib.parse.parse_qsl(body.decode(), keep_blank_values=True))
            return self.legacy(fields)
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


if len(sys.argv) > 2:
    tls = ThreadingHTTPServer(("", 443), H)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(sys.argv[1], sys.argv[2])
    tls.socket = ctx.wrap_socket(tls.socket, server_side=True)
    threading.Thread(target=tls.serve_forever, daemon=True).start()
ThreadingHTTPServer(("", 80), H).serve_forever()
