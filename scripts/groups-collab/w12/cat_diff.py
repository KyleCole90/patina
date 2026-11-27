#!/usr/bin/env python3
"""Gate 1: group_categories create/update with create_group_count, twin fixtures."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup, slot = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
S = json.load(open(setup))
HDRS = ["content-type", "cache-control", "pragma", "location"]

def send(base, s, method, path, who, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    r = urllib.request.Request(base + path, method=method, headers=h, data=urllib.parse.urlencode(form).encode())
    try:
        x = urllib.request.urlopen(r, timeout=30)
    except urllib.error.HTTPError as e:
        x = e
    return x.status if hasattr(x, "status") else x.code, {k.lower(): v for k, v in x.headers.items()}, x.read().decode()

def psql(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{slot}",
                           "-AtF", "\t", "-c", sql], capture_output=True, text=True, check=True).stdout

def norm(side, s, text):
    t = re.sub(r'"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"', '"TS"', text)
    t = re.sub(r'"id":\s*\d+', '"id":ID', t)
    t = re.sub(r'/group_categories/\d+', '/group_categories/ID', t)
    for k, val in sorted(s.items(), key=lambda kv: -len(str(kv[1]))):
        t = re.sub(rf'(?<!\d){val}(?!\d)', f"<{k}>", t)
    return t.replace(f" {side}", " SIDE")

def state(s, side):
    return psql(f"""select gc.name, g.name, g.max_membership, g.join_level, g.is_public, g.workflow_state,
        g.account_id = c.account_id, g.root_account_id = c.root_account_id, g.uuid is not null, g.default_view
        from groups g join group_categories gc on gc.id = g.group_category_id join courses c on c.id = g.context_id
        where g.context_type = 'Course' and g.context_id = {s['course']} order by gc.name, g.name""").replace(f" {side}", " SIDE")

C = "/api/v1/courses/{course}/group_categories"
CASES = [
    ("POST", C, "student", {"name": "Nope Groups", "self_signup": "enabled", "create_group_count": "3"}),
    ("POST", C, "teacher", {"name": "Project Groups", "self_signup": "enabled", "create_group_count": "3"}),
    ("POST", C, "teacher", {"name": "Categories", "self_signup": "restricted", "create_group_count": "2", "group_limit": "4"}),
    ("POST", C, "teacher", {"name": "People", "split_group_count": "2", "assign_async": "true"}),
    ("POST", C, "teacher", {"name": "Status", "self_signup": "enabled", "create_group_count": "0"}),
    ("POST", C, "teacher", {"name": "Wolves", "create_group_count": "2", "split_groups": "0"}),
    ("PUT", "/api/v1/group_categories/{upd}", "teacher", {"name": "Teams", "self_signup": "enabled", "create_group_count": "2"}),
    ("PUT", "/api/v1/group_categories/{upd2}", "teacher", {"self_signup": "enabled", "create_group_count": "1"}),
    ("PUT", "/api/v1/group_categories/{upd}", "student", {"self_signup": "enabled", "create_group_count": "1"}),
]
ok = 0
for method, path, who, form in CASES:
    out = {}
    for side, base in (("rails", rails), ("rust", rust)):
        s = S[side]
        st, h, b = send(base, s, method, path.format(**s), who, form)
        out[side] = (st, {k: h.get(k) for k in HDRS}, norm(side, s, b))
    same = out["rails"] == out["rust"]
    ok += same
    print(("SAME " if same else "DIFF ") + f"{method} {path} as {who} {form} -> {out['rails'][0]}/{out['rust'][0]}")
    if not same:
        for side in ("rails", "rust"):
            print(f"  {side}: {out[side][1]} {out[side][2][:900]}")
sr, su = state(S["rails"], "rails"), state(S["rust"], "rust")
print("DB state", "SAME" if sr == su else "DIFF")
print(sr if sr == su else "rails:\n" + sr + "\nrust:\n" + su)
print(f"{ok}/{len(CASES)} identical")
sys.exit(0 if ok == len(CASES) and sr == su else 1)
