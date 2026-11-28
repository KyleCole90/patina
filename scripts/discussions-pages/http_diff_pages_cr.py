#!/usr/bin/env python3
"""Gate 1 for `wiki_page assignment_json`: pages API in a conditional-release
course, Rails vs Rust, comparing status, headers and JSON body.
Usage: http_diff_pages_cr.py RAILS_URL RUST_URL SETUP_JSON|-"""
import json, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]


def req(base, path, token):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1"}
    if token:
        h["Authorization"] = "Bearer " + s[token]
    try:
        resp = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        resp = e
    body = resp.read()
    return resp.status, {k: resp.headers.get(k) for k in HEADERS}, json.loads(body) if body else None


c = s["course_id"]
cases = []
for who in ("teacher", "student", "other", "observer", "outsider", None):
    cases.append((who, f"/api/v1/courses/{c}/pages"))
    cases.append((who, f"/api/v1/courses/{c}/pages?include[]=body"))
    for k in ("plain", "all", "ovr", "one", "two"):
        cases.append((who, f"/api/v1/courses/{c}/pages/{s[k]}"))
    cases.append((who, f"/api/v1/courses/{c}/pages/{s['all_id']}"))
same = diffs = 0
for who, path in cases:
    a, b = req(rails, path, who), req(rust, path, who)
    if a == b:
        same += 1
    else:
        diffs += 1
        print(f"DIFF {who} {path}:\n  rails={str(a)[:600]}\n  rust ={str(b)[:600]}")
print(f"\nHTTP parity: {same} of {same + diffs} identical")
sys.exit(1 if diffs else 0)
