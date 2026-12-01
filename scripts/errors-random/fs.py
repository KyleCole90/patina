#!/usr/bin/env python3
"""Gate 1: GET /file_session/clear with a session cookie voided by a later logout
(and a live one). Side a goes to Rails, b to Rust; logins and logouts go to Rails."""
import json, sys, time, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a): return None
OPENER = urllib.request.build_opener(NoRedirect)
KEEP = ["content-type", "location", "cache-control", "pragma", "content-security-policy", "x-content-type-options",
        "x-xss-protection", "referrer-policy", "x-download-options", "x-permitted-cross-domain-policies", "x-canvas-user-id"]
def fetch(base, method, path, cookies=None, form=None, accept="image/avif,image/webp,*/*", pid=None):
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
    hdrs = {k: r.headers.get(k) for k in KEEP if r.headers.get(k) is not None}
    return r.status, hdrs, sc, r.read().decode("utf-8", "replace")
def login(d):
    st, _, sc, _ = fetch(rails, "POST", "/login/canvas", form={"pseudonym_session[unique_id]": d["email"], "pseudonym_session[password]": "Password1!"}, accept="text/html")
    assert st == 302, (st, d)
    return sc
def norm(res, d):
    st, h, sc, body = res
    h = dict(h)
    if "x-canvas-user-id" in h: h["x-canvas-user-id"] = "U"
    return st, h, sorted(sc), body
def probe(base, d, sc):
    """What the returned session holds: the flash on the login page, and where logging in goes."""
    _, _, sc2, body = fetch(rails, "GET", "/login/canvas", cookies=sc, accept="text/html")
    warned = "You must be logged in to access this page" in body
    ck = {**sc, **sc2}
    st, h, _, _ = fetch(rails, "POST", "/login/canvas", cookies=ck, form={"pseudonym_session[unique_id]": d["email"], "pseudonym_session[password]": "Password1!"}, accept="text/html")
    return warned, st, (h.get("location") or "").replace("127.0.0.1:3000", "H")
n = ok = 0
for label in ("voided by a later logout", "live session", "test header, cookie the logout wrote"):
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = s["sides"][side]
        if label == "live session":
            time.sleep(1.1)  # clear of the previous case's logout second
        if label == "login right after a logout":
            time.sleep(1.1)
            other = login(d)
            t0 = time.time()
            fetch(rails, "DELETE", "/logout", cookies=other, accept="text/html")
        old = login(d)
        if label == "voided by a later logout":
            time.sleep(1.1)
            other = login(d)
            st, _, _, _ = fetch(rails, "DELETE", "/logout", cookies=other, accept="text/html")
            assert st == 302, (st, d)
        import base64, struct, urllib.parse as up
        raw = up.unquote(old["_normandy_session"]).split(".")[-1]
        ts = struct.unpack(">I", base64.b64decode(raw + "=" * (-len(raw) % 4))[:4])[0]
        pid = None
        if label == "test header, cookie the logout wrote":
            # selenium's login is the test header; logout's fresh cookie carries the logout's second
            time.sleep(1.1)
            other = login(d)
            _, _, old, _ = fetch(rails, "DELETE", "/logout", cookies=other, accept="text/html")
            pid = d["pid"]
        r = fetch(base, "GET", "/file_session/clear", cookies=old, pid=pid)
        if label == "login right after a logout":
            # Rails voids it when Time.at(ts) < last_logged_out, i.e. the logout landed in the cookie's second
            if int(t0) == ts:
                print("EXPECT", side, "302", "OK" if r[0] == 302 else "WRONG", r[0])
        res[side] = (norm(r, d), probe(base, d, r[2]) if r[0] == 302 else None)
    if label == "login right after a logout":
        continue  # which second each side's logout lands in differs; EXPECT lines check each side
    n += 1; same = res["a"] == res["b"]; ok += same
    print("SAME" if same else "DIFF", label, res["a"][0][0], res["b"][0][0], "" if same else f"\n  {res['a']}\n  {res['b']}")
print(f"{ok}/{n} identical")
