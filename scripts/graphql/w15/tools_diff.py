#!/usr/bin/env python3
"""Gate 1 parity for GetExternalToolsQuery with tools (wave 15, twin fixtures)."""
import base64
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
import json
import re
import sys
import urllib.error
import urllib.request

RAILS_URL = sys.argv[1].rstrip("/")
RUST_URL = sys.argv[2].rstrip("/")
SETUP = json.load(open(sys.argv[3]))
DOC = open(__file__.replace("tools_diff.py", "tools_doc.graphql")).read()


def post(base, pid, variables):
    body = json.dumps({"operationName": "GetExternalToolsQuery", "query": DOC, "variables": variables}).encode()
    req = urllib.request.Request(f"{base}/api/graphql", data=body, method="POST", headers={
        "Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(pid)})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, json.loads(r.read().decode()), rust_served(r.headers)
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode()), False


def norm(x):
    if isinstance(x, dict):
        return {k: ("<id>" if k == "_id" else norm(v)) for k, v in x.items()}
    if isinstance(x, list):
        return [norm(v) for v in x]
    return x


cases = [
    ("teacher:tools", "teacher_pid", "course_id"),
    ("student:tools", "student_pid", "course_id"),
    ("outsider:no_course", "outsider_pid", "course_id"),
    ("teacher:empty_course", "teacher_pid", "empty_id"),
]
ok = bad = 0
for label, who, cid in cases:
    r, u = SETUP["rails"], SETUP["rust"]
    rs, rb, _ = post(RAILS_URL, r[who], {"courseId": str(r[cid])})
    us, ub, served = post(RUST_URL, u[who], {"courseId": str(u[cid])})
    if rs != us or norm(rb) != norm(ub):
        bad += 1
        print(f"DIFF {label}: rails={rs} rust={us}\n  RAILS: {json.dumps(norm(rb))}\n  RUST : {json.dumps(norm(ub))}")
    else:
        ok += 1
        print(f"OK   {label} ({rs}, {'rust' if served else 'proxied'}) {json.dumps(norm(rb))[:300]}")
print(f"SUMMARY: {ok}/{ok + bad} identical ({bad} diffs)")
sys.exit(1 if bad else 0)
