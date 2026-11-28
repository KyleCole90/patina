#!/usr/bin/env python3
"""Gate 1: files api_show for an assessment question attachment."""
import json, re, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def get(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[f"{who}_p"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, re.sub(r'"(uuid|updated_at|created_at|modified_at)":"[^"]*"|verifier=[A-Za-z0-9]+', "", r.read().decode())
p = f"/api/v1/files/{s['att']}?include[]=enhanced_preview_url"
cases = [("teacher reads", p, "teacher"), ("student refused", p, "student"), ("outsider refused", p, "outsider")]
same = 0
for label, path, who in cases:
    a, b = get(rails, path, who), get(rust, path, who)
    ok = a == b
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[1][:150]}" + ("" if ok else f"\n  rust {b[0]} {b[1][:400]}\n  rails {a[1][:400]}"))
print(f"{same}/{len(cases)} identical")
