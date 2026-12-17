#!/usr/bin/env python3
"""Isolated fake HTTP server for w29-jobs-copyworker Gate 1 parity tests.

Runs on an --internal Docker network (198.51.100.0/24, outside CanvasHttp's
blocked IP ranges, with zero external internet access).
"""
import http.server
import socketserver
import sys


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        sys.stderr.write(f"[fake_http] {self.address_string()} {fmt % args}\n")

    def send_bytes(self, code, body, content_type="application/octet-stream", extra_headers=None):
        self.send_response(code)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        for k, v in (extra_headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if body:
            self.wfile.write(body)

    def do_GET(self):
        if self.path == "/images/delete.png":
            self.send_bytes(200, b"asdf", "image/png")
        elif self.path == "/files/hello.txt":
            self.send_bytes(200, b"hello world", "text/plain; charset=utf-8")
        elif self.path == "/test":
            self.send_bytes(200, b"second", "text/plain")
        elif self.path == "/big":
            self.send_bytes(200, b"x" * 2048, "text/plain")
        elif self.path == "/essay.txt":
            self.send_bytes(200, b"my homework essay", "text/plain")
        elif self.path == "/redir1":
            self.send_bytes(302, b"", extra_headers={"Location": "/files/hello.txt"})
        elif self.path == "/loop":
            self.send_bytes(302, b"", extra_headers={"Location": "http://files.fake.test/loop"})
        elif self.path == "/missing":
            self.send_bytes(404, b"not found here", "text/plain")
        else:
            self.send_bytes(404, b"unknown path", "text/plain")


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 80
    with Server(("0.0.0.0", port), Handler) as srv:
        sys.stderr.write(f"[fake_http] listening on 0.0.0.0:{port}\n")
        srv.serve_forever()
