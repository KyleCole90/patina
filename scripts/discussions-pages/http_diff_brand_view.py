#!/usr/bin/env python3
"""Gate 1 for `discussion_topic#view` under a brand config with mobile
overrides: token requests get the override tags, Rails vs Rust.
Usage: http_diff_brand_view.py RAILS_URL RUST_URL SETUP_JSON|-"""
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


c, t = s["course_id"], s["topic_id"]
cases = [(w, f"/api/v1/courses/{c}/discussion_topics/{t}/view{q}") for w in ("teacher", "student") for q in ("", "?include_new_entries=1")]
same = diffs = 0
for who, path in cases:
    a, b = req(rails, path, who), req(rust, path, who)
    if a == b:
        same += 1
        print("SAME", who, path, a[0], str(a[2])[:160] if who == "teacher" else "")
    else:
        diffs += 1
        print(f"DIFF {who} {path}:\n  rails={str(a)[:900]}\n  rust ={str(b)[:900]}")
print(f"\nHTTP parity: {same} of {same + diffs} identical")
sys.exit(1 if diffs else 0)
