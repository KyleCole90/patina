#!/usr/bin/env python3
"""Parity for assignment writes on module-tagged assignments: the same requests go
to Rails (twin course "rails") and Rust (twin course "rust"); responses are compared
with the twins' ids swapped back. Usage: http_diff.py RAILS RUST FIXTURES_JSON"""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

def send(base, method, path, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(fx["teacher"]), "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(body).encode(), headers=h, method=method), timeout=60)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

def norm(side, text):
    """Parse, then swap this twin's ids (and a created record's own id) for names."""
    try:
        body = json.loads(text)
    except ValueError:
        return text
    ids = {v: f"<{k}>" for k, v in fx[side].items()}
    if isinstance(body, dict) and isinstance(body.get("id"), int) and body["id"] not in ids:
        ids[body["id"]] = "<new>"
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

def field_diff(a, b, path=""):
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in sorted(set(a) | set(b)):
            out += field_diff(a.get(k), b.get(k), f"{path}.{k}")
        return out
    return [] if a == b else [f"{path}: rails={str(a)[:120]} rust={str(b)[:120]}"]

steps = [
    ("rename + repoint", "PUT", "/api/v1/courses/{course}/assignments/{asg}", {"assignment[name]": "Renamed", "assignment[points_possible]": "7"}),
    ("unpublish", "PUT", "/api/v1/courses/{course}/assignments/{asg}", {"assignment[published]": "false"}),
    ("move due date", "PUT", "/api/v1/courses/{course}/assignments/{asg}", {"assignment[due_at]": "2031-01-01T12:00:00Z"}),
    ("create", "POST", "/api/v1/courses/{course}/assignments", {"assignment[name]": "New One", "assignment[points_possible]": "3"}),
]
ok = 0
for name, method, path, body in steps:
    a = send(rails, method, path.format(**fx["rails"]), body)
    b = send(rust, method, path.format(**fx["rust"]), body)
    na, nb = norm("rails", a[1]), norm("rust", b[1])
    if a[0] == b[0] and na == nb:
        ok += 1
        print(f"ok   {name} ({a[0]})")
    else:
        print(f"DIFF {name} ({a[0]}/{b[0]})")
        for d in (field_diff(na, nb) if isinstance(na, dict) and isinstance(nb, dict) else [f"rails={str(na)[:300]} rust={str(nb)[:300]}"])[:10]:
            print(f"  {d}")
print(f"{ok} of {len(steps)} responses identical")
sys.exit(0 if ok == len(steps) else 1)
