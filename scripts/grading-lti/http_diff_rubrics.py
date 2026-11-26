#!/usr/bin/env python3
"""Gate 1 for gradebooks#grading_rubrics: GETs /courses/:id/grading_rubrics
(with and without context_code) as teacher, TA, admin, student, observer
and logged out, from Rails and Rust on the same DB state; diffs status,
headers and JSON. Usage: http_diff_rubrics.py RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "location"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)

def send(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "Accept": "application/json"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

m = s["main"]
codes = [f"course_{s[k]}" for k in ["main", "other", "done", "studied", "empty"]]
codes += [f"account_{s['root_id']}", f"account_{s['sub']}", f"account_{s['sub2']}", "user_1", "bogus", ""]
reqs = []
for who in ["teacher", "ta", "admin", "student", "observer", None]:
    reqs.append((who, f"/courses/{m}/grading_rubrics"))
for who in ["teacher", "ta", "admin"]:
    for c in codes:
        reqs.append((who, f"/courses/{m}/grading_rubrics?context_code={c}"))
for k in ["other", "done", "studied", "empty"]:
    reqs.append(("teacher", f"/courses/{s[k]}/grading_rubrics"))
reqs.append(("student", f"/courses/{m}/grading_rubrics?context_code=course_{m}"))
reqs.append(("teacher", "/courses/999999/grading_rubrics"))

same = 0
for who, path in reqs:
    a, b = send(rails, path, who), send(rust, path, who)
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    probs += [f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
    except ValueError:
        ja, jb = a[2], b[2]
    if ja != jb:
        probs.append(f"body rails {a[2][:900]!r}\n   rust {b[2][:900]!r}")
    if probs:
        print(f"DIFF {who} {path}\n  " + "\n  ".join(probs))
    else:
        same += 1
print(f"{same} of {len(reqs)} identical")
