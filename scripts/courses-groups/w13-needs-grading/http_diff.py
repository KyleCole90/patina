#!/usr/bin/env python3
"""Gate 1 for GET /api/v1/courses?include[]=needs_grading_count: a teacher
and a TA (participating instructors), a designer and a student (no count),
with submissions needing grading and a graded one; and a deleted course\nfetched with an access token (404). Same DB for both
servers; compares status and JSON. Usage: http_diff.py SLOT"""
import json, os, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import RAILS, RUST, setup, opener
HERE = os.path.dirname(os.path.abspath(__file__))

def get(base, path, who):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(who)}
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for who in ("teacher", "ta", "designer", "student"):
    for path in ("/api/v1/courses?include[]=needs_grading_count", "/api/v1/courses.json?enrollment_type=teacher&include[]=needs_grading_count"):
        a, b = get(RAILS, path, s[who]), get(RUST, path, s[who])
        good = a[0] == b[0] and json.loads(a[1]) == json.loads(b[1]) and b[2]
        total += 1
        ok += good
        counts = [c.get("needs_grading_count") for c in json.loads(a[1])] if a[0] == 200 else a[0]
        print(("same " if good else "DIFF ") + f"{who} {path[13:60]} ({'rust' if b[2] else 'fallback'}) rails counts={counts}")
        if not good:
            print("  rails", a[1][:600], "\n  rust ", b[1][:600])
# a deleted course with an access token: courses#show scopes `not_deleted`
for path in (f"/api/v1/accounts/{s['root']}/courses/{s['gone']}.json", f"/api/v1/courses/{s['gone']}"):
    res = []
    for base in (RAILS, RUST):
        h = {"Host": "www.example.com", "Accept": "application/json", "Authorization": f"Bearer {s['token']}"}
        try:
            r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
        except urllib.error.HTTPError as e:
            r = e
        res.append((r.status, r.read().decode(), rust_served(r.headers)))
    a, b = res
    good = a[0] == b[0] and json.loads(a[1]) == json.loads(b[1]) and b[2]
    total += 1
    ok += good
    print(("same " if good else "DIFF ") + f"deleted with token {path} ({'rust' if b[2] else 'fallback'}) {a[0]}")
    if not good:
        print("  rails", a[0], a[1][:300], "\n  rust ", b[0], b[1][:300])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
