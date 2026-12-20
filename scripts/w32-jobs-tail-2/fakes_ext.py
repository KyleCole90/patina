#!/usr/bin/env python3
"""Unified isolated loopback fake suite for W29 gaps-external (slot 12).
Runs strictly on the --internal docker network w29-ext-12 (ZERO external sends).

Ports:
  9001 - SAML UK Federation & InCommon MDQ HTTP server
  9002 - S3 REST API fake (PUT/GET/HEAD/DELETE/CopyObject/ListObjectsV2)
  9003 - InstFS HS512-verifying HTTP fake (upload/download/duplicate/delete)
  9004 - AWS SQS fake (both JSON 1.0 x-amz-target and Query XML Action=)
  9005 - AWS Kinesis fake (PutRecord / PutRecords)
  9006 - Admin & IMAP control HTTP API
  9143 - IMAP plain TCP server (RFC 3501 minimal)
  8500 - Consul HTTP API (KV + Event fire with optional Redis HaStore invalidation)
  8125 - StatsD UDP listener
"""
import base64
import hashlib
import hmac
import json
import os
import re
import socket
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlparse
from xml.sax.saxutils import escape as xml_escape

SAML_DIR = os.environ.get("SAML_DIR", "/fakes/saml")
INSTFS_SECRET = base64.b64decode(os.environ.get("INSTFS_SECRET_B64", base64.b64encode(b"w29-instfs-test-secret-0123456789").decode()))
REDIS_HOST = os.environ.get("REDIS_HOST", "w30-redis-12")
REDIS_PORT = int(os.environ.get("REDIS_PORT", "6379"))
REDIS_DB = int(os.environ.get("REDIS_DB", "13"))

LOCK = threading.Lock()
STATE = {
    "saml": {"mode": "v1", "requests": []},
    "s3": {"objects": {}, "requests": []},
    "instfs": {"files": {}, "requests": [], "auth_failures": 0, "fail_uploads": 0},
    "sqs": {"queues": {}, "requests": []},
    "kinesis": {"records": [], "requests": [], "fail_next": False},
    "consul": {"kv": {}, "events": [], "invalidate_redis": True, "requests": []},
    "statsd": {"packets": []},
    "imap": {"folders": {"INBOX": [], "errors": []}, "next_uid": 1, "commands": []},
}


def redis_del_key(key: str):
    """Minimal RESP client to delete a key on w29-redis-12 (simulates consume_consul_events)."""
    try:
        with socket.create_connection((REDIS_HOST, REDIS_PORT), timeout=2) as sock:
            def send_cmd(*args):
                buf = f"*{len(args)}\r\n".encode()
                for a in args:
                    b = a.encode() if isinstance(a, str) else a
                    buf += f"${len(b)}\r\n".encode() + b + b"\r\n"
                sock.sendall(buf)
                sock.recv(1024)
            send_cmd("SELECT", str(REDIS_DB))
            send_cmd("DEL", key)
    except Exception as exc:
        print(f"[consul-redis-del] error: {exc}", flush=True)


def akid(h):
    a = h.headers.get("Authorization") or ""
    m = re.search(r"Credential=([^/]+)/", a) or re.search(r"X-Amz-Credential=([^%/&]+)", h.path)
    return m.group(1) if m else None


