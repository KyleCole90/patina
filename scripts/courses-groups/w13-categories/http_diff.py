#!/usr/bin/env python3
"""Gate 1 for group category create (POST /api/v1/courses/:id/group_categories)
and update (PUT /api/v1/group_categories/:id) with split_group_count, which
runs assign_unassigned_members: in a course with no students and with only
a concluded one (deterministic, served by Rust), and with an active student
(Rails shuffles them, so it stays on Rails). Twin courses; compares status,
the JSON (ids normalized) and the groups and memberships each side wrote.
Usage: http_diff.py SLOT"""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from pagediff import RAILS, RUST, RC, setup, opener
HERE = os.path.dirname(os.path.abspath(__file__))

def call(base, method, path, who, form):
    data = urllib.parse.urlencode(form).encode()
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(who), "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

def rows(course):
    code = f"""c = Course.find({course})
puts JSON.generate(c.group_categories.order(:id).map {{ |gc| [gc.name, gc.deleted_at.nil?, gc.groups.order(:id).map {{ |g| [g.name, g.workflow_state, g.group_memberships.count] }}] }})"""
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

def norm(body, ids):
    for k, v in sorted(ids.items(), key=lambda kv: -len(str(kv[1]))):
        body = re.sub(rf"(?<!\d){v}(?!\d)", f"<{k}>", body)
    body = re.sub(r'"id":\s*"?\d+"?', '"id":<id>', body)
    body = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "<time>", body)
    return body

ok = total = 0
for kind, served in (("empty", True), ("concluded", True), ("student", False)):
    for op in ("create", "update"):
        s = setup(f"{HERE}/setup.rb", kind)
        res = {}
        for side, base in (("rails", RAILS), ("rust", RUST)):
            ids = s[side]
            if op == "create":
                r = call(base, "POST", f"/api/v1/courses/{ids['course']}/group_categories", ids["teacher"], {"name": "Project Teams", "split_group_count": "3"})
            else:
                r = call(base, "PUT", f"/api/v1/group_categories/{ids['category']}", ids["teacher"], {"name": "Existing", "split_group_count": "2"})
            res[side] = (r[0], norm(r[1], ids), rows(ids["course"]), r[2])
        a, b = res["rails"], res["rust"]
        good = a[:3] == b[:3] and b[3] == served
        total += 1
        ok += good
        print(("same " if good else "DIFF ") + f"{kind} {op} ({'rust' if b[3] else 'fallback'}) rows={json.dumps(b[2])[:200]}")
        if not good:
            print("  rails", a[0], a[1][:400], a[2], "\n  rust ", b[0], b[1][:400], b[2])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
