#!/usr/bin/env python3
"""Parity for master_course_status on assignment_groups#index and assignments_api#index.
Usage: http_diff_blueprint.py RAILS_URL RUST_URL FIXTURES_JSON"""
import json, sys, urllib.error, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

def send(base, path, pseudonym):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if pseudonym:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
        return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()

paths = []
for c in ("master", "child", "plain"):
    cid = fx[c]
    paths += [
        f"/api/v1/courses/{cid}/assignment_groups?include[]=assignments&per_page=50",
        f"/api/v1/courses/{cid}/assignment_groups?include[]=assignments&include[]=discussion_topic&override_assignment_dates=false",
        f"/api/v1/courses/{cid}/assignment_groups",
        f"/api/v1/courses/{cid}/assignments?per_page=50",
        f"/api/v1/courses/{cid}/assignments?include[]=discussion_topic",
    ]
n = ok = 0
for p in paths:
    for who in ("teacher", "student", "ta", None):
        n += 1
        a, b = send(rails, p, fx.get(who)), send(rust, p, fx.get(who))
        if a == b:
            ok += 1
        else:
            print(f"DIFF {who} {p}\n  rails {a[0]} {a[2][:600]!r}\n  rust  {b[0]} {b[2][:600]!r}")
print(f"{ok} of {n} identical")