class JsonHandler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def _read_body(self) -> bytes:
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n > 0 else b""

    def _send(self, status: int, body: bytes, ctype: str = "application/json", extra_headers=None):
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        for k, v in (extra_headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def _send_json(self, status: int, obj, extra_headers=None):
        self._send(status, json.dumps(obj).encode("utf-8"), "application/json", extra_headers)


# ---------------------------------------------------------------------------
# 1. SAML UK Federation & InCommon MDQ (port 9001)
# ---------------------------------------------------------------------------
class SamlHandler(JsonHandler):
    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                STATE["saml"] = {"mode": "v1", "requests": []}
            return self._send_json(200, {"ok": True})
        if parsed.path == "/_admin/mode":
            data = json.loads(body or b"{}")
            with LOCK:
                STATE["saml"]["mode"] = data.get("mode", "v1")
            return self._send_json(200, {"mode": STATE["saml"]["mode"]})
        self._send_json(404, {"error": "not found"})

    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/_admin/requests":
            with LOCK:
                return self._send_json(200, STATE["saml"]["requests"])
        inm = self.headers.get("If-None-Match")
        with LOCK:
            mode = STATE["saml"]["mode"]
            STATE["saml"]["requests"].append({
                "path": self.path,
                "if_none_match": inm,
                "mode": mode,
            })

        # UK Federation endpoints
        mode_map = {
            "v1": ("ukfed_v1.xml", '"ukfed-v1"'),
            "v2": ("ukfed_v2.xml", '"ukfed-v2"'),
            "bad-sig": ("ukfed_bad_sig.xml", '"ukfed-bad"'),
            "unsigned": ("ukfed_unsigned.xml", '"ukfed-unsigned"'),
            "expired": ("ukfed_expired.xml", '"ukfed-expired"'),
            "single": ("mdq_v1.xml", '"ukfed-single"'),
        }
        uk_files = {
            "/ukfed/valid.xml": mode_map.get(mode, ("ukfed_v1.xml", '"ukfed-v1"')),
            "/ukfed/v1.xml": ("ukfed_v1.xml", '"ukfed-v1"'),
            "/ukfed/v2.xml": ("ukfed_v2.xml", '"ukfed-v2"'),
            "/ukfed/expired.xml": ("ukfed_expired.xml", '"ukfed-expired"'),
            "/ukfed/bad-sig.xml": ("ukfed_bad_sig.xml", '"ukfed-bad"'),
            "/ukfed/unsigned.xml": ("ukfed_unsigned.xml", '"ukfed-unsigned"'),
            "/ukfed/single.xml": ("mdq_v1.xml", '"ukfed-single"'),
        }
        if parsed.path in uk_files:
            fname, etag = uk_files[parsed.path]
            if inm and inm == etag:
                return self._send(304, b"", "application/xml", {"ETag": etag})
            data = open(os.path.join(SAML_DIR, fname), "rb").read()
            return self._send(200, data, "application/samlmetadata+xml", {"ETag": etag})

        # InCommon MDQ endpoint: /mdq/entities/<urlencoded_entity_id>
        if parsed.path.startswith("/mdq/entities/"):
            raw_ent = parsed.path[len("/mdq/entities/"):]
            ent = unquote(raw_ent)
            if ent == "https://idp.incommon.invalid/shibboleth":
                etag = f'"mdq-{mode}"'
                if inm and inm == etag:
                    return self._send(304, b"", "application/xml", {"ETag": etag})
                fname = "mdq_v2.xml" if mode == "v2" else "mdq_v1.xml"
                data = open(os.path.join(SAML_DIR, fname), "rb").read()
                return self._send(200, data, "application/samlmetadata+xml", {"ETag": etag})
            return self._send(404, b"Entity not found", "text/plain")

        self._send(404, b"Not found", "text/plain")


# ---------------------------------------------------------------------------
# 2. S3 Loopback Fake (port 9002)
# ---------------------------------------------------------------------------
class S3Handler(JsonHandler):
    def _bucket_key(self):
        parsed = urlparse(self.path)
        host = (self.headers.get("Host") or "").split(":")[0]
        parts = parsed.path.lstrip("/").split("/", 1)
        if host.endswith(".fakes12.invalid"):
            bucket = host[:-len(".fakes12.invalid")]
            key = parsed.path.lstrip("/")
        else:
            bucket = parts[0] if parts else ""
            key = parts[1] if len(parts) > 1 else ""
        return parsed, bucket, unquote(key)

    def _record(self, bucket, key, extra=None):
        rec = {
            "method": self.command,
            "path": self.path,
            "bucket": bucket,
            "key": key,
            "has_auth": bool(self.headers.get("Authorization") or "X-Amz-Signature" in self.path or "Signature=" in self.path),
            "copy_source": self.headers.get("x-amz-copy-source"),
            "content_type": self.headers.get("Content-Type"),
            "akid": akid(self),
            "acl": self.headers.get("x-amz-acl"),
            "cache_control": self.headers.get("Cache-Control"),
        }
        if extra:
            rec.update(extra)
        with LOCK:
            STATE["s3"]["requests"].append(rec)

    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                STATE["s3"] = {"objects": {}, "requests": []}
            return self._send_json(200, {"ok": True})
        if parsed.path == "/_admin/put":
            data = json.loads(body)
            k = f"{data['bucket']}/{data['key']}"
            raw = base64.b64decode(data["body_b64"])
            with LOCK:
                STATE["s3"]["objects"][k] = {"body": raw, "content_type": data.get("content_type", "application/octet-stream")}
            return self._send_json(200, {"ok": True})
        # Multi-object delete POST /{bucket}?delete
        _, bucket, _ = self._bucket_key()
        self._record(bucket, "", {"body_len": len(body)})
        deleted = []
        for m in re.finditer(rb"<Key>(.*?)</Key>", body):
            k = m.group(1).decode("utf-8")
            with LOCK:
                STATE["s3"]["objects"].pop(f"{bucket}/{k}", None)
            deleted.append(f"<Deleted><Key>{xml_escape(k)}</Key></Deleted>")
        xml = f'<?xml version="1.0" encoding="UTF-8"?><DeleteResult>{"".join(deleted)}</DeleteResult>'.encode()
        self._send(200, xml, "application/xml")

    def do_GET(self):
        parsed, bucket, key = self._bucket_key()
        if parsed.path == "/_admin/state":
            with LOCK:
                objs = {
                    k: {"size": len(v["body"]), "sha256": hashlib.sha256(v["body"]).hexdigest(), "content_type": v["content_type"]}
                    for k, v in STATE["s3"]["objects"].items()
                }
                return self._send_json(200, {"objects": objs, "requests": STATE["s3"]["requests"]})
        self._record(bucket, key)
        if not key:
            qs = parse_qs(parsed.query)
            prefix = (qs.get("prefix") or [""])[0]
            with LOCK:
                items = []
                for k, v in sorted(STATE["s3"]["objects"].items()):
                    if k.startswith(f"{bucket}/{prefix}"):
                        rel = k[len(bucket) + 1:]
                        etag = hashlib.md5(v["body"]).hexdigest()
                        items.append(f"<Contents><Key>{xml_escape(rel)}</Key><Size>{len(v['body'])}</Size><ETag>\"{etag}\"</ETag></Contents>")
            xml = f'<?xml version="1.0" encoding="UTF-8"?><ListBucketResult><Name>{xml_escape(bucket)}</Name><IsTruncated>false</IsTruncated>{"".join(items)}</ListBucketResult>'.encode()
            return self._send(200, xml, "application/xml")
        with LOCK:
            obj = STATE["s3"]["objects"].get(f"{bucket}/{key}")
        if not obj:
            return self._send(404, b"<Error><Code>NoSuchKey</Code></Error>", "application/xml")
        etag = hashlib.md5(obj["body"]).hexdigest()
        self._send(200, obj["body"], obj["content_type"], {"ETag": f'"{etag}"'})

    def do_HEAD(self):
        _, bucket, key = self._bucket_key()
        self._record(bucket, key)
        with LOCK:
            obj = STATE["s3"]["objects"].get(f"{bucket}/{key}")
        if not obj:
            return self._send(404, b"", "application/xml")
        etag = hashlib.md5(obj["body"]).hexdigest()
        self._send(200, b"", obj["content_type"], {"ETag": f'"{etag}"', "Content-Length": str(len(obj["body"]))})

    def do_PUT(self):
        _, bucket, key = self._bucket_key()
        body = self._read_body()
        copy_src = self.headers.get("x-amz-copy-source")
        if copy_src:
            src_clean = unquote(copy_src.lstrip("/"))
            self._record(bucket, key, {"copy_from": src_clean})
            with LOCK:
                src_obj = STATE["s3"]["objects"].get(src_clean)
                if not src_obj:
                    return self._send(404, b"<Error><Code>NoSuchKey</Code></Error>", "application/xml")
                STATE["s3"]["objects"][f"{bucket}/{key}"] = dict(src_obj)
                etag = hashlib.md5(src_obj["body"]).hexdigest()
            xml = f'<?xml version="1.0" encoding="UTF-8"?><CopyObjectResult><LastModified>2026-12-17T00:00:00.000Z</LastModified><ETag>"{etag}"</ETag></CopyObjectResult>'.encode()
            return self._send(200, xml, "application/xml")
        ct = self.headers.get("Content-Type", "application/octet-stream")
        self._record(bucket, key, {"size": len(body), "sha256": hashlib.sha256(body).hexdigest()})
        with LOCK:
            STATE["s3"]["objects"][f"{bucket}/{key}"] = {"body": body, "content_type": ct}
        etag = hashlib.md5(body).hexdigest()
        self._send(200, b"", "application/xml", {"ETag": f'"{etag}"'})

    def do_DELETE(self):
        _, bucket, key = self._bucket_key()
        self._record(bucket, key)
        with LOCK:
            STATE["s3"]["objects"].pop(f"{bucket}/{key}", None)
        self._send(204, b"", "application/xml")


# ---------------------------------------------------------------------------
# 3. InstFS HS512-verifying Fake (port 9003)
# ---------------------------------------------------------------------------
def b64url_decode(s: str) -> bytes:
    return base64.urlsafe_b64decode(s + "=" * ((4 - len(s) % 4) % 4))


def verify_hs512(token: str):
    parts = token.split(".")
    if len(parts) != 3:
        return None
    signing = f"{parts[0]}.{parts[1]}".encode("ascii")
    expected = hmac.new(INSTFS_SECRET, signing, hashlib.sha512).digest()
    try:
        actual = b64url_decode(parts[2])
    except Exception:
        return None
    if not hmac.compare_digest(expected, actual):
        return None
    try:
        return json.loads(b64url_decode(parts[1]).decode("utf-8"))
    except Exception:
        return None


def parse_multipart_first(content_type: str, body: bytes):
    m = re.search(r'boundary=(?:"([^"]+)"|([^;\s]+))', content_type or "")
    if not m:
        return body, "application/octet-stream", "file"
    delim = b"--" + (m.group(1) or m.group(2)).encode("latin1")
    for part in body.split(delim)[1:]:
        if part.startswith(b"--"):
            break
        if part.startswith(b"\r\n"):
            part = part[2:]
        if b"\r\n\r\n" not in part:
            continue
        hdr, payload = part.split(b"\r\n\r\n", 1)
        if payload.endswith(b"\r\n"):
            payload = payload[:-2]
        ct = "application/octet-stream"
        fn = "file"
        for line in hdr.decode("latin1", errors="replace").split("\r\n"):
            if line.lower().startswith("content-type:"):
                ct = line.split(":", 1)[1].strip()
            elif line.lower().startswith("content-disposition:"):
                fm = re.search(r'filename="([^"]*)"', line)
                if fm:
                    fn = fm.group(1)
        return payload, ct, fn
    return body, "application/octet-stream", "file"


class InstFsHandler(JsonHandler):
    def _auth(self, parsed):
        qs = parse_qs(parsed.query)
        tok = (qs.get("token") or [""])[0]
        if not tok and (self.headers.get("Authorization") or "").startswith("Bearer "):
            tok = self.headers["Authorization"][7:]
        claims = verify_hs512(tok)
        if claims is None:
            with LOCK:
                STATE["instfs"]["auth_failures"] += 1
            self._send_json(401, {"error": "invalid token"})
            return None
        return claims

    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/_admin/bytes":
            with LOCK:
                return self._send_json(200, [
                    [name, ct, base64.b64encode(data).decode()]
                    for data, ct, name in STATE["instfs"]["files"].values()
                ])
        if parsed.path == "/_admin/state":
            with LOCK:
                files = {
                    u: {"size": len(v[0]), "sha256": hashlib.sha256(v[0]).hexdigest(), "ct": v[1], "name": v[2]}
                    for u, v in STATE["instfs"]["files"].items()
                }
                return self._send_json(200, {
                    "files": files,
                    "requests": STATE["instfs"]["requests"],
                    "auth_failures": STATE["instfs"]["auth_failures"],
                })
        if self._auth(parsed) is None:
            return
        m = re.match(r"^/files/([^/]+)", parsed.path)
        if not m:
            return self._send_json(404, {"error": "not found"})
        fid = m.group(1)
        with LOCK:
            STATE["instfs"]["requests"].append({"method": "GET", "path": parsed.path})
            entry = STATE["instfs"]["files"].get(fid)
        if not entry:
            return self._send_json(404, {"error": "not found"})
        self._send(200, entry[0], entry[1])

    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                STATE["instfs"] = {"files": {}, "requests": [], "auth_failures": 0, "fail_uploads": 0}
            return self._send_json(200, {"ok": True})
        if parsed.path == "/_admin/fail_uploads":
            # the next n POST /files answer 503
            with LOCK:
                STATE["instfs"]["fail_uploads"] = int(json.loads(body)["n"])
            return self._send_json(200, {"ok": True})
        if parsed.path == "/_admin/seed":
            data = json.loads(body)
            with LOCK:
                STATE["instfs"]["files"][data["uuid"]] = (
                    base64.b64decode(data["body_b64"]),
                    data.get("ct", "text/plain"),
                    data.get("name", "seed.txt"),
                )
            return self._send_json(200, {"ok": True})
        if self._auth(parsed) is None:
            return
        m_dup = re.match(r"^/files/([^/]+)/duplicate$", parsed.path)
        if m_dup:
            src_id = m_dup.group(1)
            with LOCK:
                STATE["instfs"]["requests"].append({"method": "POST", "path": parsed.path})
                entry = STATE["instfs"]["files"].get(src_id)
                if not entry:
                    return self._send_json(404, {"error": "not found"})
                new_id = str(uuid.uuid4())
                STATE["instfs"]["files"][new_id] = entry
            return self._send_json(201, {"id": new_id, "instfs_uuid": new_id})
        if parsed.path == "/files":
            payload, ct, fn = parse_multipart_first(self.headers.get("Content-Type", ""), body)
            new_id = str(uuid.uuid4())
            with LOCK:
                if STATE["instfs"]["fail_uploads"] > 0:
                    STATE["instfs"]["fail_uploads"] -= 1
                    STATE["instfs"]["requests"].append({"method": "POST", "path": parsed.path, "status": 503})
                    return self._send_json(503, {"error": "fake outage"})
                STATE["instfs"]["requests"].append({"method": "POST", "path": parsed.path, "size": len(payload)})
                STATE["instfs"]["files"][new_id] = (payload, ct, fn)
            return self._send_json(201, {"id": new_id, "instfs_uuid": new_id})
        self._send_json(404, {"error": "not found"})

    def do_DELETE(self):
        parsed = urlparse(self.path)
        if self._auth(parsed) is None:
            return
        m = re.match(r"^/files/([^/]+)$", parsed.path)
        if not m:
            return self._send_json(404, {"error": "not found"})
        fid = m.group(1)
        with LOCK:
            STATE["instfs"]["requests"].append({"method": "DELETE", "path": parsed.path})
            gone = STATE["instfs"]["files"].pop(fid, None)
        if gone is None:
            return self._send_json(404, {"error": "not found"})
        self._send_json(200, {"deleted": fid})


# ---------------------------------------------------------------------------
# 4. AWS SQS Fake (JSON 1.0 + Query XML) (port 9004)
# ---------------------------------------------------------------------------
class SqsHandler(JsonHandler):
    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/_admin/state":
            with LOCK:
                return self._send_json(200, STATE["sqs"])
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                STATE["sqs"] = {"queues": {}, "requests": []}
            return self._send_json(200, {"ok": True})
        if parsed.path == "/_admin/enqueue":
            data = json.loads(body)
            qname = data["queue"]
            with LOCK:
                q = STATE["sqs"]["queues"].setdefault(qname, [])
                for msg in data.get("messages", []):
                    q.append({
                        "MessageId": str(uuid.uuid4()),
                        "ReceiptHandle": f"rh-{uuid.uuid4()}",
                        "Body": msg if isinstance(msg, str) else json.dumps(msg),
                        "MD5OfBody": hashlib.md5((msg if isinstance(msg, str) else json.dumps(msg)).encode()).hexdigest(),
                        "visible": True,
                    })
            return self._send_json(200, {"ok": True, "count": len(STATE["sqs"]["queues"][qname])})

        target = self.headers.get("X-Amz-Target") or self.headers.get("x-amz-target")
        if target and target.startswith("AmazonSQS."):
            op = target.split(".", 1)[1]
            params = json.loads(body or b"{}")
            is_json = True
        else:
            qs = parse_qs(body.decode("utf-8", errors="replace"))
            op = (qs.get("Action") or [""])[0]
            params = {k: v[0] for k, v in qs.items()}
            is_json = False

        with LOCK:
            STATE["sqs"]["requests"].append({
                "op": op,
                "protocol": "json" if is_json else "xml",
                "path": parsed.path,
                "has_auth": bool(self.headers.get("Authorization")),
                "akid": akid(self),
                "params": params,
            })

        def qname_from_url(url_or_path: str) -> str:
            p = urlparse(url_or_path).path.rstrip("/")
            return p.rsplit("/", 1)[-1]

        if op == "GetQueueUrl":
            qn = params.get("QueueName", "default")
            with LOCK:
                STATE["sqs"]["queues"].setdefault(qn, [])
            qurl = f"http://fakes12.invalid:9004/000000000000/{qn}"
            if is_json:
                return self._send_json(200, {"QueueUrl": qurl}, {"Content-Type": "application/x-amz-json-1.0"})
            xml = f"<GetQueueUrlResponse><GetQueueUrlResult><QueueUrl>{xml_escape(qurl)}</QueueUrl></GetQueueUrlResult></GetQueueUrlResponse>".encode()
            return self._send(200, xml, "text/xml")

        if op == "GetQueueAttributes":
            qn = qname_from_url(params.get("QueueUrl") or parsed.path)
            with LOCK:
                msgs = STATE["sqs"]["queues"].get(qn, [])
                vis = sum(1 for m in msgs if m["visible"])
                invis = sum(1 for m in msgs if not m["visible"])
            attrs = {
                "ApproximateNumberOfMessages": str(vis),
                "ApproximateNumberOfMessagesNotVisible": str(invis),
            }
            if is_json:
                return self._send_json(200, {"Attributes": attrs}, {"Content-Type": "application/x-amz-json-1.0"})
            entries = "".join(f"<Attribute><Name>{k}</Name><Value>{v}</Value></Attribute>" for k, v in attrs.items())
            xml = f"<GetQueueAttributesResponse><GetQueueAttributesResult>{entries}</GetQueueAttributesResult></GetQueueAttributesResponse>".encode()
            return self._send(200, xml, "text/xml")

        if op == "ReceiveMessage":
            qn = qname_from_url(params.get("QueueUrl") or parsed.path)
            max_n = int(params.get("MaxNumberOfMessages", 1))
            taken = []
            with LOCK:
                for m in STATE["sqs"]["queues"].get(qn, []):
                    if m["visible"] and len(taken) < max_n:
                        m["visible"] = False
                        taken.append({
                            "MessageId": m["MessageId"],
                            "ReceiptHandle": m["ReceiptHandle"],
                            "MD5OfBody": m["MD5OfBody"],
                            "Body": m["Body"],
                        })
            if not taken and int(params.get("WaitTimeSeconds", 0) or 0) > 0:
                time.sleep(min(int(params["WaitTimeSeconds"]), 3))
            if is_json:
                return self._send_json(200, {"Messages": taken}, {"Content-Type": "application/x-amz-json-1.0"})
            items = "".join(
                f"<Message><MessageId>{m['MessageId']}</MessageId><ReceiptHandle>{m['ReceiptHandle']}</ReceiptHandle>"
                f"<MD5OfBody>{m['MD5OfBody']}</MD5OfBody><Body>{xml_escape(m['Body'])}</Body></Message>"
                for m in taken
            )
            xml = f"<ReceiveMessageResponse><ReceiveMessageResult>{items}</ReceiveMessageResult></ReceiveMessageResponse>".encode()
            return self._send(200, xml, "text/xml")

        if op == "DeleteMessage":
            qn = qname_from_url(params.get("QueueUrl") or parsed.path)
            rh = params.get("ReceiptHandle")
            with LOCK:
                if qn in STATE["sqs"]["queues"]:
                    STATE["sqs"]["queues"][qn] = [m for m in STATE["sqs"]["queues"][qn] if m["ReceiptHandle"] != rh]
            if is_json:
                return self._send_json(200, {}, {"Content-Type": "application/x-amz-json-1.0"})
            return self._send(200, b"<DeleteMessageResponse/>", "text/xml")

        if op == "DeleteMessageBatch":
            qn = qname_from_url(params.get("QueueUrl") or parsed.path)
            entries = params.get("Entries") or []
            handles = {e.get("ReceiptHandle") for e in entries}
            with LOCK:
                if qn in STATE["sqs"]["queues"]:
                    STATE["sqs"]["queues"][qn] = [m for m in STATE["sqs"]["queues"][qn] if m["ReceiptHandle"] not in handles]
            ok = [{"Id": e.get("Id")} for e in entries]
            return self._send_json(200, {"Successful": ok, "Failed": []}, {"Content-Type": "application/x-amz-json-1.0"})

        if op == "SendMessage":
            qn = qname_from_url(params.get("QueueUrl") or parsed.path)
            mb = params.get("MessageBody", "")
            mid = str(uuid.uuid4())
            md5 = hashlib.md5(mb.encode()).hexdigest()
            with LOCK:
                STATE["sqs"]["queues"].setdefault(qn, []).append({
                    "MessageId": mid,
                    "ReceiptHandle": f"rh-{uuid.uuid4()}",
                    "Body": mb,
                    "MD5OfBody": md5,
                    "visible": True,
                })
            if is_json:
                return self._send_json(200, {"MessageId": mid, "MD5OfMessageBody": md5}, {"Content-Type": "application/x-amz-json-1.0"})
            xml = f"<SendMessageResponse><SendMessageResult><MessageId>{mid}</MessageId><MD5OfMessageBody>{md5}</MD5OfMessageBody></SendMessageResult></SendMessageResponse>".encode()
            return self._send(200, xml, "text/xml")

        self._send_json(400, {"error": f"unsupported sqs op {op}"})


# ---------------------------------------------------------------------------
# 5. AWS Kinesis Fake (port 9005)
# ---------------------------------------------------------------------------
class KinesisHandler(JsonHandler):
    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/_admin/state":
            with LOCK:
                return self._send_json(200, STATE["kinesis"])
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                STATE["kinesis"] = {"records": [], "requests": [], "fail_next": False}
            return self._send_json(200, {"ok": True})
        target = self.headers.get("X-Amz-Target") or self.headers.get("x-amz-target") or ""
        data = json.loads(body or b"{}")
        op = target.split(".", 1)[-1]
        with LOCK:
            STATE["kinesis"]["requests"].append({
                "op": op,
                "stream": data.get("StreamName"),
                "has_auth": bool(self.headers.get("Authorization")),
            })
            if op == "PutRecords":
                recs = data.get("Records", [])
                resp_recs = []
                for idx, r in enumerate(recs):
                    raw = base64.b64decode(r["Data"]).decode("utf-8", errors="replace")
                    try:
                        decoded = json.loads(raw)
                    except Exception:
                        decoded = raw
                    STATE["kinesis"]["records"].append({
                        "stream": data.get("StreamName"),
                        "partition_key": r.get("PartitionKey"),
                        "data": decoded,
                    })
                    resp_recs.append({"SequenceNumber": str(idx + 1), "ShardId": "shardId-000000000000"})
                return self._send_json(200, {"FailedRecordCount": 0, "Records": resp_recs}, {"Content-Type": "application/x-amz-json-1.1"})
            if op == "PutRecord":
                raw = base64.b64decode(data["Data"]).decode("utf-8", errors="replace")
                try:
                    decoded = json.loads(raw)
                except Exception:
                    decoded = raw
                STATE["kinesis"]["records"].append({
                    "stream": data.get("StreamName"),
                    "partition_key": data.get("PartitionKey"),
                    "data": decoded,
                })
                return self._send_json(200, {"SequenceNumber": "1", "ShardId": "shardId-000000000000"}, {"Content-Type": "application/x-amz-json-1.1"})
        self._send_json(400, {"error": f"unsupported kinesis op {op}"})


# ---------------------------------------------------------------------------
# 6. Consul + HaStore Invalidation Listener (port 8500)
# ---------------------------------------------------------------------------
class ConsulHandler(JsonHandler):
    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/_admin/state":
            with LOCK:
                return self._send_json(200, {"consul": STATE["consul"], "statsd": STATE["statsd"]})
        if parsed.path.startswith("/v1/kv/"):
            k = parsed.path[len("/v1/kv/"):]
            qs = parse_qs(parsed.query)
            with LOCK:
                STATE["consul"]["requests"].append({"method": "GET", "path": self.path})
                if "keys" in qs:
                    matches = [key for key in STATE["consul"]["kv"] if key.startswith(k)]
                    return self._send_json(200, matches) if matches else self._send(404, b"", "text/plain")
                val = STATE["consul"]["kv"].get(k)
            if val is None:
                return self._send(404, b"", "text/plain")
            if "raw" in qs:
                return self._send(200, val.encode("utf-8"), "text/plain")
            return self._send_json(200, [{
                "Key": k,
                "Value": base64.b64encode(val.encode("utf-8")).decode("ascii"),
                "ModifyIndex": 1,
            }])
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                STATE["consul"] = {"kv": {}, "events": [], "invalidate_redis": True, "requests": []}
                STATE["statsd"] = {"packets": []}
            return self._send_json(200, {"ok": True})
        if parsed.path == "/_admin/config":
            data = json.loads(body or b"{}")
            with LOCK:
                if "invalidate_redis" in data:
                    STATE["consul"]["invalidate_redis"] = bool(data["invalidate_redis"])
            return self._send_json(200, {"invalidate_redis": STATE["consul"]["invalidate_redis"]})
        self._send_json(404, {"error": "not found"})

    def do_PUT(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path.startswith("/v1/kv/"):
            k = parsed.path[len("/v1/kv/"):]
            with LOCK:
                STATE["consul"]["kv"][k] = body.decode("utf-8", errors="replace")
                STATE["consul"]["requests"].append({"method": "PUT", "path": self.path})
            return self._send_json(200, True)
        if parsed.path.startswith("/v1/event/fire/"):
            name = parsed.path[len("/v1/event/fire/"):]
            qs = parse_qs(parsed.query)
            dc = (qs.get("dc") or [None])[0]
            payload = body.decode("utf-8", errors="replace")
            with LOCK:
                STATE["consul"]["events"].append({"name": name, "dc": dc, "payload": payload})
                STATE["consul"]["requests"].append({"method": "PUT", "path": self.path, "payload": payload})
                do_inv = STATE["consul"]["invalidate_redis"]
            if do_inv and payload:
                key = payload.split("|", 1)[1] if payload.startswith("DELETE|") else payload
                redis_del_key(key)
            return self._send_json(200, {"ID": str(uuid.uuid4()), "Name": name, "Payload": base64.b64encode(body).decode()})
        self._send_json(404, {"error": "not found"})


# ---------------------------------------------------------------------------
# 7. IMAP Loopback Fake (port 9143) + Admin (port 9006)
# ---------------------------------------------------------------------------
class ImapAdminHandler(JsonHandler):
    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/_admin/state":
            with LOCK:
                folders = {
                    fn: [{"uid": m["uid"], "flags": list(m["flags"]), "size": len(m["raw"])} for m in msgs]
                    for fn, msgs in STATE["imap"]["folders"].items()
                }
                return self._send_json(200, {"folders": folders, "commands": STATE["imap"]["commands"]})
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        parsed = urlparse(self.path)
        body = self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                STATE["imap"] = {"folders": {"INBOX": []}, "next_uid": 1, "commands": []}
            return self._send_json(200, {"ok": True})
        if parsed.path == "/_admin/seed":
            data = json.loads(body)
            folder = data.get("folder", "INBOX")
            with LOCK:
                msgs = STATE["imap"]["folders"].setdefault(folder, [])
                for raw in data.get("messages", []):
                    uid = STATE["imap"]["next_uid"]
                    STATE["imap"]["next_uid"] += 1
                    msgs.append({"uid": uid, "raw": raw.encode("utf-8"), "flags": set()})
            return self._send_json(200, {"ok": True})
        self._send_json(404, {"error": "not found"})


def handle_imap_client(conn: socket.socket):
    try:
        conn.sendall(b"* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] w29-fakes-12 IMAP ready\r\n")
        selected = "INBOX"
        buf = b""
        while True:
            chunk = conn.recv(4096)
            if not chunk:
                break
            buf += chunk
            while b"\r\n" in buf or b"\n" in buf:
                sep = b"\r\n" if b"\r\n" in buf else b"\n"
                line, buf = buf.split(sep, 1)
                text = line.decode("utf-8", errors="replace").strip()
                if not text:
                    continue
                parts = text.split(None, 2)
                tag = parts[0]
                cmd = parts[1].upper() if len(parts) > 1 else ""
                arg = parts[2] if len(parts) > 2 else ""
                with LOCK:
                    STATE["imap"]["commands"].append(f"{cmd} {arg}".strip())
                is_uid = False
                if cmd == "UID" and arg:
                    sub = arg.split(None, 1)
                    cmd = sub[0].upper()
                    arg = sub[1] if len(sub) > 1 else ""
                    is_uid = True

                if cmd == "CAPABILITY":
                    conn.sendall(f"* CAPABILITY IMAP4rev1\r\n{tag} OK CAPABILITY completed\r\n".encode())
                elif cmd == "NOOP":
                    conn.sendall(f"{tag} OK NOOP completed\r\n".encode())
                elif cmd == "LOGIN":
                    conn.sendall(f"{tag} OK LOGIN completed\r\n".encode())
                elif cmd == "LOGOUT":
                    conn.sendall(f"* BYE logging out\r\n{tag} OK LOGOUT completed\r\n".encode())
                    return
                elif cmd in ("SELECT", "EXAMINE"):
                    selected = arg.strip().strip('"')
                    with LOCK:
                        msgs = STATE["imap"]["folders"].setdefault(selected, [])
                        n = len(msgs)
                        unseen = sum(1 for m in msgs if "\\Seen" not in m["flags"])
                    conn.sendall(
                        f"* {n} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY 1] ok\r\n"
                        f"* OK [UNSEEN {unseen}] ok\r\n{tag} OK [READ-WRITE] {cmd} completed\r\n".encode()
                    )
                elif cmd == "STATUS":
                    m = re.match(r'^"?([^"\s]+)"?\s+\((.*)\)$', arg)
                    folder = m.group(1) if m else "INBOX"
                    with LOCK:
                        msgs = STATE["imap"]["folders"].get(folder, [])
                        n = len(msgs)
                        unseen = sum(1 for msg in msgs if "\\Seen" not in msg["flags"])
                    conn.sendall(f'* STATUS "{folder}" (MESSAGES {n} UNSEEN {unseen})\r\n{tag} OK STATUS completed\r\n'.encode())
                elif cmd == "CREATE":
                    folder = arg.strip().strip('"')
                    with LOCK:
                        STATE["imap"]["folders"].setdefault(folder, [])
                    conn.sendall(f"{tag} OK CREATE completed\r\n".encode())
                elif cmd == "LIST":
                    toks = re.findall(r'"([^"]*)"|(\S+)', arg)
                    pat = (toks[-1][0] or toks[-1][1]) if toks else "*"
                    with LOCK:
                        fnames = [f for f in STATE["imap"]["folders"].keys() if pat in ("*", "%", f)]
                    resp = "".join(f'* LIST (\\HasNoChildren) "/" "{fn}"\r\n' for fn in fnames)
                    conn.sendall(f"{resp}{tag} OK LIST completed\r\n".encode())
                elif cmd == "SEARCH":
                    with LOCK:
                        msgs = STATE["imap"]["folders"].get(selected, [])
                        ids = []
                        upper = arg.upper()
                        for idx, m in enumerate(msgs, 1):
                            if "UNSEEN" in upper and "\\Seen" in m["flags"]:
                                continue
                            if "UNDELETED" in upper and "\\Deleted" in m["flags"]:
                                continue
                            ids.append(str(m["uid"] if is_uid else idx))
                    conn.sendall(f"* SEARCH {' '.join(ids)}\r\n{tag} OK SEARCH completed\r\n".encode())
                elif cmd == "FETCH":
                    seq_part, _, _ = arg.partition(" ")
                    want_ids = [int(x) for x in seq_part.split(",") if x.isdigit()]
                    with LOCK:
                        msgs = STATE["imap"]["folders"].get(selected, [])
                        for idx, m in enumerate(msgs, 1):
                            mid = m["uid"] if is_uid else idx
                            if mid in want_ids:
                                raw = m["raw"]
                                hdr = f"* {idx} FETCH (UID {m['uid']} RFC822 {{{len(raw)}}}\r\n".encode()
                                conn.sendall(hdr + raw + b")\r\n")
                    conn.sendall(f"{tag} OK FETCH completed\r\n".encode())
                elif cmd == "STORE":
                    m_st = re.match(r"^(\S+)\s+([+-]?FLAGS(?:\.SILENT)?)\s+\(?([^)]*)\)?$", arg, re.I)
                    if m_st:
                        want_ids = [int(x) for x in m_st.group(1).split(",") if x.isdigit()]
                        op_f = m_st.group(2).upper()
                        flags = [f for f in m_st.group(3).split() if f]
                        with LOCK:
                            msgs = STATE["imap"]["folders"].get(selected, [])
                            for idx, m in enumerate(msgs, 1):
                                mid = m["uid"] if is_uid else idx
                                if mid in want_ids:
                                    if op_f.startswith("+"):
                                        m["flags"].update(flags)
                                    elif op_f.startswith("-"):
                                        m["flags"].difference_update(flags)
                                    else:
                                        m["flags"] = set(flags)
                    conn.sendall(f"{tag} OK STORE completed\r\n".encode())
                elif cmd == "COPY":
                    seq_part, _, dest = arg.partition(" ")
                    dest = dest.strip().strip('"')
                    want_ids = [int(x) for x in seq_part.split(",") if x.isdigit()]
                    with LOCK:
                        src_msgs = STATE["imap"]["folders"].get(selected, [])
                        dst_msgs = STATE["imap"]["folders"].setdefault(dest, [])
                        for idx, m in enumerate(src_msgs, 1):
                            mid = m["uid"] if is_uid else idx
                            if mid in want_ids:
                                uid = STATE["imap"]["next_uid"]
                                STATE["imap"]["next_uid"] += 1
                                dst_msgs.append({"uid": uid, "raw": m["raw"], "flags": set(m["flags"]) - {"\\Deleted"}})
                    conn.sendall(f"{tag} OK COPY completed\r\n".encode())
                elif cmd == "EXPUNGE":
                    with LOCK:
                        msgs = STATE["imap"]["folders"].get(selected, [])
                        kept = []
                        for idx, m in enumerate(msgs, 1):
                            if "\\Deleted" in m["flags"]:
                                conn.sendall(f"* {idx} EXPUNGE\r\n".encode())
                            else:
                                kept.append(m)
                        STATE["imap"]["folders"][selected] = kept
                    conn.sendall(f"{tag} OK EXPUNGE completed\r\n".encode())
                else:
                    conn.sendall(f"{tag} OK {cmd} ignored\r\n".encode())
    finally:
        conn.close()


def run_imap_server(port: int):
    srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("0.0.0.0", port))
    srv.listen(32)
    while True:
        c, _ = srv.accept()
        threading.Thread(target=handle_imap_client, args=(c,), daemon=True).start()


def run_statsd_server(port: int):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("0.0.0.0", port))
    while True:
        data, _ = sock.recvfrom(65535)
        text = data.decode("utf-8", errors="replace")
        with LOCK:
            for line in text.splitlines():
                if line.strip():
                    STATE["statsd"]["packets"].append(line.strip())


