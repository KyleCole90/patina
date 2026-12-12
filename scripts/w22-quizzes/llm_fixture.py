"""A local LlmConversation HTTP endpoint for the two gate servers."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import subprocess
import atexit
from pathlib import Path
import time
import urllib.request


class Service(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def respond(self):
        path = self.path.split("?")[0]
        if path == "/_requests":
            requests, self.server.requests = self.server.requests, []
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps(requests).encode())
            return
        auth = self.headers.get("Authorization")
        signed = (auth or "").startswith("AWS4-HMAC-SHA256 Credential=fixture/")
        if signed:
            auth = "AWS4-HMAC-SHA256"
        tokens = {"AWS4-HMAC-SHA256", "Bearer test-api", "Bearer test-refresh", "Bearer replacement"}
        payload = self.rfile.read(int(self.headers.get("content-length", 0)))
        self.server.requests.append((self.command, self.path, auth if auth in tokens else None,
                                     self.headers.get("X-Account-ID"), self.headers.get("Content-Type"),
                                     json.loads(payload) if payload else None))
        status = 200
        obj = {"data": {}}
        if auth not in tokens or ("/expired/" in path and auth == "Bearer test-api"):
            status, obj = 401, {"message": "Token expired"}
        elif path == "/model/cohere.embed-multilingual-v3/invoke" and signed:
            obj = {"embeddings": [[1.0, 0.0, 0.1]]}
        elif path == "/token/refresh":
            obj = {"api_token": "replacement", "refresh_token": "next-refresh"}
        elif "/broken/" in path:
            status, obj = 409, {"error": "Conflict"}
        elif path.endswith("/documents"):
            if self.command == "GET":
                obj = {"documents": [{"id": "first", "status": "failed"}, {"id": "second", "status": "completed"}]}
            else:
                obj = {"id": "new-document"}
        elif path.endswith("/messages"):
            obj = {"data": [{"id": "m1", "text": "What?", "is_llm_message": False},
                            {"id": "m2", "text": "Hello", "is_llm_message": True, "feedback": [{"id": "f"}]}]}
        elif path.endswith("/evaluate"):
            obj = {"data": {"grade": "partial"}}
        elif path.endswith("/feedback"):
            obj = {"data": {"id": "f1"}}
        elif path.endswith("/messages/add") or path.startswith("/conversations/"):
            obj = {"data": {"learning_objective_progress": {"objectives": [{"status": "covered"}, {"status": "open"}]}}}
        elif path == "/conversations":
            obj = {"data": {"id": "new-conversation"}}
        elif path == "/conversation-context":
            obj = {"data": {"id": "new-context"}}
        elif path == "/prompts/by-code/alpha":
            obj = {"data": {"id": "prompt-1"}}
        body = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = do_PATCH = do_DELETE = respond


class Fixture:
    """Run on the slot network, where both test servers can reach it."""
    def __init__(self, container=None, *, url=None):
        if url is not None:
            self.url = url
            return
        network = subprocess.check_output(
            ["docker", "inspect", "-f", "{{range $n, $v := .NetworkSettings.Networks}}{{$n}}{{end}}", container],
            text=True,
        ).strip()
        cid = subprocess.check_output([
            "docker", "run", "--rm", "--detach", "--network", network,
            "-v", f"{Path(__file__).resolve()}:/fixture.py:ro",
            "python:3.12-slim", "python", "-B", "/fixture.py",
        ], text=True).strip()
        atexit.register(subprocess.run, ["docker", "rm", "-f", cid], stdout=subprocess.DEVNULL, check=False)
        host = subprocess.check_output(
            ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", cid], text=True,
        ).strip()
        self.url = f"http://{host}:8000"
        for _ in range(100):
            try:
                self.take_requests()
                return
            except OSError:
                time.sleep(0.1)
        raise RuntimeError("local LLM service did not start")

    def take_requests(self):
        with urllib.request.urlopen(self.url + "/_requests", timeout=5) as response:
            return json.load(response)


if __name__ == "__main__":
    import signal
    signal.alarm(1200)
    with HTTPServer(("", 8000), Service) as service:
        service.requests = []
        service.serve_forever()
