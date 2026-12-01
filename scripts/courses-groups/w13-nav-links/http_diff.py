#!/usr/bin/env python3
"""Gate 1 for GET /api/v1/courses/:id/tabs?include[]=external with nav
menu links: a course link placed by tab_configuration, a relative one
(absolute full_url), a hidden one, and an account course_nav link, for a
teacher and a student. Same DB for both servers; compares status and JSON.
Usage: http_diff.py SLOT"""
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
for c in ("c1", "c2", "c3"):
    for who in ("teacher", "student"):
        for q in ("?include[]=external", ""):
            path = f"/api/v1/courses/{s[c]}/tabs{q}"
            a, b = get(RAILS, path, s[who]), get(RUST, path, s[who])
            good = a[0] == b[0] and json.loads(a[1]) == json.loads(b[1]) and b[2]
            total += 1
            ok += good
            print(("same " if good else "DIFF ") + f"{c} {who} {q} ({'rust' if b[2] else 'fallback'})")
            if not good:
                print("  rails", a[0], a[1][:900], "\n  rust ", b[0], b[1][:900])
# the shell falls back while any nav menu links exist: leave none behind
import subprocess
from pagediff import RC
subprocess.run(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", "NavMenuLink.delete_all"], check=True, stderr=subprocess.DEVNULL)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