# ---------------------------------------------------------------------------
# 8. Kaltura API v3 fake (port 9007)
# ---------------------------------------------------------------------------
KALTURA = {"requests": []}
K_ENTRIES = {
    "0_ready": {"name": "Ready clip", "mediaType": "1", "duration": "42", "plays": "3", "status": "2",
                "tags": "lecture, old_id_abc123", "flavors": [
                    {"id": "0_fmp4", "status": "2", "fileExt": "mp4", "size": "2048", "containerFormat": "isom",
                     "width": "640", "height": "480", "bitrate": "800", "isOriginal": "0", "description": ""},
                    {"id": "0_fmov", "status": "2", "fileExt": "mov", "size": "4096", "containerFormat": "qt",
                     "width": "1280", "height": "720", "bitrate": "1600", "isOriginal": "1", "description": ""}]},
    "0_audio": {"name": "Audio clip", "mediaType": "5", "duration": "9", "plays": "0", "status": "2", "tags": "",
                "flavors": [
                    {"id": "0_fmp3", "status": "2", "fileExt": "mp3", "size": "512", "containerFormat": "mp3",
                     "width": "0", "height": "0", "bitrate": "128", "isOriginal": "0", "description": "warnings: x"}]},
    "0_raw": {"name": "Raw upload", "mediaType": "1", "duration": "5", "plays": "0", "status": "4", "tags": "",
              "flavors": [
                    {"id": "0_fraw", "status": "2", "fileExt": "mov", "size": "777", "containerFormat": "qt",
                     "width": "640", "height": "360", "bitrate": "900", "isOriginal": "1", "description": ""}]},
    "0_busy": {"name": "", "mediaType": "1", "duration": "0", "plays": "0", "status": "1", "tags": "",
               "flavors": [
                    {"id": "0_fbusy", "status": "1", "fileExt": "mp4", "size": "0", "containerFormat": "",
                     "width": "0", "height": "0", "bitrate": "0", "isOriginal": "0", "description": ""},
                    {"id": "0_forig", "status": "2", "fileExt": "flv", "size": "300", "containerFormat": "flv",
                     "width": "320", "height": "240", "bitrate": "300", "isOriginal": "1", "description": ""}]},
}

