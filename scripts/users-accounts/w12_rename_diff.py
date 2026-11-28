#!/usr/bin/env python3
"""Wave 12 Gate 1: PUT /api/v1/users/:id user[name] without sortable_name (one side per run)."""
import json, sys, urllib.error, urllib.parse, urllib.request

base = sys.argv[1].rstrip("/")
S = json.load(open(sys.argv[2]))
P, U = S["pseudonyms"], S["users"]

def put(path, form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(P["admin"])}
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="PUT"), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try:
        body = json.loads(body)
        body = {k: v for k, v in body.items() if k in ("name", "sortable_name", "short_name")} if isinstance(body, dict) else body
    except ValueError: pass
    return r.status, body

CASES = [(U[0], "Jane Doe"), (U[1], "Bob Smith"), (U[2], "Ann Marie Lee"), (U[3], "Sam Ray Sr"), (U[0], "Jane Doe")]
out = [{"case": f"user{U.index(u)} -> {n}", **dict(zip(("status", "body"), put(f"/api/v1/users/{u}", {"user[name]": n})))} for u, n in CASES]
print(json.dumps(out))
