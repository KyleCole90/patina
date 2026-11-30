#!/usr/bin/env python3
"""POST /api/v1/accounts/:id/courses with a syllabus to each server; compare the
JSON (new ids normalized) and print the new course ids for cc_verify.rb."""
import json, re, sys, urllib.parse, urllib.request, urllib.error
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def post(base):
    data = urllib.parse.urlencode({"course[name]": "CC14 New", "course[syllabus_body]": s["html"], "offer": "true"}).encode()
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": "2026-11-25T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Pseudonym": str(s["admin_p"]), "Content-Type": "application/x-www-form-urlencoded"}
    r = urllib.request.Request(f"{base}/api/v1/accounts/{s['account']}/courses", data=data, headers=h, method="POST")
    try:
        x = urllib.request.urlopen(r, timeout=30); return x.status, json.loads(x.read())
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()[:300]
a, b = post(rails), post(rust)
def norm(j):
    j = dict(j)
    for k in ["id", "uuid", "calendar", "sis_course_id", "integration_id"]:
        j.pop(k, None)
    return j
ok = a[0] == b[0] and norm(a[1]) == norm(b[1])
if not ok:
    print("DIFF", a[0], b[0])
    if isinstance(a[1], dict) and isinstance(b[1], dict):
        for k in sorted(set(a[1]) | set(b[1])):
            if norm(a[1]).get(k) != norm(b[1]).get(k): print(" ", k, a[1].get(k), b[1].get(k))
    else: print(a[1], b[1])
print(json.dumps({"rails_course": a[1].get("id") if isinstance(a[1], dict) else None,
                  "rust_course": b[1].get("id") if isinstance(b[1], dict) else None}))
print(f"{1 if ok else 0}/1 identical")
sys.exit(0 if ok else 1)
