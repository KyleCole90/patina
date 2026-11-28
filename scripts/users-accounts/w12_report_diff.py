#!/usr/bin/env python3
"""Wave 12 Gate 1: POST /images/users/:id/report (one side per run; uses w12_avatar_setup.rb).
The resulting avatar_state is read back with a no-op PUT avatar[state]=bogus."""
import json, sys, urllib.error, urllib.parse, urllib.request

base = sys.argv[1].rstrip("/")
S = json.load(open(sys.argv[2]))
T, P = S["targets"], S["pseudonyms"]

def call(method, path, who=None, form=None, cookie=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "Content-Type": "application/x-www-form-urlencoded"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    if cookie: h["Cookie"] = cookie
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form or {}).encode(), headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    sc = r.headers.get_all("Set-Cookie") or []
    return r.status, r.read().decode(), [c.split(";")[0] for c in sc if c.startswith("_normandy_session") or c.startswith("canvas_session")]

def state(uid):
    st, body, _ = call("PUT", f"/images/users/{uid}", "admin", {"avatar[state]": "bogus"})
    return json.loads(body).get("avatar_state")

out = []
st, body, cookies = call("POST", f"/images/users/{T[1]}/report", "student")
out.append({"case": "student reports approved", "status": st, "body": body, "set_cookie": bool(cookies), "state": state(T[1])})
st2, body2, c2 = call("POST", f"/images/users/{T[0]}/report", "student")
out.append({"case": "student reports submitted", "status": st2, "body": body2, "set_cookie": bool(c2), "state": state(T[0])})
st3, body3, c3 = call("POST", f"/images/users/{T[2]}/report")
out.append({"case": "anon reports submitted", "status": st3, "body": body3, "set_cookie": bool(c3), "state": state(T[2])})
# same session again: no second report, so a locked state stays locked
call("PUT", f"/images/users/{T[1]}", "admin", {"avatar[state]": "locked"})
st4, body4, c4 = call("POST", f"/images/users/{T[1]}/report", "student", cookie=cookies[0] if cookies else None)
out.append({"case": "same session again", "status": st4, "body": body4, "set_cookie": bool(c4), "state": state(T[1])})
st5, body5, c5 = call("POST", f"/images/users/{T[1]}/report", "student")
out.append({"case": "new session locked", "status": st5, "body": body5, "set_cookie": bool(c5), "state": state(T[1])})
print(json.dumps(out))
