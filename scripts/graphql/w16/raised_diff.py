#!/usr/bin/env python3
"""graphql-a gate 1: GetProgressOverview served by Rust on both servers,
normally and with a forced DB error (`Fallback::raised`: Rust answers
Rails' 500 itself instead of proxying). Also logged out and unauthorized.
Args: rails_url rust_url setup.json doc.graphql forced(0|1)"""
import json, sys
sys.path.insert(0, __import__("os").path.dirname(__file__) + "/../..")
sys.path.insert(0, __import__("os").path.dirname(__file__) + "/../../graphql-reads")
import urllib.request, urllib.error
from gqldiff import paths
from served import rust_served

rails, rust, setup, docf, forced = sys.argv[1:6]
S = json.load(open(setup))
doc = open(docf).read()
ids = [str(i) for i in S["course_ids"]]


def post(base, pid, v):
    body = json.dumps({"operationName": "GetProgressOverview", "query": doc, "variables": v}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(f"{base}/api/graphql", data=body, method="POST", headers=h)
    try:
        r = urllib.request.urlopen(req, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    raw = r.read().decode()
    try:
        b = json.loads(raw)
    except ValueError:
        b = raw[:200]
    if isinstance(b, dict) and "error_report_id" in b:
        b["error_report_id"] = "<masked>"  # rule 5: ids differ
    return r.status, b, r.headers


cases = [
    ("student", S["student_pid"], {"courseIds": ids}),
    ("teacher", S["teacher_pid"], {"courseIds": ids}),
    ("outsider (unauthorized)", S["outsider_pid"], {"courseIds": ids}),
    ("logged out", None, {"courseIds": ids}),
]
ok = bad = 0
for label, pid, v in cases:
    rs, rb, _ = post(rails.rstrip("/"), pid, v)
    us, ub, uh = post(rust.rstrip("/"), pid, v)
    by = rust_served(uh)
    if rs != us or rb != ub:
        bad += 1
        print(f"DIFF {label}: status rails={rs} rust={us} served_by_rust={by}")
        for line in paths(rb, ub)[:20]:
            print("  ", line)
    else:
        ok += 1
        print(f"OK   {label} ({rs}) served_by_rust={by} {json.dumps(rb)[:140]}")
print(f"SUMMARY forced={forced}: {ok}/{ok + bad} identical")
sys.exit(1 if bad else 0)
