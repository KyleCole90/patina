"""Fake reCAPTCHA siteverify (HTTPS with a self-signed www.google.com certificate in /certs) for
w25-auth-ldap gate 1. The `response` form value picks the answer."""
import http.server
import json
import ssl
import urllib.parse

ANSWERS = {
    "ok": (200, {"success": True, "hostname": "www.example.com"}),
    "otherhost": (200, {"success": True, "hostname": "evil.example.org"}),
    "bad": (200, {"success": False, "error-codes": ["invalid-input-response"]}),
    "nocodes": (200, {"success": False}),
    "500": (500, {"oops": True}),
    "404": (404, {}),
}


class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        raw = self.rfile.read(n).decode()
        p = dict(urllib.parse.parse_qsl(raw, keep_blank_values=True))
        with open("/tmp/recaptcha.log", "a") as f:
            f.write(f"{self.path} {raw}\n")
        resp = p.get("response")
        if resp is None:
            status, body = 200, json.dumps({"success": False, "error-codes": ["missing-input-response"]})
        elif resp == "junk":
            status, body = 200, "not json"
        else:
            status, obj = ANSWERS.get(resp, (200, {"success": False, "error-codes": ["invalid-input-response"]}))
            body = json.dumps(obj)
        data = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain("/certs/c.pem", "/certs/k.pem")
srv = http.server.ThreadingHTTPServer(("0.0.0.0", 443), H)
srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
srv.serve_forever()
