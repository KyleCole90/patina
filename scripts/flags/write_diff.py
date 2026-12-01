#!/usr/bin/env python3
"""Sends feature-flag writes (update, delete, the early access POST) to the
Rails and Rust test servers, each from the same restored DB state, and
compares status, the API headers, the body, and the rows the write left
(write_db.sh state). Usage: write_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import json, os, subprocess, sys, urllib.request, urllib.error, urllib.parse
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
db = os.path.join(os.path.dirname(__file__), "write_db.sh")
HEADERS = ["content-type", "cache-control", "pragma", "www-authenticate"]

def send(base, method, path, who, body=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s["pseudonyms"][who])
    data = None
    if isinstance(body, dict):
        data, h["Content-Type"] = json.dumps(body).encode(), "application/json"
    elif body is not None:
        data, h["Content-Type"] = urllib.parse.urlencode(body).encode(), "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, headers=h, method=method, data=data)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def sh(cmd):
    return subprocess.run([db, cmd], check=True, capture_output=True, text=True).stdout

root, sub, course = s["root"], s["sub"], s["course"]
A, C, U = f"/api/v1/accounts/{root}/features", f"/api/v1/courses/{course}/features", "/api/v1/users/self/features"
S = f"/api/v1/accounts/{sub}/features"
acct_f, course_f, user_f = "submission_comment_media_auto_captioning", "anonymous_instructor_annotations", "high_contrast"
cases = [  # (method, path, who, body)
    ("PUT", f"{A}/flags/{acct_f}?state=on", "admin", None),
    ("PUT", f"{A}/flags/{acct_f}?state=allowed_on", "admin", None),
    ("PUT", f"{A}/flags/{acct_f}", "admin", None),
    ("PUT", f"{A}/flags/{acct_f}?state=bamboozled", "admin", None),
    ("PUT", f"{A}/flags/{acct_f}", "admin", {"state": "off"}),
    ("PUT", f"{A}/flags/{acct_f}", "admin", [("state", "on")]),
    ("PUT", f"{A}/flags/{acct_f}?state=on", "teacher", None),
    ("PUT", f"{A}/flags/{acct_f}?state=on", "siteadmin", None),
    ("PUT", f"{S}/flags/{acct_f}?state=off", "admin", None),
    ("PUT", f"{S}/flags/{acct_f}?state=on", "admin", None),
    ("PUT", f"{S}/flags/student_outcome_gradebook?state=off", "admin", None),
    ("PUT", f"{A}/flags/outcome_gradebook?state=off", "admin", None),
    ("PUT", f"{A}/flags/nope?state=on", "admin", None),
    ("PUT", f"{S}/flags/allow_opt_out_of_inbox?state=on", "admin", None),
    ("PUT", f"{A}/flags/allow_opt_out_of_inbox?state=on", "admin", None),
    ("PUT", f"{A}/flags/allow_opt_out_of_inbox?state=on", "siteadmin", None),
    ("PUT", f"/api/v1/accounts/{s['site_admin']}/features/flags/allow_opt_out_of_inbox?state=allowed", "siteadmin", None),
    ("PUT", f"{C}/flags/{course_f}?state=off", "teacher", None),
    ("PUT", f"{C}/flags/outcome_gradebook?state=on", "teacher", None),
    ("PUT", f"{C}/flags/outcome_gradebook?state=allowed", "teacher", None),
    ("PUT", f"{C}/flags/canvas_k6_theme?state=on", "teacher", None),
    ("PUT", f"{C}/flags/epub_export?state=on", "teacher", None),
    ("PUT", f"{C}/flags/{course_f}?state=on", "student", None),
    ("PUT", f"{C}/flags/{course_f}?state=on", "admin", None),
    ("PUT", f"{U}/flags/{user_f}?state=off", "teacher", None),
    ("PUT", f"{U}/flags/new_user_tutorial_on_off?state=off", "teacher", None),
    ("PUT", f"{U}/flags/new_user_tutorial_on_off", "student", {"state": "on"}),
    ("PUT", f"{U}/flags/new_user_tutorial_on_off", "student", None),
    ("PUT", f"/api/v1/users/{s['teacher_id']}/features/flags/{user_f}?state=on", "student", None),
    ("PUT", f"{A}/flags/{acct_f}?state=on", None, None),
    ("DELETE", f"{A}/flags/outcome_gradebook", "admin", None),
    ("DELETE", f"{A}/flags/student_outcome_gradebook", "admin", None),
    ("DELETE", f"{A}/flags/{acct_f}", "admin", None),
    ("DELETE", f"{S}/flags/{acct_f}", "admin", None),
    ("DELETE", f"{S}/flags/{acct_f}", "teacher", None),
    ("DELETE", f"{A}/flags/nope", "admin", None),
    ("DELETE", f"{S}/flags/allow_opt_out_of_inbox", "admin", None),
    ("DELETE", f"{C}/flags/{course_f}", "teacher", None),
    ("DELETE", f"{C}/flags/epub_export", "teacher", None),
    ("DELETE", f"{U}/flags/{user_f}", "teacher", None),
    ("DELETE", f"{U}/flags/{user_f}", "student", None),
    ("POST", f"{A}/early_access_program", "admin", None),
    ("POST", f"{A}/early_access_program", "teacher", None),
    ("POST", f"{S}/early_access_program", "admin", None),
    ("POST", "/api/v1/accounts/self/features/early_access_program", "admin", None),
]

def norm(body):
    try:
        return json.loads(body or b"null")
    except ValueError:
        return body

sh("snap")
same = diffs = 0
for method, path, who, body in cases:
    out = []
    for base in (rails, rust):
        sh("restore")
        r = send(base, method, path, who, body)
        out.append((r, sh("state")))
    (a, da), (b, dbs) = out
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if norm(a[2]) != norm(b[2]):
        problems.append(f"body differs: rails {a[2][:400]!r}\n      rust  {b[2][:400]!r}")
    elif a[2] != b[2]:
        problems.append("body bytes differ (key order or escaping)")
    if da != dbs:
        problems.append("db differs:\n" + "\n".join(f"      - {l}" for l in sorted(set(da.splitlines()) - set(dbs.splitlines())))
                        + "\n" + "\n".join(f"      + {l}" for l in sorted(set(dbs.splitlines()) - set(da.splitlines()))))
    served = "rust" if rust_served(b[1]) else "rails"
    if os.environ.get("SHOW"):
        print(f"{method} {who} {path} -> {a[0]} ({served}) {a[2][:200]!r}")
    if problems:
        diffs += 1
        print(f"{method} {who} {path} ({served})\n  " + "\n  ".join(problems))
    else:
        same += 1
sh("restore")
print(f"writes: {same} same, {diffs} differ")
