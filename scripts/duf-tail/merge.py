#!/usr/bin/env python3
"""Gate 1: PUT /api/v1/users/:id/merge_into/:destination with enrollments (one common course)."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
VERBOSE = len(sys.argv) > 3
s = json.load(sys.stdin)
def put(base, side, path):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": "2026-11-23T13:00:00Z", "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Pseudonym": str(d["admin_p"]), "Content-Type": "application/x-www-form-urlencoded"}
    r = urllib.request.Request(base + path.format(**d), data=b"", headers=h, method="PUT")
    try: resp = urllib.request.urlopen(r, timeout=120)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, b):
    d = s["sides"][side]
    for k in ("s1", "s2", "common"):
        b = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), b)
    b = re.sub(r'(Student \d|admin|common) [ab]', r'\1', b)
    b = re.sub(r'"sortable_name":"[ab], ', '"sortable_name":"', b)
    b = re.sub(r'student(\d)[ab]', r'student\1', b)
    return b
cases = [("merge student 1 into student 2", "/api/v1/users/{s1}/merge_into/{s2}")]
ok = 0
for name, path in cases:
    a, b = put(rails, "a", path), put(rust, "b", path)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if VERBOSE or not same: print("   A", norm("a", a[1])[:1500], "\n   B", norm("b", b[1])[:1500])
print(f"{ok}/{len(cases)} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["s1"], d["s2"])
