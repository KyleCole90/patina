#!/usr/bin/env python3
"""Gate 1 for GET /api/v1/users/self/activity_stream with a discussion
checkpoint submission (rendered with its parent assignment) and a plain
graded submission, for the student. Same DB for both servers; compares
status and JSON. Usage: http_diff.py SLOT"""
import json, os, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, setup
HERE = os.path.dirname(os.path.abspath(__file__))

def get(base, path, pseudo):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(pseudo)}
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for path in ("/api/v1/users/self/activity_stream", f"/api/v1/courses/{s['course']}/activity_stream"):
    a, b = get(RAILS, path, s["student"]), get(RUST, path, s["student"])
    ja, jb = json.loads(a[1]), json.loads(b[1])
    good = a[0] == b[0] and ja == jb and b[2]
    total += 1; ok += good
    first = ja[0] if isinstance(ja, list) and ja else {}
    print(("same " if good else "DIFF ") + f"{path} status={a[0]} items={len(ja) if isinstance(ja, list) else '-'} first assignment_id={first.get('assignment_id')} (parent {s['parent']}) served={'rust' if b[2] else 'fallback'}")
    if not good and isinstance(ja, list) and isinstance(jb, list):
        for x, y in zip(ja, jb):
            for k in sorted(set(x) | set(y)):
                if x.get(k) != y.get(k):
                    print(f"  {x.get('type')} {k}: rails={json.dumps(x.get(k))[:300]} rust={json.dumps(y.get(k))[:300]}")
print(f"{ok}/{total} identical")
sys.exit(ok != total)
