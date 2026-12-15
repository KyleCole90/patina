"""Private-network Pv4Client fixture. Log the request and claims, never the JWT."""
import base64
import json
import re
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit


class Pv4(BaseHTTPRequestHandler):
    def do_GET(self):
        url = urlsplit(self.path)
        user = re.fullmatch(r"/api/v5/users/(\d+)/page_views", url.path)
        if not user:
            self.send_error(404)
            return
        query = parse_qs(url.query)
        token = self.headers.get("Authorization", "").split(".")
        if len(token) != 3 or not token[0].startswith("Bearer "):
            self.send_error(401)
            return
        claims = json.loads(base64.urlsafe_b64decode(token[1] + "=="))
        for key in ("iat", "exp", "nbf", "jti"):
            claims.pop(key, None)
        print(json.dumps([url.path, query, claims, bool(self.headers.get("X-Request-Context-Id"))], sort_keys=True), flush=True)
        limit = int(query["limit"][0])
        status = {4: 400, 5: 401, 6: 404, 7: 429, 8: 503}.get(limit, 200)
        views = [] if "last_page_view_id" in query else [{
            "request_id": "pv4-001", "timestamp": "2026-12-08T14:01:01.123Z",
            "user_id": int(user[1]), "sessionid": "visit", "http_method": "GET",
            "vhost": "www.example.com", "http_request": "/courses/1",
            "canvas_context_type": "Course", "canvas_context_id": 1,
            "controller": "courses", "action": "show", "client_ip": "192.0.2.10",
            "interaction_seconds": 10, "microseconds": 24000, "agent": "browser",
            "user_request": True, "root_account_id": 1, "asset_user_access_id": 1,
        }]
        body = json.dumps({"page_views": views} if status == 200 else {}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


if __name__ == "__main__":
    HTTPServer(("", 8080), Pv4).serve_forever()
