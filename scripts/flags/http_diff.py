#!/usr/bin/env python3
"""Sends the same feature-flag API requests to the Rails and Rust test servers
and reports every difference in status, body, and the headers the API layer
owns. Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import json, sys, urllib.request, urllib.error

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

def get(base, path, token, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if token:
        h["Authorization"] = "Bearer " + setup[token]
    h.update(extra or {})
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

s = setup
cases = []
for who in ["admin", "siteadmin"]:
    for acct in ["self", s["sub"], s["subsub"], s["site_admin"]]:
        for page in [1, 2, 3, 9]:
            cases.append((who, f"/api/v1/accounts/{acct}/features?hide_inherited_enabled=true&per_page=50&page={page}"))
        cases.append((who, f"/api/v1/accounts/{acct}/features"))
        cases.append((who, f"/api/v1/accounts/{acct}/features/enabled"))
        for f in [s["hidden"], s["shadow"], "nope", "new_user_tutorial_on_off"]:
            cases.append((who, f"/api/v1/accounts/{acct}/features/flags/{f}"))
for who in ["teacher", "student", "admin"]:
    for c in [s["course"], s["unpublished"]]:
        cases.append((who, f"/api/v1/courses/{c}/features?hide_inherited_enabled=true&per_page=50"))
        cases.append((who, f"/api/v1/courses/{c}/features/enabled"))
    cases.append((who, "/api/v1/users/self/features?hide_inherited_enabled=true&per_page=50"))
    cases.append((who, f"/api/v1/users/{s['teacher_id']}/features"))
    cases.append((who, "/api/v1/users/self/features/flags/new_user_tutorial_on_off"))
cases += [(None, "/api/v1/accounts/self/features"), ("teacher", "/api/v1/accounts/self/features"),
          ("admin", "/api/v1/accounts/999999/features"), ("admin", "/api/v1/courses/999999/features"),
          ("admin", "/api/v1/accounts/self/features?type=setting&per_page=5&include[]=x&page=0")]
cases += [("admin", f"/api/v1/accounts/self/features?per_page=50&page={p}")
          for p in ["-1", "abc", str(2**63 - 1), str(2**63), "99999999999999999999999"]]
cases += [
    ("admin", "/api/v1/features/environment"),
    ("teacher", "/api/v1/features/environment"),
    (None, "/api/v1/features/environment"),
    (None, "/api/v1/features/environment?mobile=1"),
]

diffs = same = 0
for who, path in cases:
    for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        a, b = get(rails, path, who, extra), get(rust, path, who, extra)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails {a[0]} rust {b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        except ValueError:
            ja, jb = a[2], b[2]
        if ja != jb:
            problems.append(f"body differs: rails {a[2][:300]!r}\n      rust  {b[2][:300]!r}")
        elif a[2] != b[2]:
            problems.append("body bytes differ (key order or escaping)")
        if "etag" in b[1]:
            c = get(rust, path, who, {**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                problems.append(f"rust If-None-Match gave {c[0]}")
        if problems:
            diffs += 1
            print(f"{who} {path} {extra or ''}\n  " + "\n  ".join(problems))
        else:
            same += 1
print(f"{same} same, {diffs} differ")
