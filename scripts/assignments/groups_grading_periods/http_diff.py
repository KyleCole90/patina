#!/usr/bin/env python3
"""Parity for assignment_groups grading_period_id filters and group update closed-period checks.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON"""
import json, sys, urllib.error, urllib.parse, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

def send(base, method, path, who, body=None):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    data = None
    if body is not None:
        data = urllib.parse.urlencode(body).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

c = fx["course"]
idx = f"/api/v1/courses/{c}/assignment_groups?include[]=assignments&grading_period_id="
show = lambda g, gp: f"/api/v1/courses/{c}/assignment_groups/{fx[g]}?include[]=assignments&grading_period_id={gp}"
cases = []
for who in ("teacher", "student"):
    for gp in (str(fx["closed"]), str(fx["open"]), "0", "999999", "abc"):
        cases.append((f"index {who} gp={gp}", "GET", idx + gp, who, None))
cases += [
    ("show teacher open", "GET", show("g_open", fx["open"]), "teacher", None),
    ("show student closed", "GET", show("g_closed", fx["closed"]), "student", None),
    ("update weight, closed period, teacher", "PUT", f"/api/v1/courses/{c}/assignment_groups/{fx['g_closed']}", "teacher", {"group_weight": "50"}),
    ("update rules, closed period, teacher", "PUT", f"/api/v1/courses/{c}/assignment_groups/{fx['g_closed']}", "teacher", {"rules[drop_lowest]": "1"}),
    ("update name only, closed period, teacher", "PUT", f"/api/v1/courses/{c}/assignment_groups/{fx['g_closed']}", "teacher", {"name": "Renamed"}),
    ("update weight, open group, teacher", "PUT", f"/api/v1/courses/{c}/assignment_groups/{fx['g_open']}", "teacher", {"group_weight": "25"}),
    ("update weight, student refused", "PUT", f"/api/v1/courses/{c}/assignment_groups/{fx['g_open']}", "student", {"group_weight": "25"}),
]
ok = 0
for name, method, path, who, body in cases:
    a, b = send(rails, method, path, who, body), send(rust, method, path, who, body)
    try:
        same = a[0] == b[0] and json.loads(a[1]) == json.loads(b[1])
    except ValueError:
        same = a == b
    if same:
        ok += 1
        print(f"ok   {name} ({a[0]})")
    else:
        print(f"DIFF {name}\n  rails {a[0]} {a[1][:500]}\n  rust  {b[0]} {b[1][:500]}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
