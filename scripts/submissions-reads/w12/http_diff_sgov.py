#!/usr/bin/env python3
"""Gate 1: speed_grader assignment overrides, Rails vs Rust. Usage: RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
import re
def get(base, path, tok):
    page = "speed_grader?" in path
    h = {"Host": "www.example.com", "Accept": "text/html" if page else "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[tok])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    if page:
        # like rust/scripts/speedgrader/http_diff.py: the ENV and #content
        t = body.decode()
        m = re.search(r"^\s*ENV\s*=\s*(\{.*\});\s*$", t, re.MULTILINE)
        c = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side-wrapper"', t, re.DOTALL)
        return r.status, r.headers.get("content-type"), {
            "env": json.loads(m.group(1)) if m else None,
            "content": re.sub(r"\s+", " ", c.group(1)).strip() if c else None}
    try:
        body = json.loads(body)
    except Exception:
        pass
    return r.status, r.headers.get("content-type"), body
def walk(x, y, path=""):
    if type(x) != type(y) or not isinstance(x, (dict, list)):
        if x != y and isinstance(x, str) and isinstance(y, str) and len(x) > 300:
            k = next((i for i, (u, v) in enumerate(zip(x, y)) if u != v), min(len(x), len(y)))
            print("   ", path, "@", k, json.dumps(x[k-120:k+160]), "|", json.dumps(y[k-120:k+160]))
        elif x != y:
            print("   ", path, json.dumps(x)[:300], "|", json.dumps(y)[:300])
        return
    if isinstance(x, dict):
        for k in sorted(set(x) | set(y)):
            walk(x.get(k), y.get(k), path + "/" + k)
    else:
        if len(x) != len(y):
            print("   ", path, "len", len(x), len(y))
        for i, (u, v) in enumerate(zip(x, y)):
            walk(u, v, f"{path}[{i}]")
c = s["course"]
cases = []
for k in ["a0", "a1", "a2", "a3", "da", "da2"]:
    for tok in ["teacher", "admin"]:
        cases += [(tok, f"/courses/{c}/gradebook/speed_grader?assignment_id={s[k]}"),
                  (tok, f"/courses/{c}/gradebook/speed_grader.json?assignment_id={s[k]}"),
                  (tok, f"/courses/{c}/gradebook/speed_grader.json?assignment_id={s[k]}&student_id={s['s2']}")]
same = 0
for tok, path in cases:
    x, y = get(rails, path, tok), get(rust, path, tok)
    if x == y:
        same += 1
        print("same", x[0], tok, path)
    else:
        print("DIFF", tok, path, x[0], y[0])
        walk(x[2], y[2])
print(f"{same} of {len(cases)} identical")
