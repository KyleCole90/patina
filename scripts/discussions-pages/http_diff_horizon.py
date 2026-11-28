#!/usr/bin/env python3
"""Gate 1 for horizon course wiki pages: list, show, create with an estimated
duration, forced teacher editing roles and no front page, Rails vs Rust.
Usage: http_diff_horizon.py RAILS_URL RUST_URL SETUP_JSON|-"""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]


def req(base, method, path, token, payload=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1",
         "Authorization": "Bearer " + s[token]}
    data = None
    if payload is not None:
        h["Content-Type"] = "application/json"
        data = json.dumps(payload).encode()
    try:
        resp = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method))
    except urllib.error.HTTPError as e:
        resp = e
    body = resp.read()
    return resp.status, json.loads(body) if body else None


def norm(v):
    # each side writes its own page: drop its ids, urls, titles and its duration row id
    t = json.dumps(v)
    t = re.sub(r'"(page_id|id)": \d+', '"\\1": 0', t)
    t = re.sub(r'(New|Edit)( C)? [AB]', r'\1\2 X', t)
    t = re.sub(r'(new|edit)(-c)?-[ab](-\d+)?', r'\1\2-x', t)
    return json.loads(t)


cases = [
    ("index_teacher", "GET", f"/api/v1/courses/{c}/pages", "teacher", None, None),
    ("index_student", "GET", f"/api/v1/courses/{c}/pages", "student", None, None),
    ("show_timed", "GET", f"/api/v1/courses/{c}/pages/{s['timed']}", "teacher", None, None),
    ("show_plain", "GET", f"/api/v1/courses/{c}/pages/{s['plain']}", "teacher", None, None),
    ("create_duration", "POST", f"/api/v1/courses/{c}/pages", "teacher",
     {"wiki_page": {"title": "New A", "estimated_duration_attributes": {"minutes": 5}}},
     {"wiki_page": {"title": "New B", "estimated_duration_attributes": {"minutes": 5}}}),
    ("create_nil_roles_front", "POST", f"/api/v1/courses/{c}/pages", "teacher",
     {"wiki_page": {"title": "New C A", "editing_roles": None, "front_page": True, "published": True}},
     {"wiki_page": {"title": "New C B", "editing_roles": None, "front_page": True, "published": True}}),
    ("update_roles", "PUT", None, "teacher",
     {"wiki_page": {"editing_roles": "students"}}, {"wiki_page": {"editing_roles": "students"}}),
]
same = diffs = 0
for name, method, path, who, pa, pb in cases:
    if name == "update_roles":
        a = req(rails, method, f"/api/v1/courses/{c}/pages/{s['plain_a']}", who, pa)
        b = req(rust, method, f"/api/v1/courses/{c}/pages/{s['plain_b']}", who, pb)
    else:
        a, b = req(rails, method, path, who, pa), req(rust, method, path, who, pb)
    if norm(a) == norm(b):
        same += 1
        print("SAME", name, a[0], b[0])
    else:
        diffs += 1
        print(f"DIFF {name}:\n  rails={json.dumps(a)[:700]}\n  rust ={json.dumps(b)[:700]}")
# duration updates (nested attributes inside the page save)
def dnorm(v):
    t = json.dumps(v)
    t = re.sub(r'Dur (mins|drop|none) [AB]', r'Dur \1 X', t)
    t = re.sub(r'dur-(mins|drop|none)-[ab]', r'dur-\1-x', t)
    return json.loads(re.sub(r'"(page_id|id)": \d+', '"\\1": 0', t))


for k, attrs in (("mins", lambda i: {"id": i, "minutes": 12}), ("drop", lambda i: {"id": i, "_destroy": "1"}), ("none", lambda i: {"minutes": 7})):
    ua, ia = s["dur"][f"{k}_a"]
    ub, ib = s["dur"][f"{k}_b"]
    a = req(rails, "PUT", f"/api/v1/courses/{c}/pages/{ua}", "teacher", {"wiki_page": {"estimated_duration_attributes": attrs(ia)}})
    b = req(rust, "PUT", f"/api/v1/courses/{c}/pages/{ub}", "teacher", {"wiki_page": {"estimated_duration_attributes": attrs(ib)}})
    if dnorm(a) == dnorm(b):
        same += 1
        print("SAME", "duration_" + k, a[0], b[0])
    else:
        diffs += 1
        print(f"DIFF duration_{k}:\n  rails={json.dumps(a)[:600]}\n  rust ={json.dumps(b)[:600]}")
print(f"\nHTTP parity: {same} of {same + diffs} identical")
sys.exit(1 if diffs else 0)
