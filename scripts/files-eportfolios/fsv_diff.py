#!/usr/bin/env python3
"""file_session/clear with a real session cookie: before and after the user
logs out elsewhere (last_logged_out set by fsv_logout.rb via docker exec)."""
import http.cookiejar, json, re, subprocess, sys, urllib.parse, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
def login(base):
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect())
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    page = op.open(urllib.request.Request(base + "/login/canvas", headers=h)).read().decode()
    tok = urllib.parse.unquote(next(c.value for c in jar if c.name == "_csrf_token"))
    data = urllib.parse.urlencode({"authenticity_token": tok, "pseudonym_session[unique_id]": s["login"], "pseudonym_session[password]": s["password"]}).encode()
    try: op.open(urllib.request.Request(base + "/login/canvas", data=data, headers=h))
    except urllib.error.HTTPError as e: assert e.code == 302, e.code
    return "; ".join(f"{c.name}={c.value}" for c in jar)
def clear(base, cookie):
    try:
        r = urllib.request.build_opener(NoRedirect()).open(urllib.request.Request(base + "/file_session/clear", headers={"Host": "127.0.0.1:3000", "Cookie": cookie, "Accept": "image/*"}))
        return r.status, r.headers.get("location"), r.read()[:20]
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("location"), b""
cookie = login(rails)
print("live session:", "rails", clear(rails, cookie), "rust", clear(rust, cookie))
subprocess.run(sys.argv[4:], check=True, capture_output=True)
a, b = clear(rails, cookie), clear(rust, cookie)
print("after logout:", "rails", a, "rust", b)
ok = a[0] == b[0] and a[1] == b[1]
print(f"\nResult: {1 if ok else 0}/1 identical")
sys.exit(0 if ok else 1)
