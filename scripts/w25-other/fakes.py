"""Fake external services for w25-other gate 1, keyed by Host.

Run in the `w25o-fakes` container (see fakes.sh) on a 198.18.16.0/24 network,
outside CanvasHttp's blocked ranges. Port 443 serves TLS with a cert signed by
the gate CA (mounted into the slot's servers as SSL_CERT_FILE); port 80 is
plain HTTP. Every request is appended to /tmp/requests.log.

- api.abconnect.certicaconnect.com: AcademicBenchmarks v4.1 `/standards`
  facets. The partner key is `abkey`; a wrong `auth.signature` gets a 401.
  Partner id `ab500` answers 500, `abnull` answers no facets.
- outcomes.fake.test: the Outcomes Service. A seed POSTs `/__state` with
  {"outcomes": [{external_id, alignments}], "alignments_pages": N,
  "results": [...], "status": code}; `api/outcomes/list`,
  `api/authoritative_results` and `api/alignments` answer from it.
"""
import base64, hashlib, hmac, http.server, json, socketserver, ssl, sys, threading, urllib.parse

AB_KEY = b"abkey"
OS = {"outcomes": [], "results": [], "alignments_pages": 1, "status": 200}

AUTHS = [
    {"acronym": "UT", "guid": "A8000000-0000-0000-0000-00000000000A", "descr": "Utah"},
    {"acronym": "CC", "guid": "A8000000-0000-0000-0000-00000000000C", "descr": "Common Core State Standards"},
    {"acronym": "ISTE", "guid": "A8000000-0000-0000-0000-00000000000E", "descr": "ISTE Standards"},
    {"acronym": None, "guid": "A8000000-0000-0000-0000-0000000000AC", "descr": "Achieve"},
    {"acronym": "acara", "guid": "A8000000-0000-0000-0000-0000000000AA",
     "descr": "Australian Curriculum, Assessment and Reporting Authority"},
    {"acronym": "AL", "guid": "A8000000-0000-0000-0000-0000000000A1", "descr": "Alabama"},
    {"acronym": None, "guid": "A8000000-0000-0000-0000-0000000000B1", "descr": "UK Department for Education"},
]


def pubs_for(auth_guid):
    auth = next((a for a in AUTHS if a["guid"] == auth_guid), None)
    if auth is None:
        return []
    n = AUTHS.index(auth)
    return [
        {"acronym": f"P{n}{k}", "descr": f"{auth['descr']} publication {k}",
         "guid": f"B{n}000000-0000-0000-0000-00000000000{k}",
         "authorities": [{"acronym": auth["acronym"], "guid": auth["guid"], "descr": auth["descr"]}]}
        for k in (2, 1)
    ]


