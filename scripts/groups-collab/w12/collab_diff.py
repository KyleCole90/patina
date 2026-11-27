#!/usr/bin/env python3
"""Gate 1: collaborations#destroy (DELETE and POST _method=delete), twin fixtures."""
import json, re, subprocess, sys, urllib.error, urllib.request
rails, rust, setup, slot = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
S = json.load(open(setup))
HDRS = ["content-type", "cache-control", "pragma", "location", "x-canvas-user-id"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
OPENER = urllib.request.build_opener(NoRedirect())

def send(base, s, method, path, who, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json, text/javascript, */*",
         "X-Requested-With": "XMLHttpRequest", "Content-Type": "application/x-www-form-urlencoded"}
    if method == "GET":
        h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "text/html,application/xhtml+xml"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    r = urllib.request.Request(base + path, method=method, headers=h, data=form.encode() if method != "GET" else None)
    try:
        x = OPENER.open(r, timeout=30)
    except urllib.error.HTTPError as e:
        x = e
    return x.status if hasattr(x, "status") else x.code, {k.lower(): v for k, v in x.headers.items()}, x.read().decode()

def psql(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{slot}",
                           "-AtF", "\t", "-c", sql], capture_output=True, text=True, check=True).stdout

def norm(side, s, text):
    try:
        t = json.dumps(json.loads(text), sort_keys=False)
    except Exception:
        t = text
    t = re.sub(r'"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"', '"TS"', t)
    t = re.sub(r'i-[A-Za-z0-9]{40}', 'i-UUID', t)
    t = re.sub(r'"user_id": \d+', '"user_id": U', t)
    for k, val in sorted(s.items(), key=lambda kv: -len(str(kv[1]))):
        t = re.sub(rf'(?<!\d){val}(?!\d)', f"<{k}>", t)
    return t.replace(f" {side}", " SIDE")

def state(s, side):
    ids = ",".join(str(s[k]) for k in s if k.startswith(("c_", "g_")) or k == "gdoc")
    rows = psql(f"select title, workflow_state, deleted_at is not null from collaborations where id in ({ids}) order by title")
    si = psql(f"select count(*) from stream_items where asset_type='Collaboration' and asset_id in ({ids})")
    col = psql(f"select count(*) from collaborators where collaboration_id in ({ids})")
    return (rows + si + col).replace(f" {side}", " SIDE")

CASES = [
    ("GET", "/courses/{course}/collaborations/{gdoc}", "teacher", ""),  # author without google service
    ("GET", "/courses/{course}/collaborations/{gdoc}", "student2", ""),  # collaborator without service

    ("POST", "/courses/{course}/collaborations/{c_teacher}", "student", "_method=DELETE&delete_doc=false"),  # refused
    ("POST", "/courses/{course}/collaborations/{c_teacher}", "outsider", "_method=DELETE&delete_doc=false"),  # refused
    ("POST", "/courses/{course}/collaborations/{c_teacher}", None, "_method=DELETE"),  # anon
    ("POST", "/courses/{course}/collaborations/999999", "teacher", "_method=DELETE"),  # 404
    ("POST", "/courses/{course}/collaborations/{g_student}", "teacher", "_method=DELETE"),  # wrong context 404
    ("POST", "/courses/{course}/collaborations/{c_teacher}", "teacher", "_method=DELETE&delete_doc=false"),
    ("DELETE", "/courses/{course}/collaborations/{c_teacher2}", "teacher", "delete_doc=false"),
    ("POST", "/courses/{course}/collaborations/{c_student}", "student", "_method=delete"),  # author student
    ("POST", "/groups/{group}/collaborations/{g_student}", "student2", "_method=DELETE"),  # non-author member
    ("POST", "/groups/{group}/collaborations/{g_student}", "student", "_method=DELETE"),
    ("POST", "/groups/{group}/collaborations/{g_student2}", "teacher", "_method=DELETE"),
]
ok = 0
for method, path, who, form in CASES:
    out = {}
    for side, base in (("rails", rails), ("rust", rust)):
        s = S[side]
        p = path.format(**s)
        st, h, b = send(base, s, method, p, who, form)
        hh = {k: h.get(k) for k in HDRS}
        hh["location"] = hh["location"] and norm(side, s, hh["location"])
        hh["x-canvas-user-id"] = hh["x-canvas-user-id"] is not None
        out[side] = (st, hh, norm(side, s, b))
    same = out["rails"] == out["rust"]
    ok += same
    print(("SAME " if same else "DIFF ") + f"{method} {path} as {who} -> {out['rails'][0]}/{out['rust'][0]}")
    if not same:
        for side in ("rails", "rust"):
            print(f"  {side}: {out[side][1]} {out[side][2][:600]}")
sr, su = state(S["rails"], "rails"), state(S["rust"], "rust")
print("DB state", "SAME" if sr == su else "DIFF")
if sr != su:
    print("rails:\n" + sr + "\nrust:\n" + su)
print(f"{ok}/{len(CASES)} identical")
sys.exit(0 if ok == len(CASES) and sr == su else 1)
