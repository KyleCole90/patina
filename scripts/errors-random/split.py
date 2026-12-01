#!/usr/bin/env python3
"""Gate 1: group category create/update with split_group_count (assign_unassigned_members).
Sides a and a2 go to Rails, b to Rust. Bodies are compared with ids normalized."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def fetch(base, method, path, pid, form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Pseudonym": str(pid),
         "Content-Type": "application/x-www-form-urlencoded"}
    data = urllib.parse.urlencode(form).encode()
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method))
    except urllib.error.HTTPError as e: r = e
    return r.status, r.read().decode()
def norm(body, d):
    try: j = json.loads(body)
    except Exception: return body
    if isinstance(j, dict):
        for k in ("id", "context_id", "course_id", "group_category_id", "created_at"):
            if k in j: j[k] = k.upper()
        if "progress" in j and j["progress"]: j["progress"] = "P"
    return json.dumps(j, sort_keys=True)
cases = [
    ("create split 3", "POST", lambda d: f"/api/v1/courses/{d['course']}/group_categories", "tp", {"name": "Proj", "split_group_count": "3"}),
    ("update split 2", "PUT", lambda d: f"/api/v1/group_categories/{d['cat']}", "tp", {"name": "Existing", "split_group_count": "2"}),
    ("update capped 2", "PUT", lambda d: f"/api/v1/group_categories/{d['cap']}", "tp", {"name": "Capped", "split_group_count": "2"}),
    ("student refused", "POST", lambda d: f"/api/v1/courses/{d['course']}/group_categories", "sp", {"name": "Nope", "split_group_count": "3"}),
]
n = ok = 0
for label, m, path, who, form in cases:
    res = {}
    for side, base in (("a", rails), ("a2", rails), ("b", rust)):
        d = s["sides"][side]
        st, body = fetch(base, m, path(d), d[who], form)
        res[side] = (st, norm(body, d))
    for x in ("a2", "b"):
        n += 1
        same = res["a"] == res[x]; ok += same
        print("SAME" if same else "DIFF", label, "a vs", x, res["a"][0], res[x][0], "" if same else f"\n  {res['a'][1][:600]}\n  {res[x][1][:600]}")
print(f"{ok}/{n} identical")
for side in ("a", "a2", "b"): print("IDS", side, s["sides"][side]["course"])
