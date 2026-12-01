#!/usr/bin/env python3
"""Gate 1 for course_json with viewer course nicknames and enrollment term
date overrides: GET /api/v1/courses (with include[]=term) and
/api/v1/courses/:id?include[]=term for a teacher and a student, plus a
teacher also enrolled as a student. Same DB for both servers; compares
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

ok = total = 0
for mode in ("plain", "mixed"):
    s = setup(f"{HERE}/setup.rb", mode)
    for who in ("teacher", "student"):
        for path in ("/api/v1/courses?include[]=term&per_page=100", "/api/v1/courses?per_page=100",
                     f"/api/v1/courses/{s['c1']}?include[]=term", f"/api/v1/courses/{s['c2']}"):
            a, b = get(RAILS, path, s[who]), get(RUST, path, s[who])
            good = a[0] == b[0] and json.loads(a[1]) == json.loads(b[1]) and b[2]
            total += 1
            ok += good
            print(("same " if good else "DIFF ") + f"{mode} {who} {path} ({'rust' if b[2] else 'fallback'})")
            if not good:
                print("  rails", a[0], a[1][:700], "\n  rust ", b[0], b[1][:700])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
