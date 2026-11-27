#!/usr/bin/env python3
"""Wave 12 Gate 1: account report JSON with attachments (GETs), Rails vs Rust, same DB state."""
import json, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
P, A, R = S["pseudonyms"], S["root"], S["reports"]

def get(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except ValueError: pass
    return r.status, r.headers.get("link"), body

def strip_runtime(x):
    # with no ended_at, run_time is now - start, so it moves between the two requests
    if isinstance(x, dict): return {k: ("T" if k == "run_time" and x.get("ended_at") is None else strip_runtime(v)) for k, v in x.items()}
    if isinstance(x, list): return [strip_runtime(v) for v in x]
    return x

CASES = [("admin", f"/api/v1/accounts/{A}/reports"),
         ("admin", f"/api/v1/accounts/{A}/reports/student_assignment_outcome_map_csv"),
         ("admin", f"/api/v1/accounts/{A}/reports/student_assignment_outcome_map_csv?per_page=1"),
         ("admin", f"/api/v1/accounts/{A}/reports/student_assignment_outcome_map_csv/{R[0]}"),
         ("admin", f"/api/v1/accounts/{A}/reports/grade_export_csv/{R[2]}"),
         ("student", f"/api/v1/accounts/{A}/reports/grade_export_csv/{R[2]}"),
         (None, f"/api/v1/accounts/{A}/reports")]
same = 0
for who, path in CASES:
    a, b = get(rails, path, who), get(rust, path, who)
    a, b = (a[0], a[1], strip_runtime(a[2])), (b[0], b[1], strip_runtime(b[2]))
    ok = a == b; same += ok
    print(("SAME " if ok else "DIFF ") + f"{who} {path}: {a[0]}/{b[0]}")
    if not ok: print(f"  rails={json.dumps(a)[:2500]}\n  rust ={json.dumps(b)[:2500]}")
print(f"{same}/{len(CASES)} identical")
