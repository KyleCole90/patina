#!/usr/bin/env python3
"""Gate 1: student_ids with SIS ids, Rails vs Rust. Usage: RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def get(base, path, tok):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(s[tok])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    try:
        body = json.loads(body)
    except Exception:
        pass
    return r.status, r.headers.get("content-type"), body
def walk(x, y, path=""):
    if type(x) != type(y) or not isinstance(x, (dict, list)):
        if x != y:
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
import urllib.parse
c, a = s["course"], s["a"]
B = f"/api/v1/courses/{c}/students/submissions.json"
q = lambda *ids: "&".join("student_ids[]=" + urllib.parse.quote(i) for i in ids) + f"&assignment_ids[]={a}"
cases = [
    ("teacher", f"{B}?" + q(str(s["s2"]), "sis_user_id:" + s["sis1"])),
    ("teacher", f"{B}?" + q("sis_user_id:" + s["sis1"], "sis_user_id:" + s["sis2"])),
    ("teacher", f"{B}?" + q("sis_login_id:" + s["login1"])),
    ("teacher", f"{B}?" + q(str(s["s1"]), "sis_user_id:" + s["sis1"])),
    ("teacher", f"{B}?" + q("sis_user_id:nope")),
    ("teacher", f"{B}?" + q("sis_user_id:" + s["sis2"]) + "&grouped=1"),
    ("t1", f"{B}?" + q("sis_user_id:" + s["sis2"])),
    ("t1", f"{B}?" + q("sis_user_id:" + s["sis1"])),
]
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
