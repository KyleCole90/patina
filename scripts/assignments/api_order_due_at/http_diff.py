#!/usr/bin/env python3
"""Parity for the assignments API ordered by due_at (ids and order only, plus full bodies).
Usage: http_diff.py RAILS RUST FIXTURES_JSON"""
import json, sys, urllib.error, urllib.request
rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
def get(base, path, who):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(fx[who])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, json.loads(r.read().decode())
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
c = fx["course"]
cases = [(f"{who} {q}", who, f"/api/v1/courses/{c}/assignments?{q}") for who in ("teacher", "student", "late_joiner")
         for q in ("order_by=due_at", "order_by=due_at&per_page=3", "order_by=due_at&include[]=submission")]
ok = 0
for name, who, path in cases:
    a, b = get(rails, path, who), get(rust, path, who)
    if a == b:
        ok += 1
        print(f"ok   {name} ({a[0]}) {[x.get('name') for x in a[1]] if isinstance(a[1], list) else ''}")
    else:
        ta = [x.get("name") for x in a[1]] if isinstance(a[1], list) else a[1]
        tb = [x.get("name") for x in b[1]] if isinstance(b[1], list) else b[1]
        print(f"DIFF {name} {a[0]}/{b[0]}\n  rails {ta}\n  rust  {tb}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
