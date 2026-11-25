#!/usr/bin/env python3
"""Parity for users routes with page views enabled (see page_views.sh)."""
import json
import sys
import urllib.error
import urllib.request

RAILS, RUST = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(open(sys.argv[3]))
XHR = {"X-Requested-With": "XMLHttpRequest"}
fails = passes = 0


def req(base, method, path, token, body=None, headers=None):
    h = {"Host": S["host"], "Accept": "application/json", "Authorization": f"Bearer {token}",
         "X-Canvas-Test-Now": "2026-11-25T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1"}
    h.update(headers or {})
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r, timeout=20)
        return resp.status, resp.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def diff(label, method, path, token, body=None, headers=None):
    global fails, passes
    a = req(RAILS, method, path, token, body, headers)
    b = req(RUST, method, path, token, body, headers)
    ja, jb = (json.loads(x[1]) if x[1].strip().startswith(("{", "[")) else x[1] for x in (a, b))
    if a[0] == b[0] and ja == jb:
        passes += 1
        print(f"PASS [{label}] {a[0]}")
    else:
        fails += 1
        print(f"FAIL [{label}] rails={a[0]} {a[1][:200]} rust={b[0]} {b[1][:200]}")


stu, other = S["student"], S["teacher"]
course = f"course_{S['course_id']}"
diff("PUT own color", "PUT", f"/api/v1/users/self/colors/{course}", stu["token"], {"hexcode": "#123456"})
diff("XHR GET own colors", "GET", "/api/v1/users/self/colors", stu["token"], headers=XHR)
diff("XHR GET own color", "GET", f"/api/v1/users/self/colors/{course}", stu["token"], headers=XHR)
diff("PUT own settings", "PUT", "/api/v1/users/self/settings", stu["token"], {"manual_mark_as_read": True})
diff("XHR GET own settings", "GET", "/api/v1/users/self/settings", stu["token"], headers=XHR)
diff("refused: PUT other's color", "PUT", f"/api/v1/users/{other['id']}/colors/{course}", stu["token"], {"hexcode": "#654321"})
diff("refused: XHR GET other's settings", "GET", f"/api/v1/users/{other['id']}/settings", stu["token"], headers=XHR)
diff("non-XHR GET (falls back)", "GET", "/api/v1/users/self/colors", stu["token"])
print(f"\nSUMMARY: {passes} passed, {fails} failed")
