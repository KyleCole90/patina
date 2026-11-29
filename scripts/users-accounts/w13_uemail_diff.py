#!/usr/bin/env python3
"""Wave 13 gate 1: PUT /api/v1/users/:id with an email EmailAddressValidator
rejects (users_api_spec "does not persist any changes")."""
import json, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
def req(form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(S["admin"]), "Content-Type": "application/x-www-form-urlencoded"}
    r = urllib.request.Request(f"{base}/api/v1/users/{S['stu']}", data=urllib.parse.urlencode(form).encode(), headers=h, method="PUT")
    try: r = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode()
    try: b = json.loads(b)
    except Exception: b = b[:300]
    if isinstance(b, dict):
        for k in ("id", "created_at", "updated_at"): b.pop(k, None)
    return [r.status, b]
cases = [("trailing at", {"user[name]": "New Name", "user[email]": "invalid@"}),
         ("no at", {"user[name]": "New Name", "user[email]": "invalid"}),
         ("leading at", {"user[email]": "@example.com"}),
         ("empty", {"user[email]": ""}),
         ("spaces", {"user[email]": "a b@example.com"})]
print(json.dumps([[n, req(f)] for n, f in cases]))
