#!/usr/bin/env python3
"""Probe: the test-header login (X-Canvas-Test-Pseudonym) with a session cookie refreshed
before a later logout, and with a fresh credential-less cookie in the logout's second."""
import json, sys, time, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a): return None
OPENER = urllib.request.build_opener(NoRedirect)
def fetch(base, method, path, cookies=None, form=None, pid=None, accept="text/html"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    if cookies: h["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    data = urllib.parse.urlencode(form).encode() if form else None
    if data: h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = OPENER.open(urllib.request.Request(base + path, data=data, headers=h, method=method))
    except urllib.error.HTTPError as e: r = e
    sc = {}
    for c in r.headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1); sc[k] = v
    r.read()
    return r.status, sc
def login(d):
    st, sc = fetch(rails, "POST", "/login/canvas", form={"pseudonym_session[unique_id]": d["email"], "pseudonym_session[password]": "Password1!"})
    return sc
for side, base in (("a", rails), ("b", rust)):
    d = s["sides"][side]
    old = login(d); time.sleep(1.1)
    other = login(d)
    _, fresh = fetch(rails, "DELETE", "/logout", cookies=other)  # the fresh, credential-less session logout leaves
    r1 = fetch(base, "GET", "/api/v1/users/self", cookies=old, pid=d["pid"], accept="application/json")[0]
    r2 = fetch(base, "GET", "/api/v1/users/self", cookies=fresh, pid=d["pid"], accept="application/json")[0]
    print(side, "header + voided login cookie:", r1, " header + fresh cookie from logout:", r2)
    for path in ("/login", "/login/canvas", "/file_session/clear"):
        st, sc = fetch(base, "GET", path, cookies=fresh, pid=d["pid"])
        print(side, "after logout", path, st, sorted(sc))
