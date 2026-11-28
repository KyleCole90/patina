#!/usr/bin/env python3
"""Wave 12 Gate 1: PUT /api/v1/accounts/:id account[parent_account_id] refusals, Rails vs Rust.
None of these cases moves an account, so both sides see the same DB state."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
P = S["pseudonyms"]

def put(base, acct, who, payload):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": "0", "Content-Type": "application/json"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    try: r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/accounts/{acct}", data=json.dumps(payload).encode(), headers=h, method="PUT"), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except ValueError: pass
    return r.status, body

CASES = [("admin", S["root"], {"account": {"parent_account_id": S["sub"]}}),
         ("subadmin", S["sub"], {"account": {"parent_account_id": S["a2"]}}),
         ("a1admin", S["sub"], {"account": {"parent_account_id": S["a2"]}}),
         ("admin", S["sub"], {"account": {"parent_account_id": S["gone"]}}),
         ("admin", S["sub"], {"account": {"parent_account_id": S["a3"]}}),
         ("admin", S["sub"], {"account": {"parent_account_id": "sis_account_id:nope"}}),
         ("admin", S["sub"], {"account": {"parent_account_id": S["root"]}}),
         ("admin", S["root"], {"account": {"parent_account_id": S["sub"], "sis_account_id": "x"}})]
same = 0
for who, acct, payload in CASES:
    a, b = put(rails, acct, who, payload), put(rust, acct, who, payload)
    ok = a == b; same += ok
    print(("SAME " if ok else "DIFF ") + f"{who} {acct} {payload}: {a[0]}/{b[0]}")
    if not ok: print(f"  rails={json.dumps(a)[:1200]}\n  rust ={json.dumps(b)[:1200]}")
print(f"{same}/{len(CASES)} identical")
