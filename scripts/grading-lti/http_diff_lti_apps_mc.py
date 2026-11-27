#!/usr/bin/env python3
"""Gate 1 for GET /api/v1/courses/:id/lti_apps in blueprint master and child courses."""
import json, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"])}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("link"), r.read()


cases = []
for cid in (s["master_id"], s["child_id"]):
    for who in ("admin", "student"):
        cases.append((f"/api/v1/courses/{cid}/lti_apps", who))
    cases.append((f"/api/v1/courses/{cid}/lti_apps?per_page=50", "admin"))
same = 0
for path, who in cases:
    a, b = send(rails, path, who), send(rust, path, who)
    ja = (a[0], a[1], json.loads(a[2] or b"null"))
    jb = (b[0], b[1], json.loads(b[2] or b"null"))
    if ja != jb:
        print(f"DIFF {path} {who}\n  rails {json.dumps(ja)[:1500]}\n  rust  {json.dumps(jb)[:1500]}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
