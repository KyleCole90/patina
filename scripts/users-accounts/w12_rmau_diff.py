#!/usr/bin/env python3
"""Wave 12 Gate 1: DELETE /accounts/:id/account_users/:id (accounts#remove_account_user), one side per run."""
import json, sys, urllib.error, urllib.parse, urllib.request

base = sys.argv[1].rstrip("/")
S = json.load(open(sys.argv[2]))
P, A, AU = S["pseudonyms"], S["root"], S["au"]

def call(method, path, who, accept, form=None):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(P[who])}
    if "json" in accept: h["X-Requested-With"] = "XMLHttpRequest"
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    try: r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try:
        body = json.loads(body)
        au = body.get("account_user") if isinstance(body, dict) else None
        if au:
            au.update({k: "T" for k in ("created_at", "updated_at")})
            au.update({k: "ID" for k in ("id", "account_id", "user_id", "role_id", "root_account_id")})
    except ValueError: body = body[:80] if r.status != 302 else ""
    return r.status, (r.headers.get("location") or "").replace(str(A), "A"), body

J = "application/json, text/javascript, */*; q=0.01"
out = [("student refused", call("DELETE", f"/accounts/{A}/account_users/{AU[0]}", "student", J)),
       ("admin json delete", call("DELETE", f"/accounts/{A}/account_users/{AU[0]}", "admin", J)),
       ("admin json delete again", call("DELETE", f"/accounts/{A}/account_users/{AU[0]}", "admin", J)),
       ("admin html post delete", call("POST", f"/accounts/{A}/account_users/{AU[1]}", "admin", "text/html", {"_method": "delete"})),
       ("admin missing", call("DELETE", f"/accounts/{A}/account_users/999999", "admin", J))]
print(json.dumps([{"case": c, "result": r} for c, r in out]))
