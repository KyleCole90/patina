#!/usr/bin/env python3
"""probe.py SEEDJSON BASE METHOD PATH [who] [body-json|form:a=1&b=2] [accept] : one request, prints status, headers, body."""
import json, sys, urllib.request, urllib.error
s = json.load(open(sys.argv[1])); base = sys.argv[2]; m = sys.argv[3]; path = sys.argv[4].format(**s)
who = sys.argv[5] if len(sys.argv) > 5 and sys.argv[5] != "-" else None
body = sys.argv[6] if len(sys.argv) > 6 and sys.argv[6] != "-" else None
accept = sys.argv[7] if len(sys.argv) > 7 else "application/json"
h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z",
     "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Domain-Root-Account": str(s["root"]), "Accept": accept}
if who: h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
data = None
if body is not None:
    if body.startswith("form:"):
        data = body[5:].format(**s).encode(); h["Content-Type"] = "application/x-www-form-urlencoded"
    else:
        data = body.encode(); h["Content-Type"] = "application/json"
class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
try:
    r = urllib.request.build_opener(NR).open(urllib.request.Request(base + path, data=data, headers=h, method=m), timeout=120)
except urllib.error.HTTPError as e:
    r = e
b = r.read().decode("utf-8", "replace")
print(r.status, r.headers.get("content-type"), r.headers.get("location") or "")
print("LINK", r.headers.get("link"))
print(b[:int(__import__("os").environ.get("N", "600"))])
