#!/usr/bin/env python3
"""Gate 1: GET /api/v1/accounts/:id/lti_registrations with nothing to list."""
import json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Link"), r.read().decode()


a = s["root_id"]
cases = [(f"/api/v1/accounts/{a}/lti_registrations?query=&sort=installed&dir=desc&page=1&per_page=15", "admin"),
         (f"/api/v1/accounts/{a}/lti_registrations", "admin"),
         (f"/api/v1/accounts/{a}/lti_registrations?page=3&per_page=5&dir=asc", "admin"),
         (f"/api/v1/accounts/{a}/lti_registrations", "teacher")]
same = 0
for p, who in cases:
    x, y = send(rails, p, who), send(rust, p, who)
    if x != y:
        print(f"DIFF {p} {who}\n  rails {x}\n  rust  {y}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
