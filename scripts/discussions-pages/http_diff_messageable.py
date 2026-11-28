#!/usr/bin/env python3
"""Gate 1 for a topic's messageable_users (DiscussionTopicUsersController#search),
Rails vs Rust, comparing status, Link header and JSON body.
Usage: http_diff_messageable.py RAILS_URL RUST_URL SETUP_JSON|-"""
import json, re, sys, urllib.request, urllib.error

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
base = f"/api/v1/courses/{c}/discussion_topics/{t}/messageable_users"
cases = [(w, base + q) for w in ("teacher", "student") for q in ("?search=", "?search=&per_page=1", "?per_page=2", "?search=john", "?search=donald", "?search=smi%20an")]
same = diffs = 0
for who, path in cases:
    a, b = req(rails, path, who), req(rust, path, who)
    # `MessageableUser.where(id:)` has no ORDER BY, so Rails returns heap order: compare
    # full lists as sets, and a page by its size and Link rels (its bookmark names a row)
    if "per_page" in path:
        a = (a[0], sorted(re.findall(r'rel="(\w+)"', a[1]["link"] or "")), len(a[2] or []))
        b = (b[0], sorted(re.findall(r'rel="(\w+)"', b[1]["link"] or "")), len(b[2] or []))
    else:
        a = (a[0], a[1], sorted(a[2] or [], key=lambda u: u["id"]))
        b = (b[0], b[1], sorted(b[2] or [], key=lambda u: u["id"]))
    if a == b:
        same += 1
        print("SAME", who, path, a[0])
    else:
        diffs += 1
        print(f"DIFF {who} {path}:\n  rails={str(a)[:900]}\n  rust ={str(b)[:900]}")
print(f"\nHTTP parity: {same} of {same + diffs} identical")
sys.exit(1 if diffs else 0)
