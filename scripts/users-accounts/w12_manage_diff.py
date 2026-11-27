#!/usr/bin/env python3
"""Wave 12 Gate 1: users#manageable_courses verbose start_at/end_at, Rails vs Rust, same DB state."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
P, U, C = S["pseudonyms"], S["users"], S["current"]

def get(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except ValueError: pass
    return r.status, body

CASES = [("utc", f"/users/{U['utc']}/manageable_courses?current_course_id={C}&include%5B%5D=concluded"),
         ("utc", f"/users/{U['utc']}/manageable_courses?current_course_id={C}&term=date+adjust&include=concluded"),
         ("den", f"/users/{U['den']}/manageable_courses?current_course_id={C}&include=concluded"),
         ("utc", f"/users/{U['utc']}/manageable_courses.json?term=Course"),
         ("other", f"/users/{U['utc']}/manageable_courses?include=concluded")]
same = 0
for who, path in CASES:
    a, b = get(rails, path, who), get(rust, path, who)
    ok = a == b; same += ok
    print(("SAME " if ok else "DIFF ") + f"{who} {path}: {a[0]}/{b[0]}")
    if not ok: print(f"  rails={json.dumps(a)[:2000]}\n  rust ={json.dumps(b)[:2000]}")
print(f"{same}/{len(CASES)} identical")
