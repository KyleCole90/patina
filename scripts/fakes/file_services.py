#!/usr/bin/env python3
"""Private Docker-network doubles for Canvas file and search gates.

Run python3 file_services.py SERVICE [PORT] (default 8080), one per slot.
Use the container URL as inst_fs.app_host, Bedrock runtime endpoint or
path-style S3 endpoint. Set Canvadocs base URL to that URL plus /1.
Use only disposable test credentials. Requests are logged to stdout.
"""
import argparse
import base64
import hashlib
import hmac
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit


def decode(segment):
    return base64.urlsafe_b64decode(segment + "=" * (-len(segment) % 4))


class Service(BaseHTTPRequestHandler):
    objects = {}

    def log_message(self, *args):
        pass

    def reply(self, status, data=b"", mime="application/json"):
        if not isinstance(data, bytes):
            data = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        if args.service == "s3":
            self.send_header("ETag", '"' + hashlib.md5(data).hexdigest() + '"')
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def dispatch(self):
        url = urlsplit(self.path)
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        auth = self.headers.get("Authorization", "")
        print(json.dumps(dict(method=self.command, path=url.path, auth=auth.split(" ")[0],
                              body=body.decode(errors="replace") if args.service != "s3" else len(body))),
              flush=True)
        try:
            getattr(self, args.service)(url, body, auth)
        except (ValueError, KeyError, TypeError):
            self.reply(400, {"error": "invalid request"})

    do_POST = do_GET = do_HEAD = do_PUT = do_DELETE = dispatch

    def instfs(self, url, body, auth):
        if not url.path.startswith(("/files/", "/thumbnails/")):
            return self.reply(404)
        metadata = url.path.endswith("/metadata")
        token = auth.removeprefix("Bearer ") if metadata else parse_qs(url.query)["token"][0]
        head, claims, sig = token.split(".")
        key = base64.b64decode(os.environ["INSTFS_SECRET"])
        mac = hmac.digest(key, f"{head}.{claims}".encode(), "sha512")
        if not hmac.compare_digest(mac, decode(sig)) or json.loads(decode(claims))["resource"] != url.path:
            return self.reply(403)
        if metadata:
            return self.reply(200, {"size": 12} if json.loads(decode(claims)).get("tenant_auth") else {})
        self.reply(200, b"file fixture", "application/octet-stream")

    def canvadocs(self, url, body, auth):
        if auth != "Token " + os.environ["CANVADOCS_KEY"]:
            return self.reply(401)
        data = json.loads(body)
        if url.path.endswith("/documents") and data["url"]:
            return self.reply(201, {"id": "doc-1", "status": "queued"})
        if url.path.endswith("/sessions"):
            doc = data["document_id"]
            if doc in ("400", "500", "502", "503", "504"):
                return self.reply(int(doc), {"error": "fixture"})
            return self.reply(201, {"id": "session-" + str(doc)})
        self.reply(404)

    def bedrock(self, url, body, auth):
        if not auth.startswith("AWS4-HMAC-SHA256 "):
            return self.reply(403)
        data = json.loads(body)
        if url.path.endswith("/invoke"):
            if "texts" in data:
                return self.reply(200, {"embeddings": [[1.0] + [0.0] * 1023 for _ in data["texts"]]})
            if "messages" in data:
                return self.reply(200, {"content": [{"type": "text", "text": "Fixture summary"}],
                                        "usage": {"input_tokens": 12, "output_tokens": 2}})
            if "prompt" in data:
                return self.reply(200, {"generation": "Fixture summary", "prompt_token_count": 12,
                                        "generation_token_count": 2, "outputs": [{"text": "Fixture summary"}]})
        self.reply(400)

    def s3(self, url, body, auth):
        if self.command == "PUT":
            self.objects[url.path] = (body, self.headers.get_content_type())
            return self.reply(200)
        if self.command == "DELETE":
            self.objects.pop(url.path, None)
            return self.reply(204)
        if url.path in self.objects:
            return self.reply(200, *self.objects[url.path])
        self.reply(404, b"<Error><Code>NoSuchKey</Code></Error>", "application/xml")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", choices=["bedrock", "instfs", "canvadocs", "s3"])
    parser.add_argument("port", nargs="?", type=int, default=8080)
    args = parser.parse_args()
    ThreadingHTTPServer(("", args.port), Service).serve_forever()
