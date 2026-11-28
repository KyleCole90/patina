#!/usr/bin/env python3
"""Wave 12 Gate 1: users#merge_into and users#split, Rails vs Rust. Each side
runs on a fresh setup, so ids and random tokens are replaced by labels."""
import json, re, sys, urllib.error, urllib.request

base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
P, L = S["pseudonyms"], S["labels"]
CASES = [
    ("plain merge", "plain", "PUT", f"/api/v1/users/{S['u2']}/merge_into/{S['u1']}"),
    ("split unmerged", "admin", "POST", f"/api/v1/users/{S['u2']}/split/"),
    ("merge", "admin", "PUT", f"/api/v1/users/{S['u2']}/merge_into/{S['u1']}"),
    ("split", "admin", "POST", f"/api/v1/users/{S['u1']}/split/"),
    ("split again", "admin", "POST", f"/api/v1/users/{S['u1']}/split/"),
    ("merge cross accounts", "admin", "PUT", f"/api/v1/users/sis_user_id:user_sis_id_04/merge_into/accounts/{S['other']}/users/sis_user_id:user_sis_id_03"),
    ("split cross", "admin", "POST", f"/api/v1/users/{S['u3']}/split/"),
]
def norm(body):
    body = re.sub(r'"(\d{4}-\d\d-\d\dT[^"]+)"', '"T"', body)
    for k, v in L.items():
        body = body.replace(f'"{k}"', f'"{v}"').replace(f":{k},", f':"{v}",').replace(f":{k}}}", f':"{v}"}}')
    return body
import os
upto = int(os.environ.get("W12_UPTO", len(CASES)))
out = []
for label, who, meth, path in CASES[:upto]:
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "X-Canvas-Test-Pseudonym": str(P[who]), "Content-Type": "application/x-www-form-urlencoded"}
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"", headers=h, method=meth), timeout=60)
    except urllib.error.HTTPError as e: r = e
    out.append({"case": label, "status": r.status, "body": norm(r.read().decode())})
print(json.dumps(out))
