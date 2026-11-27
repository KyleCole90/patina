#!/usr/bin/env python3
"""Gate 1: discussion_entries in submission JSON, Rails vs Rust.
Usage: discussion_entries_diff.py RAILS RUST SETUP_JSON"""
import json, sys, urllib.parse, urllib.request, urllib.error

rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

def req(base, method, path, tok, form=None):
    h = {"Host": "www.example.com", "Authorization": "Bearer " + s[tok]}
    data = urllib.parse.urlencode(form).encode() if form else None
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method))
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
        if list(x) != list(y):
            print("   ", path, "key order differs")
        for k in sorted(set(x) | set(y)):
            if (k in x) != (k in y):
                print("   ", path + "/" + k, "only in", "rails" if k in x else "rust")
            walk(x.get(k), y.get(k), path + "/" + k)
    else:
        if len(x) != len(y):
            print("   ", path, "len", len(x), len(y))
        for i, (u, v) in enumerate(zip(x, y)):
            walk(u, v, f"{path}[{i}]")

c = s["course"]
show = lambda a, u, q="": ("GET", f"/api/v1/courses/{c}/assignments/{s[a]}/submissions/{s[u]}{q}")
inc = "?include[]=sub_assignment_submissions"
cases = [
    ("teacher", *show("cp", "s1", inc)),
    ("teacher", *show("cp", "s2", inc)),
    ("teacher", *show("cp", "s1")),
    ("teacher", *show("plain", "s1")),
    ("teacher", *show("plain", "s2", "?include[]=submission_history")),
    ("t1", *show("plain", "s1")),
    ("t1", *show("cp", "s1", inc)),
    ("t1", *show("plain", "s2")),   # another student's submission: refused
    ("out", *show("cp", "s1", inc)),  # not enrolled: refused
    ("teacher", "GET", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&per_page=50"),
    ("teacher", "GET", f"/api/v1/courses/{c}/students/submissions?student_ids[]=all&include[]=sub_assignment_submissions&per_page=50"),
    ("t2", "GET", f"/api/v1/courses/{c}/students/submissions?per_page=50&include[]=sub_assignment_submissions"),
]
# PUTs: the same grade twice, so each server answers on the same state.
puts = [
    ("teacher", "PUT", show("plain", "s1")[1], {"submission[posted_grade]": "5"}),
    ("teacher", "PUT", show("cp", "s1")[1] + inc,
     {"submission[posted_grade]": "4", "sub_assignment_tag": "reply_to_topic"}),
]
for tok, m, p, f in puts:
    req(rails, m, p, tok, f)

same = 0
allc = [(t, m, p, None) for t, m, p in cases] + puts
for tok, m, p, f in allc:
    a, b = req(rails, m, p, tok, f), req(rust, m, p, tok, f)
    n = sum(len(x.get("discussion_entries") or []) for x in (b[2] if isinstance(b[2], list) else [b[2]]) if isinstance(x, dict))
    if a == b:
        same += 1
        print("SAME", a[0], tok, m, p[:110], f"entries={n}")
    else:
        print("DIFF", tok, m, p[:110], a[:2], b[:2])
        walk(a[2], b[2])
print(f"{same} of {len(allc)} identical")
