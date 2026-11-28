#!/usr/bin/env python3
"""Wave 12 Gate 1: POST/DELETE /api/v1/accounts/:id/admins with a role no scoped user holds.
Prints one side's results; w12_admins_diff.sh runs it on a fresh setup per side and compares."""
import json, sys, urllib.error, urllib.parse, urllib.request

base = sys.argv[1].rstrip("/")
S = json.load(open(sys.argv[2]))
P, A = S["pseudonyms"], S["root"]

def req(method, path, who, form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode() if form else None, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except ValueError: pass
    return r.status, body

def norm(x):
    ids = {S["root"]: "ROOT", S["custom"]: "CUSTOM", S["target"]: "TARGET", S["held"]: "HELD"}
    if isinstance(x, dict): return {k: ("ID" if k == "id" and not isinstance(v, (dict, list)) and v not in ids else "T" if k == "created_at" else norm(v)) for k, v in x.items()}
    if isinstance(x, list): return [norm(v) for v in x]
    return ids.get(x, x) if isinstance(x, int) else x

CASES = [("limited", "POST", f"/api/v1/accounts/{A}/admins", {"user_id": S["target"], "role_id": S["custom"]}),
         ("limited", "DELETE", f"/api/v1/accounts/{A}/admins/{S['held']}?role_id={S['custom']}", None),
         ("admin", "POST", f"/api/v1/accounts/{A}/admins", {"user_id": S["target"], "role_id": S["custom"]}),
         ("admin", "DELETE", f"/api/v1/accounts/{A}/admins/{S['held']}?role_id={S['custom']}", None)]
out = []
for who, m, path, form in CASES:
    st, body = req(m, path, who, form)
    label = path.split('?')[0].replace(str(A), "A").replace(str(S["held"]), "HELD")
    out.append({"case": f"{who} {m} {label}", "status": st, "body": norm(body)})
print(json.dumps(out))
