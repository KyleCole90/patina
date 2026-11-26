#!/usr/bin/env python3
"""Parity diff for GET /api/v1/courses/:id/module_item_sequence with conditional_release enabled."""

import json
import sys
import urllib.error
import urllib.request

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))


def send(base, path, pid):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json"}
    if pid is not None:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = urllib.request.urlopen(req)
        return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()


c = s["course"]
queries = [
    f"asset_type=Assignment&asset_id={s['asg2']}",      # empty tag_indices
    f"asset_type=Assignment&asset_id={s['asg1']}",      # non-rule assignment
    f"asset_type=Page&asset_id={s['page_url']}",        # wiki page
    f"asset_type=Quiz&asset_id={s['quiz1']}",           # quiz
    f"asset_type=ModuleItem&asset_id={s['t1']}",        # content tag (no rule)
    f"asset_type=Assignment&asset_id={s['asg_rule']}",  # active rule (fallback)
]
users = [("teacher", s["teacher_pid"]), ("student", s["student_pid"]), ("outsider", s["outsider_pid"])]

same = diffs = 0
for q in queries:
    path = f"/api/v1/courses/{c}/module_item_sequence?{q}"
    for who, pid in users:
        a, b = send(rails, path, pid), send(rust, path, pid)
        try:
            ja, jb = json.loads(a[2]), json.loads(b[2])
        except ValueError:
            ja, jb = a[2], b[2]
        if a[0] == b[0] and a[1] == b[1] and ja == jb:
            same += 1
        else:
            diffs += 1
            print(f"DIFF {who} {q}\n  rails {a[0]} {str(ja)[:500]}\n  rust  {b[0]} {str(jb)[:500]}")

print(f"item_sequence_cyoe: {same}/{same + diffs} identical")
sys.exit(1 if diffs else 0)
