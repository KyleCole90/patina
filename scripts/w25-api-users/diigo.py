"""Private Diigo stub. Only synthetic credentials are accepted."""
import base64
import http.server
import json
import ssl
from urllib.parse import parse_qs, urlsplit


class Diigo(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        uri = urlsplit(self.path)
        params = parse_qs(uri.query)
        name = params["user"][0]
        expected = "Basic " + base64.b64encode(f"{name}:synthetic".encode()).decode()
        if (self.headers.get("Authorization") != expected or params["key"] != ["synthetic-key"]
                or uri.path != "/api/v2/bookmarks" or name == "denied"):
            return self.send_error(401)
        data = json.dumps([dict(title="Title", url="https://example.test", desc="test", tags="one  two ")]).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


server = http.server.ThreadingHTTPServer(("", 443), Diigo)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain("/fake/cert.pem", "/fake/key.pem")
server.socket = ctx.wrap_socket(server.socket, server_side=True)
server.serve_forever()
