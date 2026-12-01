#!/usr/bin/env python3
"""Gate 1 for course_json include[]=tabs: GET /api/v1/courses and
/api/v1/courses/:id with tabs, for a teacher and a student, in a plain
course and one with a hidden tab. Same DB for both servers; compares
status and JSON. Usage: http_diff.py SLOT"""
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
for who in ("teacher", "student"):
    for path in ("/api/v1/courses?include[]=tabs&per_page=100", f"/api/v1/courses/{s['c1']}?include[]=tabs", f"/api/v1/courses/{s['c2']}?include[]=tabs"):
        a, b = get(RAILS, path, s[who]), get(RUST, path, s[who])
        good = a[0] == b[0] and json.loads(a[1]) == json.loads(b[1]) and b[2]
        total += 1
        ok += good
        print(("same " if good else "DIFF ") + f"{who} {path} ({'rust' if b[2] else 'fallback'})")
        if not good:
            print("  rails", a[0], a[1][:500], "\n  rust ", b[0], b[1][:500])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
