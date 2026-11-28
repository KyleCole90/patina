#!/usr/bin/env python3
"""Wave 12 Gate 1: PUT /api/v1/users/:id user[avatar] and user[event] (one side per run)."""
import json, sys, urllib.error, urllib.parse, urllib.request

base = sys.argv[1].rstrip("/")
S = json.load(open(sys.argv[2]))
P, U = S["pseudonyms"], S["users"]
NAMES = {v: k for k, v in U.items()}

def call(method, path, who, form=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(P[who])}
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except ValueError: pass
    return r.status, body

def norm(x):
    if isinstance(x, dict): return {k: ("T" if k.endswith("_at") and v else NAMES.get(v, "ID") if k in ("id", "user_id", "account_id") else norm(v)) for k, v in x.items()}
    if isinstance(x, list): return [norm(v) for v in x]
    if isinstance(x, str):
        for k, v in U.items(): x = x.replace(f"/{v}", f"/{k}").replace(f"{v}-", f"{k}-")
    return x

def put(who, uid, form):
    st, body = call("PUT", f"/api/v1/users/{uid}", who, form)
    if isinstance(body, dict): body = {k: v for k, v in body.items() if k in ("avatar_url", "avatar_state", "name", "email", "errors", "status")}
    return st, norm(body)

out = []
s1, s2, lk = U["s1"], U["s2"], U["locked"]
out.append(("admin external url", put("admin", s1, {"user[avatar][url]": "https://foo.instructure.com/a.png"})))
out.append(("admin gravatar url", put("admin", s2, {"user[avatar][url]": "http://www.gravatar.com/avatar/abc"})))
out.append(("admin other url", put("admin", s1, {"user[avatar][url]": "http://evil.example.com/x.png"})))
out.append(("admin state only", put("admin", s2, {"user[avatar][state]": "locked"})))
out.append(("admin url on locked", put("admin", lk, {"user[avatar][url]": "https://bar.instructure.com/b.png"})))
out.append(("self url", put("s1", "self", {"user[avatar][url]": "https://self.instructure.com/s.png"})))
st, avatars = call("GET", f"/api/v1/users/self/avatars", "s1")
tok = next((a["token"] for a in avatars if a.get("type") == "gravatar"), None) if isinstance(avatars, list) else None
out.append(("avatars list", (st, [(a.get("type"), bool(a.get("token"))) for a in avatars] if isinstance(avatars, list) else avatars)))
out.append(("self token", put("s1", "self", {"user[avatar][token]": tok or "missing"})))
out.append(("unregistered avatars list", (lambda r: (r[0], r[1] if not isinstance(r[1], list) else "list"))(call("GET", "/api/v1/users/self/avatars", "pre"))))
out.append(("self bad token", put("s1", "self", {"user[avatar][token]": "nope"})))
out.append(("other student avatar", put("s2", s1, {"user[avatar][url]": "https://x.instructure.com/z.png"})))
out.append(("admin suspend", put("admin", s1, {"user[event]": "suspend"})))
out.append(("logins after suspend", (lambda r: (r[0], sorted(x.get("workflow_state") for x in r[1]) if isinstance(r[1], list) else r[1]))(call("GET", f"/api/v1/users/{s1}/logins", "admin"))))
out.append(("admin unsuspend", put("admin", s1, {"user[event]": "unsuspend"})))
out.append(("logins after unsuspend", (lambda r: (r[0], sorted(x.get("workflow_state") for x in r[1]) if isinstance(r[1], list) else r[1]))(call("GET", f"/api/v1/users/{s1}/logins", "admin"))))
out.append(("student event", put("s2", "self", {"user[event]": "suspend"})))
def channels(uid):
    st, body = call("GET", f"/api/v1/users/{uid}/communication_channels", "admin")
    return st, [(c.get("address"), c.get("position"), c.get("workflow_state")) for c in body] if isinstance(body, list) else body
out.append(("admin new email", put("admin", s1, {"user[email]": "New.Email@example.com"})))
out.append(("channels after new", channels(s1)))
out.append(("admin existing email case", put("admin", s2, {"user[email]": "STUDENT_TWO@example.com"})))
out.append(("channels after case", channels(s2)))
out.append(("admin invalid email", put("admin", s1, {"user[name]": "New Name", "user[email]": "invalid@"})))
out.append(("admin name and email", put("admin", s1, {"user[name]": "Renamed One", "user[email]": "second@example.com"})))
out.append(("channels after second", channels(s1)))
out.append(("student email", put("s2", "self", {"user[email]": "mine@example.com"})))
print(json.dumps([{"case": c, "result": r} for c, r in out]))
