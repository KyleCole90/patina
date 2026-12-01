#!/usr/bin/env python3
"""Gate 1 for courses#destroy event=conclude when the course and root
account have no grading scheme: `set_concluded_assignments_grading_standard`.
Twin courses; compares status, JSON, the course state and each assignment's
grading_standard_id (0, nil or its own scheme) and whether it was touched.
The student is refused first. Usage: http_diff.py SLOT"""
import json, os, re, subprocess, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, RC, setup
HERE = os.path.dirname(os.path.abspath(__file__))

def delete(base, path, pseudo):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(pseudo)}
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, headers=h, method="DELETE"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

def state(d):
    code = f'''c = Course.find({d["course"]})
puts JSON.generate([c.workflow_state, c.grading_standard_id, Assignment.where(id: {d["assignments"]}).order(:id).map {{ |a| [a.grading_standard_id.nil? ? nil : (a.grading_standard_id == 0 ? 0 : "own"), a.updated_at.year > 2001] }}])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return out.strip().splitlines()[-1]

s = setup(f"{HERE}/setup.rb")
ok = total = 0
for who in ("student", "teacher"):
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        d = s[side]
        st, txt, served = delete(base, f"/api/v1/courses/{d['course']}?event=conclude", d[who])
        res[side] = (st, txt, state(d), served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3]
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{who} status={a[0]} state={a[2]}")
    if not good:
        print("  rails", a); print("  rust ", b)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
