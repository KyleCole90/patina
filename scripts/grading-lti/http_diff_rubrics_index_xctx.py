#!/usr/bin/env python3
"""Gate 1: legacy GET /courses/:id/rubrics listing an account rubric."""
import json, re, sys, urllib.error, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "text/html",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Pseudonym": str(s[who + "_p"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/courses/{s['course_id']}/rubrics", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode()
    m = re.search(r'<div id="rubrics" class="raw_listing">.*?</ul>', b, re.S)
    return r.status, re.sub(r"\s+", " ", m.group(0)) if m else None


same = 0
cases = ["teacher", "admin"]
for who in cases:
    a, b = send(rails, who), send(rust, who)
    if a != b:
        print(f"DIFF {who}\n  rails {a}\n  rust  {b}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
