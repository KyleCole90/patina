"""Outcomes service gate. Reject wrong JWTs and log verified clone requests."""
import base64
import hashlib
import hmac
import json
from http.server import BaseHTTPRequestHandler, HTTPServer


class Clone(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        head, claims, signature = self.headers["authorization"].split(".")
        expected = hmac.digest(b"gate-secret", f"{head}.{claims}".encode(), hashlib.sha512)
        assert hmac.compare_digest(base64.urlsafe_b64decode(signature + "=="), expected)
        jwt = json.loads(base64.urlsafe_b64decode(claims + "=="))
        assert jwt["host"] == "clone.fake.test" and jwt["consumer_key"] == "gate"
        assert jwt["scope"] == "outcome_alignment_sets.batch_clone"
        assert self.path == "/api/alignment_sets/batch_clone"
        assert all(jwt[key] == value for key, value in body.items())
        print(json.dumps(body, sort_keys=True))
        # Assignment ids come from the order of the three targets in seed.rb.
        mode = (body["copied_assignment_id"] - body["original_assignment_id"]) % 3
        self.send_response([503, 202, 200][mode])
        self.end_headers()
        self.wfile.write([b"unavailable", b"{}", b"malformed"][mode])


HTTPServer(("", 80), Clone).serve_forever()
