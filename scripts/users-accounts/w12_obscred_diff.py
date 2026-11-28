#!/usr/bin/env python3
"""Wave 12 Gate 1: POST /api/v1/users/:id/observees with observee[unique_id]/[password] (one side per run)."""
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
    def norm(x):
        if isinstance(x, dict): return {k: ("T" if k.endswith("_at") and v else NAMES.get(v, v) if k == "id" else ["ROOT"] * len(v) if k == "observation_link_root_account_ids" else norm(v)) for k, v in x.items()}
        if isinstance(x, list): return [norm(v) for v in x]
        return x
    return r.status, norm(body)

par, stu = U["parent"], U["student"]
out = []
out.append(("bad password", call("POST", f"/api/v1/users/{par}/observees", "parent", {"observee[unique_id]": "child_smith@example.com", "observee[password]": "nope"})))
out.append(("unknown login", call("POST", f"/api/v1/users/{par}/observees", "parent", {"observee[unique_id]": "nobody@example.com", "observee[password]": "asdfasdf"})))
out.append(("parent adds child", call("POST", f"/api/v1/users/{par}/observees", "parent", {"observee[unique_id]": "CHILD_SMITH@example.com", "observee[password]": "asdfasdf"})))
out.append(("parent adds child again", call("POST", f"/api/v1/users/{par}/observees", "parent", {"observee[unique_id]": "child_smith@example.com", "observee[password]": "asdfasdf"})))
out.append(("admin adds other child", call("POST", f"/api/v1/users/{par}/observees", "admin", {"observee[unique_id]": "other_child@example.com", "observee[password]": "asdfasdf"})))
out.append(("student observes self", call("POST", f"/api/v1/users/{stu}/observees", "student", {"observee[unique_id]": "child_smith@example.com", "observee[password]": "asdfasdf"})))
out.append(("observees list", call("GET", f"/api/v1/users/{par}/observees", "parent")))
print(json.dumps([{"case": c, "result": r} for c, r in out]))
