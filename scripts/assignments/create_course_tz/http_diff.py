#!/usr/bin/env python3
"""Parity for assignment creates in a course with a non-UTC time zone.
Writes go to twin courses ("_rails" to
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
def fdiff(a, b, p=""):
    if isinstance(a, dict) and isinstance(b, dict):
        return [d for k in sorted(set(a) | set(b)) for d in fdiff(a.get(k), b.get(k), f"{p}.{k}")]
    return [] if a == b else [f"{p}: rails={str(a)[:100]} rust={str(b)[:100]}"]
cases = [
    ("api midnight due", "tz", "/api/v1/courses/{course}/assignments", {"assignment[name]": "Midnight", "assignment[due_at]": "2026-12-01T00:00:00Z", "assignment[lock_at]": "2026-12-02T00:00:00Z"}),
    ("api noon due", "tz", "/api/v1/courses/{course}/assignments", {"assignment[name]": "Noon", "assignment[due_at]": "2026-12-01T12:00:00Z"}),
    ("api late evening", "tz", "/api/v1/courses/{course}/assignments", {"assignment[name]": "Late", "assignment[due_at]": "2026-12-01T23:59:00Z"}),
    ("web create", "tz", "/courses/{course}/assignments", {"assignment[title]": "Web", "assignment[assignment_group_id]": "{group}"}),
]
for name, kind, path, body in cases:
    res = {}
    for side, base in (("rails", rails), ("rust", rust)):
        f = fx[f"{kind}_{side}"]
        st, txt = send(base, "POST", path.format(**f), "teacher", {k: v.format(**f) for k, v in body.items()})
        res[side] = (st, norm(f"{kind}_{side}", txt))
    ra, rb = res["rails"], res["rust"]
    n += 1
    if ra == rb:
        ok += 1
        print(f"ok   {name} ({ra[0]})")
    else:
        print(f"DIFF {name}\n  " + ("; ".join(fdiff(ra[1], rb[1])[:8]) if ra[0] == rb[0] else f"status {ra[0]}/{rb[0]}"))
print(f"{ok} of {n} identical")
sys.exit(0 if ok == n else 1)
