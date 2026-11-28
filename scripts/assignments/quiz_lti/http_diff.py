#!/usr/bin/env python3
"""Parity for quiz_lti (New Quizzes) #new pages and web/API creates.
GETs go to the same course on both servers; writes go to twin courses ("_rails" to
Rails, "_rust" to Rust) and are compared with the twins' ids swapped back.
Usage: http_diff.py RAILS RUST FIXTURES_JSON"""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

def send(base, method, path, who, body=None, accept="application/json"):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(fx[who])}
    data = None
    if body is not None:
        data = urllib.parse.urlencode(body, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

VOLATILE = ("AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "current_user_roles")
def env(html):
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    d = json.loads(m.group(1)) if m else None
    for k in VOLATILE:
        (d or {}).pop(k, None)
    if isinstance((d or {}).get("ASSIGNMENT"), dict):
        d["ASSIGNMENT"].pop("secure_params", None)
    hdr = re.search(r'<div id="edit_assignment_header"[^>]*>', html)
    return d, hdr.group(0) if hdr else None

def norm(side_key, text):
    try:
        body = json.loads(text)
    except ValueError:
        return text
    ids = {v: f"<{k}>" for k, v in fx[side_key].items()}
    rec = body.get("assignment", body) if isinstance(body, dict) else None
    if isinstance(rec, dict) and isinstance(rec.get("id"), int):
        ids.setdefault(rec["id"], "<new>")
    def walk(v, key=None):
        if isinstance(v, dict):
            return {k: walk(x, k) for k, x in v.items()}
        if isinstance(v, list):
            return [walk(x) for x in v]
        if isinstance(v, int) and not isinstance(v, bool) and v in ids:
            return ids[v]
        if isinstance(v, str):
            if key in ("created_at", "updated_at"):
                return "T"
            if key in ("secure_params", "lti_context_id"):
                return "X"
            for n, name in ids.items():
                v = re.sub(rf"\b{n}\b", name, v)
        return v
    return walk(body)

ok = n = 0
def report(name, same, detail=""):
    global ok, n
    n += 1
    if same:
        ok += 1
        print(f"ok   {name}")
    else:
        print(f"DIFF {name}\n  {detail}")

for kind in ("tool", "notool", "noflag"):
    c = fx[f"{kind}_rails"]["course"]
    for q in ("?quiz_lti=1", "?quiz_lti=1&name=Testy!&due_at=&points_possible=10&post_to_sis=false"):
        a = send(rails, "GET", f"/courses/{c}/assignments/new{q}", "teacher", accept="text/html")
        b = send(rust, "GET", f"/courses/{c}/assignments/new{q}", "teacher", accept="text/html")
        same = a[0] == b[0] and (a[0] != 200 or env(a[1]) == env(b[1]))
        detail = ""
        if not same and a[0] == b[0]:
            (ea, ha), (eb, hb) = env(a[1]), env(b[1])
            detail = f"header {ha} / {hb}; " + "; ".join(f"ENV[{k}] rails={str(ea.get(k))[:200]} rust={str(eb.get(k))[:200]}" for k in sorted(set(ea) | set(eb)) if ea.get(k) != eb.get(k))
        report(f"new {kind} {q[:20]}", same, detail or f"status {a[0]}/{b[0]}")
    for name, path, body in (
        ("web create", "/courses/{course}/assignments?quiz_lti=1", {"assignment[title]": "Module Quiz", "assignment[assignment_group_id]": "{group}"}),
        ("api create", "/api/v1/courses/{course}/assignments", {"assignment[name]": "API Quiz", "assignment[quiz_lti]": "true",
                                                              "assignment[submission_types][]": "external_tool",
                                                              "assignment[external_tool_tag_attributes][url]": "http://localhost:3000/quizzes_next"}),
    ):
        res = {}
        for side, base in (("rails", rails), ("rust", rust)):
            f = fx[f"{kind}_{side}"]
            b = {k: v.format(**f) for k, v in body.items()}
            st, txt = send(base, "POST", path.format(**f), "teacher", b)
            res[side] = (st, norm(f"{kind}_{side}", txt))
        def fdiff(a, b, p=""):
            if isinstance(a, dict) and isinstance(b, dict):
                return [d for k in sorted(set(a) | set(b)) for d in fdiff(a.get(k), b.get(k), f"{p}.{k}")]
            return [] if a == b else [f"{p}: rails={str(a)[:100]} rust={str(b)[:100]}"]
        ra, rb = res["rails"], res["rust"]
        detail = "; ".join(fdiff(ra[1], rb[1])[:8]) if ra[0] == rb[0] else f"status {ra[0]}/{rb[0]}"
        report(f"{name} {kind}", ra == rb, detail)
print(f"{ok} of {n} identical")
sys.exit(0 if ok == n else 1)
