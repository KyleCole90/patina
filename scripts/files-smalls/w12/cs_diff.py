#!/usr/bin/env python3
"""Gate 1: content_shares reads and owner writes, Rails vs Rust."""
import json, sys, urllib.error, urllib.parse, urllib.request

rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))


def req(base, method, path, who, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": "2026-11-25T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    data = None
    if body is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(body).encode()
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(r, timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), r.headers.get("link"), r.read().decode()


def norm(t):
    try:
        j = json.loads(t)
    except ValueError:
        return t
    return j


R, r1, r2 = s["recv"], s["r1"], s["r2"]
cases = [
    ("received self", "GET", "/api/v1/users/self/content_shares/received", "recv", None),
    ("received paged", "GET", "/api/v1/users/self/content_shares/received?per_page=1&page=2", "recv", None),
    ("received by id", "GET", f"/api/v1/users/{R}/content_shares/received", "recv", None),
    ("sent single receiver", "GET", "/api/v1/users/self/content_shares/sent", "sender", None),
    ("show", "GET", f"/api/v1/users/self/content_shares/{r1}", "recv", None),
    ("show missing", "GET", "/api/v1/users/self/content_shares/999999999", "recv", None),
    ("received other refused", "GET", f"/api/v1/users/{R}/content_shares/received", "other", None),
    ("received anon", "GET", f"/api/v1/users/{R}/content_shares/received", None, None),
    ("update read", "PUT", f"/api/v1/users/self/content_shares/{r1}", "recv", {"read_state": "read"}),
    ("update bad", "PUT", f"/api/v1/users/self/content_shares/{r1}", "recv", {"read_state": "bogus"}),
    ("update other user", "PUT", f"/api/v1/users/{R}/content_shares/{r1}", "other", {"read_state": "read"}),
    ("update anon", "PUT", f"/api/v1/users/{R}/content_shares/{r1}", None, {"read_state": "read"}),
    ("update not mine", "PUT", f"/api/v1/users/self/content_shares/{r1}", "sender", {"read_state": "read"}),
    ("delete other refused", "DELETE", f"/api/v1/users/{R}/content_shares/{r2}", "other", None),
]
same = 0
for label, m, path, who, body in cases:
    a = req(rails, m, path, who, body)
    b = req(rust, m, path, who, body)
    ok = a[:3] == b[:3] and norm(a[3]) == norm(b[3])
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[3][:150]}" +
          ("" if ok else f"\n  rails {a[:3]} {a[3][:600]}\n  rust  {b[:3]} {b[3][:600]}"))
a = req(rails, "DELETE", f"/api/v1/users/self/content_shares/{s['r3']}", "recv")
b = req(rust, "DELETE", f"/api/v1/users/self/content_shares/{s['r4']}", "recv")
ok = a[:3] == b[:3] and a[3] == b[3]
same += ok
cases.append(None)
print(("SAME " if ok else "DIFF ") + f"delete own: {a[0]} {a[3]} | rust {b[0]} {b[3]}")
print(f"{same}/{len(cases)} identical")
