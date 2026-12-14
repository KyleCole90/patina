"""Private HTTPS Drive v3 gate. Use synthetic credentials only."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import ssl
from urllib.parse import parse_qs, urlsplit


class Drive(BaseHTTPRequestHandler):
    def answer(self, status, data=None):
        body = json.dumps(data, separators=(",", ":")).encode() if data else b""
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def request_api(self):
        path = urlsplit(self.path).path
        body = self.rfile.read(int(self.headers.get("Content-Length", 0))).decode()
        auth = self.headers.get("Authorization", "")
        print(json.dumps([self.command, self.headers.get("Host"), self.path, auth, body]), flush=True)
        if path in ("/token", "/oauth2/token", "/oauth2/v4/token") and self.command == "POST":
            form = parse_qs(body)
            if form.get("code", form.get("refresh_token", [])) in (["bad"], ["denied"], []):
                return self.answer(400, {"error": "invalid_grant"})
            token = {"access_token": "drive-access", "expires_in": 3600, "token_type": "Bearer"}
            if "code" in form:
                token["refresh_token"] = "drive-refresh"
            return self.answer(200, token)
        if not auth.startswith("Bearer "):
            return self.answer(401, {"error": {"message": "Missing bearer token"}})
        if path == "/drive/v3/about" and self.command == "GET":
            return self.answer(200, {"user": {"permissionId": "drive-user", "emailAddress": "drive@example.com"}})
        if path == "/drive/v3/files" and self.command == "POST":
            return self.answer(200, {"id": "doc1", "webViewLink": "https://docs.google.com/document/d/doc1/edit"})
        if path.startswith("/drive/v3/files/") and "/missing" not in path:
            if self.command == "DELETE":
                return self.answer(204)
            if self.command == "POST" and path.endswith("/permissions"):
                return self.answer(200, {"id": "perm1"})
        self.answer(404, {"error": {"message": "File not found"}})

    do_POST = do_GET = do_DELETE = request_api


if __name__ == "__main__":
    server = ThreadingHTTPServer(("0.0.0.0", 443), Drive)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain("/fake/cert.pem", "/fake/key.pem")
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    server.serve_forever()
