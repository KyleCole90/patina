#!/usr/bin/env python3
"""Gate 1: POST /courses/:id/groups with invitees (JSON), twin fixtures."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup, slot = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
S = json.load(open(setup))
HDRS = ["content-type", "cache-control", "pragma", "location"]

def send(base, s, path, who, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json, text/javascript, */*",
         "X-Requested-With": "XMLHttpRequest", "Content-Type": "application/x-www-form-urlencoded",
         "X-Canvas-Test-Pseudonym": str(s[who])}
    if "__json__" in form:
        h["Content-Type"] = "application/json"
        data = json.dumps(form["__json__"]).encode()
    else:
        data = urllib.parse.urlencode(form).encode()
    r = urllib.request.Request(base + path, method="POST", headers=h, data=data)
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
    t = re.sub(r'"(id|group_id|group_category_id|leader_id)":\s*\d+', r'"\1":ID', t)
    t = re.sub(r'/groups/\d+', '/groups/ID', t)
    t = re.sub(r'"uuid":"[^"]*"', '"uuid":U', t)
    for k, val in sorted(s.items(), key=lambda kv: -len(str(kv[1]))):
        t = re.sub(rf'(?<!\d){val}(?!\d)', f"<{k}>", t)
    return t.replace(f" {side}", " SIDE").replace(f"_{side}@", "_SIDE@")

def state(s, side):
    return psql(f"""select g.name, coalesce(gc.name,''), u.name, gm.workflow_state, gm.moderator, g.leader_id = gm.user_id
        from groups g left join group_categories gc on gc.id = g.group_category_id
        join group_memberships gm on gm.group_id = g.id join users u on u.id = gm.user_id
        where g.context_type='Course' and g.context_id={s['course']} order by g.name, u.name""").replace(f" {side}", " SIDE")

C = "/courses/{course}/groups"
CASES = [
    (C, "sa", lambda s: {"__json__": {"group": {"name": "Json made", "join_level": "invitation_only"},
                                      "invitees": [str(s["sc_id"]), s["sd_id"], str(s["outsider_id"])]}}),
    (C, "sa", lambda s: {"group[name]": "Student made", "invitees[%d]" % s["sb_id"]: "1", "invitees[%d]" % s["sc_id"]: "0",
                         "invitees[%d]" % s["outsider_id"]: "1", "invitees[%d]" % s["sa_id"]: "1"}),
    (C, "teacher", lambda s: {"group[name]": "In set", "group[group_category_id]": str(s["cat"]),
                              "invitees[%d]" % s["sd_id"]: "1", "invitees[%d]" % s["sc_id"]: "1"}),
]
ok = 0
for path, who, mkform in CASES:
    out = {}
    for side, base in (("rails", rails), ("rust", rust)):
        s = S[side]
        st, h, b = send(base, s, path.format(**s), who, mkform(s))
        out[side] = (st, {k: h.get(k) for k in HDRS}, norm(side, s, b))
    same = out["rails"] == out["rust"]
    ok += same
    print(("SAME " if same else "DIFF ") + f"POST {path} as {who} -> {out['rails'][0]}/{out['rust'][0]}")
    if not same:
        for side in ("rails", "rust"):
            print(f"  {side}: {out[side][1]} {out[side][2][:1500]}")
sr, su = state(S["rails"], "rails"), state(S["rust"], "rust")
print("DB state", "SAME" if sr == su else "DIFF")
print(sr if sr == su else "rails:\n" + sr + "\nrust:\n" + su)
print(f"{ok}/{len(CASES)} identical")
sys.exit(0 if ok == len(CASES) and sr == su else 1)