K_ENTRIES["0_pending"] = dict(K_ENTRIES["0_ready"], name="Pending captions")
K_CAPTIONS = {
    "cap_0_ready": {"asset": {"id": "cap_0_ready", "status": "2", "languageCode": "en"},
                    "srt": "1\n00:00:01,000 --> 00:00:02,500\nHello & <welcome>\n"},
    "cap_0_pending": {"asset": {"id": "cap_0_pending", "status": "0", "languageCode": "en"}, "srt": ""},
}


def kxml(inner):
    return f'<?xml version="1.0" encoding="utf-8"?><xml><result>{inner}</result><executionTime>0.01</executionTime></xml>'.encode()


def kfields(d):
    return "".join(f"<{k}>{xml_escape(v)}</{k}>" for k, v in d.items())


class KalturaHandler(JsonHandler):
    def do_GET(self):
        parsed = urlparse(self.path)
        if parsed.path == "/_admin/state":
            with LOCK:
                return self._send_json(200, KALTURA)
        q = {k: v[0] for k, v in parse_qs(parsed.query).items()}
        with LOCK:
            KALTURA["requests"].append({"path": parsed.path, "query": q, "ua": self.headers.get("User-Agent")})
        m = re.match(r"^/p/(\w+)/playManifest/entryId/(\w+)/flavorId/(\w+)", parsed.path)
        if m:
            if m.group(3) == "0_fmp4":
                body = f'<?xml version="1.0"?><manifest><media url="http://fakes12.invalid:9007/play/{m.group(3)}.mp4"/></manifest>'
                return self._send(200, body.encode(), "text/xml")
            return self._send(404, b"not found", "text/plain")
        if re.match(r"^/(dl|download|play)/", parsed.path):
            return self._send(200, b"\x00\x00\x00\x18ftypmp42" + parsed.path.encode(), "video/mp4")
        svc, act = q.get("service"), q.get("action")
        if (svc, act) == ("session", "start"):
            return self._send(200, kxml("KS-" + q.get("partnerId", "")), "text/xml")
        e = K_ENTRIES.get(q.get("entryId", ""))
        if (svc, act) == ("media", "get"):
            if not e:
                return self._send(200, kxml("<error><code>ENTRY_ID_NOT_FOUND</code></error>"), "text/xml")
            info = {k: v for k, v in e.items() if k != "flavors"}
            info["id"] = q["entryId"]
            info["downloadUrl"] = f"http://fakes12.invalid:9007/dl/{q['entryId']}"
            return self._send(200, kxml(kfields(info)), "text/xml")
        if (svc, act) == ("flavorAsset", "getByEntryId"):
            items = "".join(f"<item>{kfields(f)}</item>" for f in (e or {}).get("flavors", []))
            return self._send(200, kxml(items), "text/xml")
        if (svc, act) == ("media", "update") and e:
            return self._send(200, kxml(kfields({"id": q["entryId"], "name": q.get("mediaEntry:name", e["name"])})), "text/xml")
        if svc == "captionAsset":
            cap = K_CAPTIONS.get(q.get("captionAssetId") or ("cap_" + q.get("entryId", "")))
            if act == "add" and q.get("entryId") in ("0_ready", "0_pending"):
                return self._send(200, kxml(kfields({"id": "cap_" + q["entryId"], "status": "0"})), "text/xml")
            if act == "get" and cap:
                return self._send(200, kxml(kfields(cap["asset"])), "text/xml")
            if act == "serve" and cap:
                return self._send(200, kxml(xml_escape(cap["srt"])), "text/xml")
            return self._send(200, kxml("<error><code>INVALID_OBJECT_ID</code></error>"), "text/xml")
        if (svc, act) == ("flavorAsset", "getDownloadUrl"):
            return self._send(200, kxml(f"http://fakes12.invalid:9007/download/{q.get('id')}"), "text/xml")
        self._send(200, kxml("<error><code>SERVICE_FORBIDDEN</code></error>"), "text/xml")

    def do_POST(self):
        parsed = urlparse(self.path)
        self._read_body()
        if parsed.path == "/_admin/reset":
            with LOCK:
                KALTURA["requests"] = []
            return self._send_json(200, {"ok": True})
        self._send_json(404, {"error": "not found"})


def main():
    servers = [
        (9001, SamlHandler),
        (9002, S3Handler),
        (9003, InstFsHandler),
        (9004, SqsHandler),
        (9005, KinesisHandler),
        (9006, ImapAdminHandler),
        (8500, ConsulHandler),
        (9007, KalturaHandler),
    ]
    for port, cls in servers:
        httpd = ThreadingHTTPServer(("0.0.0.0", port), cls)
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
    threading.Thread(target=run_imap_server, args=(9143,), daemon=True).start()
    threading.Thread(target=run_statsd_server, args=(8125,), daemon=True).start()
    print("w29-fakes-12 listening on 9001-9006, 9143, 8500, 8125", flush=True)
    while True:
        time.sleep(3600)


if __name__ == "__main__":
    main()
