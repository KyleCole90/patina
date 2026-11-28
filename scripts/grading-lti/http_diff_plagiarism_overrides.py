#!/usr/bin/env python3
"""Gate 1: GET /api/lti/assignments/:id?user_id= with assignment overrides."""
import json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, path):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "Authorization": "Bearer " + s["jwt"]}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


cases = []
for a in s["asgs"]:
    for uid in (s["student"], s["other"]):
        cases.append(f"/api/lti/assignments/{a}?user_id={uid}")
    cases.append(f"/api/lti/assignments/{a}")
same = 0
for p in cases:
    a, b = send(rails, p), send(rust, p)
    if a != b:
        print(f"DIFF {p}\n  rails {a}\n  rust  {b}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
