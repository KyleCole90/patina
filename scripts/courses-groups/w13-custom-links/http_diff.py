#!/usr/bin/env python3
"""Gate 1 for the courses users API with include[]=custom_links and an
admin analytics tool: teacher, TA and student viewers, with the course's
analytics_2 flag on and off, plus a concluded student. Same DB for both
servers; diffs status and the JSON body. Usage: http_diff.py SLOT"""
import json, os, sys
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import RAILS, RUST, setup, opener
import urllib.error, urllib.request
HERE = os.path.dirname(os.path.abspath(__file__))

def get(base, path, who):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(who)}
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    body = r.read().decode()
    try:
        body = json.loads(body.removeprefix("while(1);"))
    except ValueError:
        pass
    return r.status, body, served

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for key in ("on", "off"):
    c = s[key]
    for who in ("teacher", "ta", "student"):
        for q in ("include[]=custom_links", "include[]=custom_links&include[]=enrollments&enrollment_state[]=completed&enrollment_state[]=active"):
            path = f"/api/v1/courses/{c['course']}/users?{q}"
            a, b = get(RAILS, path, c[who]), get(RUST, path, c[who])
            total += 1
            same = a[0] == b[0] and a[1] == b[1] and b[2]
            ok += same
            links = [u.get("custom_links") for u in a[1]] if isinstance(a[1], list) else a[1]
            print(("same " if same else "DIFF ") + f"{key} {who} {q[:40]} ({'rust' if b[2] else 'fallback'}) links={json.dumps(links)[:160]}")
            if not same:
                print("  rails", json.dumps(a[1])[:600], "\n  rust ", json.dumps(b[1])[:600])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
