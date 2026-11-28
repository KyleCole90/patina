#!/usr/bin/env python3
"""Wave 12 Gate 1: UserList v1 (user_lists#create without v2) and
accounts#add_account_user, Rails vs Rust. Each side runs on a fresh setup,
so user, role and account_user ids are replaced by names (users the
requests create by NEW)."""
import json, re, sys, urllib.error, urllib.parse, urllib.request

base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
P, U, R, SUB = S["pseudonyms"], S["users"], S["root"], S["sub"]
LIST = 'alice@example.com, bob@example.com, bobby, SIS-C, nobody@example.com, "Ann Z" <ann@x.com>, no such login'
CASES = [
    ("admin", f"/accounts/{R}/user_lists.json", {"user_list": LIST}),
    ("admin", f"/accounts/{R}/user_lists.json", {"user_list": "alice@example.com, ALICE@example.com\nbobby;Bob@example.com"}),
    ("admin", f"/accounts/{SUB}/user_lists.json", {"user_list": "carol"}),
    ("teacher", f"/accounts/{R}/user_lists.json", {"user_list": "alice@example.com"}),
    ("admin", f"/accounts/{R}/account_users", {"user_list": "alice@example.com", "role_id": str(S["role"])}),
    ("admin", f"/accounts/{R}/account_users", {"user_list": "alice@example.com", "role_id": str(S["role"])}),
    ("admin", f"/accounts/{SUB}/account_users", {"user_list": "bobby"}),
    ("admin", f"/accounts/{R}/account_users", {"user_list": ""}),
    ("teacher", f"/accounts/{R}/account_users", {"user_list": "carol"}),
    (None, f"/accounts/{R}/account_users", {"user_list": "carol"}),
    ("admin", f"/accounts/{R}/account_users", {"user_list": '"New Bie" <newbie@example.com>'}),
    ("admin", f"/accounts/{SUB}/account_users", {"user_list": "solo@example.com"}),
    ("teacher", f"/accounts/{R}/account_users", {"user_list": "sneaky@example.com"}),
]
names = {str(v): k for k, v in U.items()}
names[str(S["role"])] = "role"
out = []
for who, path, form in CASES:
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*; q=0.01",
         "X-Requested-With": "XMLHttpRequest", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try: r = urllib.request.urlopen(req, timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    body = re.sub(r'"(user_id|role_id)":(\d+)', lambda m: f'"{m[1]}":"{names.get(m[2], "NEW")}"', body)
    body = re.sub(r'"id":\d+', '"id":"AUID"', body)
    out.append({"case": f"{who} {path.replace(str(R), 'root').replace(str(SUB), 'sub')} {form.get('user_list')!r} role={'role_id' in form}", "status": r.status,
                "ctype": (r.headers.get("content-type") or "").split(";")[0], "body": body})
print(json.dumps(out))
