"""Private network stand-in for the New Quizzes migrated URL report."""
import json
from http.server import BaseHTTPRequestHandler, HTTPServer


class Reports(BaseHTTPRequestHandler):
    def do_GET(self):
        _, kind, course, file = self.path.split("/")
        base = f"https://www.example.com/courses/{course}"
        paths = {"empty": [], "unrelated": ["/assignments/0"], "file": [f"/files/{file}/download"],
                 "page": ["/pages/reference"], "both": ["/pages/reference", f"/files/{file}"]}
        body = json.dumps({base + path: {} for path in paths[kind]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


HTTPServer(("0.0.0.0", 8000), Reports).serve_forever()
