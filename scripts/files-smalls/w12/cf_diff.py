#!/usr/bin/env python3
"""Gate 1: create_file preflights (other user, limited access)."""
import json, re, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def post(base, path, who, body):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded",
         "X-Canvas-Test-Pseudonym": str(s[f"{who}_p"])}
    r = urllib.request.Request(base + path, data=urllib.parse.urlencode(body).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(r, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def norm(t):
    t = re.sub(r"/0000/\d+/", "/0000/<id>/", t.replace("/./", "/"))
    t = re.sub(r'"(Policy|Signature|key|success_url)":"[^"]*"', r'"\1":"<x>"', t)
    t = re.sub(r"(attachment_id|uuid|id)=[A-Za-z0-9%]+", r"\1=<x>", t)
    return t
cases = [
    ("admin for other user", f"/api/v1/users/{s['student']}/files", "admin"),
    ("student for other user refused", f"/api/v1/users/{s['teacher']}/files", "student"),
    ("student own", "/api/v1/users/self/files", "student"),
    ("student open course", f"/api/v1/courses/{s['open']}/files", "student"),
    ("student limited course refused", f"/api/v1/courses/{s['lim']}/files", "student"),
    ("teacher limited course", f"/api/v1/courses/{s['lim']}/files", "teacher"),
]
same = 0
for label, path, who in cases:
    body = {"name": "a.txt", "size": "4"}
    a, b = post(rails, path, who, body), post(rust, path, who, body)
    ok = a[0] == b[0] and norm(a[1]) == norm(b[1])
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[1][:150]}" + ("" if ok else f"\n  rust {b[0]} {norm(b[1])[:500]}\n  rails {norm(a[1])[:500]}"))
print(f"{same}/{len(cases)} identical")
