#!/usr/bin/env python3
"""Wave 12 Gate 1: users#update_avatar_image (PUT and POST _method=put), Rails vs Rust.
Each side runs on a fresh setup, so ids and timestamps are normalized."""
import json, re, sys, urllib.error, urllib.parse, urllib.request

base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
T, P = S["targets"], S["pseudonyms"]
CASES = [
    ("admin", "POST", T[0], {"_method": "put", "avatar[state]": "locked"}),
    ("admin", "POST", T[1], {"_method": "put", "avatar[state]": "approved"}),
    ("teacher", "POST", T[2], {"_method": "put", "avatar[state]": "none"}),
    ("admin", "POST", T[3], {"_method": "put", "avatar[state]": "bogus"}),
    ("student", "POST", T[4], {"_method": "put", "avatar[state]": "locked"}),
    (None, "POST", T[4], {"_method": "put", "avatar[state]": "locked"}),
    ("admin", "POST", 999999999, {"_method": "put", "avatar[state]": "locked"}),
    ("admin", "PUT", T[5], {"avatar[state]": "re_reported"}),
    ("admin", "POST", T[6], {"_method": "put", "avatar[state]": "locked"}),
]
out = []
for who, meth, uid, form in CASES:
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*; q=0.01",
         "X-Requested-With": "XMLHttpRequest", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    req = urllib.request.Request(f"{base}/images/users/{uid}", data=urllib.parse.urlencode(form).encode(), headers=h, method=meth)
    try: r = urllib.request.urlopen(req, timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try:
        j = json.loads(body)
        if isinstance(j, dict):
            for k in list(j):
                if k.endswith("_at") and j[k]: j[k] = "T"
                if k in ("id", "lti_id", "root_account_ids"): j[k] = "X"
        body = json.dumps(j, sort_keys=True)
    except ValueError: pass
    out.append({"case": f"{who} {meth} t{T.index(uid) if uid in T else 'missing'} {form.get('avatar[state]')}",
                "status": r.status, "ctype": (r.headers.get("content-type") or "").split(";")[0], "body": body})
print(json.dumps(out))
