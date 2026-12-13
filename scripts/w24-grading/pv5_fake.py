"""Fake pv5 service for w24-grading gate 1: responses keyed by query id suffix."""
import gzip, http.server, socketserver, sys

PORT = int(sys.argv[2]); HOST = sys.argv[1]


class H(http.server.BaseHTTPRequestHandler):
    def send(self, code, headers=(), body=b""):
        self.send_response(code)
        for k, v in headers:
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if code != 204:
            self.wfile.write(body)

    def do_GET(self):
        tail = self.path.rstrip("/").split("/")
        qid = tail[-2] if tail[-1] == "results" else tail[-1]
        k = qid[-2:]
        cd = lambda n: ("Content-Disposition", f'attachment; filename="{n}"')
        if k == "01": self.send(200, [("Content-Type", "text/csv; charset=utf-8"), cd("pv.csv")], b"a,b\n1,2\n")
        elif k == "02": self.send(200, [("Content-Type", "application/jsonl"), cd("pv.jsonl.gz")], gzip.compress(b'{"a":1}\n', mtime=0))
        elif k == "03": self.send(404, [("Content-Type", "application/json")], b"{}")
        elif k == "04": self.send(204)
        elif k == "05": self.send(500, [("Content-Type", "text/plain")], b"boom")
        elif k == "06": self.send(200, [], b"x")
        elif k == "07": self.send(200, [("Content-Type", "text/html"), cd("pv.html")], b"<p>")
        elif k == "08": self.send(200, [("Content-Type", "text/csv")], b"a\n")
        elif k == "09": self.send(302, [("Location", f"http://pv5-fake-7:{PORT}/elsewhere-01")])
        elif k == "0a": self.send(302)
        elif k == "0b": self.send(400, [("Content-Type", "application/json")], b'{"errors":["bad window"]}')
        elif k == "0c": self.send(200, [("Content-Type", "text/csv"), ("Content-Encoding", "gzip"), cd("we ird\".csv")], gzip.compress(b"z\n", mtime=0))
        else: self.send(418)

    def log_message(self, *a):
        sys.stderr.write(self.command + " " + self.path + "\n")


class S(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


S((HOST, PORT), H).serve_forever()