class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def reply(self, code, body, ctype="application/json; charset=utf-8", headers=()):
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(raw)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(raw)

    def handle_any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n) if n else b""
        host = (self.headers.get("Host") or "").split(":")[0]
        with open("/tmp/requests.log", "a") as f:
            f.write(json.dumps({"method": self.command, "host": host, "path": self.path,
                                "headers": dict(self.headers), "body": body.decode("utf-8", "replace")}) + "\n")
        u = urllib.parse.urlsplit(self.path)
        q = dict(urllib.parse.parse_qsl(u.query, keep_blank_values=True))
        if host == "vericite.fake.test":
            global VC
            if u.path == "/__state":
                VC = json.loads(body)
                return self.reply(200, {})
            if self.headers.get("consumer") != "gate" or self.headers.get("consumerSecret") != "gate-key":
                return self.reply(403, {})
            if not u.path.startswith("/lms/v1/reports/scores/") or q.get("assignmentID") != str(VC["assignment"]):
                return self.reply(404, {})
            if VC["variant"] == "vericite_down":
                return self.reply(503, {})
            return self.reply(200, [{"user": VC["user"], "externalContentId": "essay", "score": 65,
                                     "preliminary": VC["variant"] == "vericite_prelim"}])
        if host == "api.turnitin.fake.test" and u.path == "/api.asp":
            return self.reply(200, b"<returndata><rcode>1</rcode><assignmentid>8</assignmentid>"
                              b"<originalityscore>43</originalityscore><web_overlap>13</web_overlap>"
                              b"<publication_overlap>20</publication_overlap><student_paper_overlap>10</student_paper_overlap>"
                              b"</returndata>", "application/xml")
        if host == "api.turnitin.fake.test" and u.path.startswith("/placement/"):
            kind = u.path.rsplit("/", 1)[1]
            if kind == "broken":
                return self.reply(503, b"offline", "text/plain")
            return self.reply(200, {"outcome_originalfile": {"launch_url": f"https://{host}/download/{kind}"}})
        if host == "api.turnitin.fake.test" and u.path.startswith("/download/"):
            headers = [] if u.path.endswith("/missing") else [("Content-Disposition", 'attachment; filename="new.txt"')]
            return self.reply(200, b"changed", "text/plain", headers)
        if host == "api.abconnect.certicaconnect.com":
            return self.ab(u.path, q)
        if host == "outcomes.fake.test":
            return self.outcomes(u.path, q, body)
        self.reply(404, {"error": "no fake for host", "host": host})

    do_GET = do_POST = do_PUT = do_DELETE = handle_any

    def ab(self, path, q):
        if path != "/rest/v4.1/standards":
            return self.reply(404, {"errors": [{"detail": "not found"}]})
        sig = base64.encodebytes(hmac.new(AB_KEY, q.get("auth.expires", "").encode(), hashlib.sha256).digest()).decode().strip()
        if q.get("auth.signature") != sig:
            return self.reply(401, {"errors": [{"detail": "bad signature"}]})
        if q.get("partner.id") == "ab500":
            return self.reply(500, {"errors": [{"detail": "boom"}]})
        facet = q.get("facet")
        if q.get("partner.id") == "abnull":
            return self.reply(200, {"meta": {"facets": []}, "data": []})
        if facet == "document.publication.authorities":
            details = [{"data": a, "count": 3} for a in AUTHS]
        elif facet == "document.publication":
            f = q.get("filter[standards]", "")
            guid = f.split("'")[1] if "'" in f else None
            details = [{"data": p, "count": 2} for p in pubs_for(guid)]
        else:
            return self.reply(400, {"errors": [{"detail": "bad facet"}]})
        self.reply(200, {"meta": {"facets": [{"facet": facet, "details": details}], "count": 0}, "data": []})


    def outcomes(self, path, q, body):
        global OS
        if path == "/__state":
            OS = {"outcomes": [], "results": [], "alignments_pages": 1, "status": 200, **json.loads(body or b"{}")}
            return self.reply(200, {"ok": True})
        if OS["status"] != 200:
            return self.reply(OS["status"], {"error": "os down"})
        per_page = int(q.get("per_page") or 200)
        page = int(q.get("page") or 1)
        ids = set(filter(None, q.get("external_outcome_id_list", "").split(",")))
        if path == "/api/outcomes/list":
            items = [o for o in OS["outcomes"] if str(o["external_id"]) in ids]
            return self.reply(200, items, headers=[("Total", str(len(items))), ("Per-Page", str(per_page))])
        if path == "/api/authoritative_results":
            assets = set(q.get("associated_asset_id_list", "").split(","))
            users = set(filter(None, q.get("user_uuid_list", "").split(",")))
            items = [r for r in OS["results"] if str(r.get("external_outcome_id")) in ids
                     and str(r.get("associated_asset_id")) in assets and (not users or r.get("user_uuid") in users)]
            chunk = items[(page - 1) * per_page: page * per_page]
            return self.reply(200, {"results": chunk}, headers=[("Total", str(len(items))), ("Per-Page", str(per_page))])
        if path == "/api/alignments":
            n = OS["alignments_pages"]
            outs = OS["outcomes"][page - 1::n]
            return self.reply(200, {"outcomes": outs}, headers=[("Total-Pages", str(n))])
        self.reply(404, {"error": "not found"})


class S(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    cert, key = sys.argv[1], sys.argv[2]
    plain = S(("0.0.0.0", 80), H)
    tls = S(("0.0.0.0", 443), H)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert, key)
    tls.socket = ctx.wrap_socket(tls.socket, server_side=True)
    threading.Thread(target=plain.serve_forever, daemon=True).start()
    tls.serve_forever()


if __name__ == "__main__":
    main()
