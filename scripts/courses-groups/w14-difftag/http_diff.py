#!/usr/bin/env python3
"""Gate 1 for adding members to a differentiation tag with an active
assignment override (`SubmissionLifecycleManager.recompute_users_for_course`
for the added users). Twin courses; compares status, body, the tag's
memberships and each student's submission on the override assignment
(present, state, cached due date is the override's). The anonymous assignment's tag stays on
Rails; a student is refused. Usage: http_diff.py SLOT"""
import json, os, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, RC, setup
HERE = os.path.dirname(os.path.abspath(__file__))

def post(base, path, pseudo, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(pseudo), "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, data=urllib.parse.urlencode(body).encode(), headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

def state(d, group):
    code = f'''m = GroupMembership.where(group_id: {group}).order(:user_id).pluck(:user_id, :workflow_state)
s = {d["students"]}.map {{ |u| x = Submission.find_by(user_id: u, assignment_id: {d["assignment"]}); o = AssignmentOverride.find_by(assignment_id: {d["assignment"]}, set_type: "Group"); x && [x.workflow_state, x.cached_due_date.nil? ? nil : (x.cached_due_date == o.due_at ? "override" : "other")] }}
puts JSON.generate([m.map {{ |u, w| [{d["students"]}.index(u), w] }}, s])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return out.strip().splitlines()[-1]

s = setup(f"{HERE}/setup.rb")
CASES = [
    ("student refused", "student", "group", lambda d: [d["students"][0]], True),
    ("add two (one already in)", "teacher", "group", lambda d: d["students"][1:] + [d["students"][0]], True),
    ("anonymous assignment tag", "teacher", "anon_group", lambda d: d["students"][:1], False),
]
ok = total = 0
for name, who, gkey, members, expect_rust in CASES:
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        d = s[side]
        body = [("members[]", str(m)) for m in members(d)]
        st, txt, served = post(base, f"/api/v1/groups/{d[gkey]}/memberships", d[who], body)
        for n, u in enumerate(d["students"]):
            txt = re.sub(rf"(?<!\d){u}(?!\d)", f"<s{n}>", txt)
        res[side] = (st, txt, state(d, d[gkey]), served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3] == expect_rust
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{name} status={a[0]} served={'rust' if b[3] else 'fallback'} state={a[2]}")
    if not good:
        print("  rails", a); print("  rust ", b)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
