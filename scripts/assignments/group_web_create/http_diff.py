#!/usr/bin/env python3
"""Parity for the web assignment_groups#create (JSON and HTML) on twin courses.
Usage: http_diff.py RAILS RUST FIXTURES_JSON"""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)

def send(base, path, who, body, accept, xhr=False):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(fx[who]), "Content-Type": "application/x-www-form-urlencoded"}
    if xhr:
        h["X-Requested-With"] = "XMLHttpRequest"
    data = urllib.parse.urlencode(body).encode()
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method="POST"), timeout=60)
        return r.status, r.headers, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read().decode()

def norm(side, st, hdrs, text):
    ids = {v: f"<{k}>" for k, v in fx[side].items()}
    loc = hdrs.get("Location")
    flash = any("_normandy_session=" in c for c in (hdrs.get_all("Set-Cookie") or []))
    try:
        body = json.loads(text.removeprefix("while(1);"))
    except ValueError:
        body = None
    if isinstance(body, dict) and isinstance(body.get("assignment_group"), dict):
        g = body["assignment_group"]
        ids.setdefault(g.get("id"), "<new>")
        for k in ("created_at", "updated_at"):
            if g.get(k):
                g[k] = "T"
    def walk(v):
        if isinstance(v, dict):
            return {k: walk(x) for k, x in v.items()}
        if isinstance(v, int) and not isinstance(v, bool) and v in ids:
            return ids[v]
        if isinstance(v, str):
            for n, name in ids.items():
                v = re.sub(rf"(?<![0-9]){n}(?![0-9])", name, v)
        return v
    return st, walk(loc), flash, walk(body)

cases = [
    ("xhr create", {"assignment_group[name]": "Exams", "assignment_group[group_weight]": "15"}, "application/json, text/javascript, */*; q=0.01", True),
    ("browser-like accept create", {"assignment_group[name]": "Quizzes", "assignment_group[group_weight]": "15"}, "application/json, text/javascript, */*; q=0.01", False),
    ("json blank name", {"assignment_group[name]": ""}, "application/json", False),
    ("html create", {"assignment_group[name]": "Labs"}, "text/html", False),
]
ok = 0
for name, body, accept, xhr in cases:
    res = {side: norm(side, *send(base, f"/courses/{fx[side]['course']}/assignment_groups", "teacher", body, accept, xhr))
           for side, base in (("rails", rails), ("rust", rust))}
    if res["rails"] == res["rust"]:
        ok += 1
        print(f"ok   {name} ({res['rails'][0]})")
    else:
        print(f"DIFF {name}\n  rails {str(res['rails'])[:900]}\n  rust  {str(res['rust'])[:900]}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
