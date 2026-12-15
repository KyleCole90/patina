"""Private-network SIS fixture for synthetic courses. Log one JSON record per CSV."""

import json
from http.server import BaseHTTPRequestHandler, HTTPServer


class GradeExport(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        print(json.dumps([self.headers["Content-Type"], self.path, body.decode()]), flush=True)
        self.send_response(200)
        self.end_headers()


if __name__ == "__main__":
    HTTPServer(("", 8093), GradeExport).serve_forever()
