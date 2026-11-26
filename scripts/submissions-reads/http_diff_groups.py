#!/usr/bin/env python3
"""Gate 1: assignment_groups with include[]=submission_comments/read_state
(K-5 grades), Rails vs Rust. read_state marks the submission read, so each
request runs on reset content participations. Usage: RAILS RUST SETUP_JSON DB"""
import json, subprocess, sys, urllib.request, urllib.error

rails, rust, s, db = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
users = ",".join(str(u) for u in s["users"])

def reset():
    sql = (f"DELETE FROM content_participations WHERE user_id IN ({users});"
           f"DELETE FROM content_participation_counts WHERE user_id IN ({users});")
    subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-qU", "postgres", "-d", db, "-c", sql],
                   check=True, stdout=subprocess.DEVNULL)

def get(base, path, tok):
    reset()
    h = {"Host": "www.example.com", "Authorization": "Bearer " + s[tok]}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    try:
        body = json.loads(body)
    except Exception:
        pass
    # observed_users submission arrays: Rails' submissions_hash has no ORDER BY
    for g in body if isinstance(body, list) else []:
        for a in g.get("assignments", []):
            if isinstance(a.get("submission"), list):
                a["submission"].sort(key=lambda x: x["id"])
    return r.status, r.headers.get("content-type"), r.headers.get("link"), body

c = s["course"]
k5 = "include%5B%5D=assignments&include%5B%5D=submission&include%5B%5D=read_state&include%5B%5D=submission_comments"
qs = [k5, k5 + "&include%5B%5D=observed_users", "include[]=assignments&include[]=submission&include[]=submission_comments",
      "include[]=assignments&include[]=submission&include[]=read_state", k5 + "&grading_period_id=0",
      k5 + "&exclude_response_fields[]=description"]
cases = [(tok, f"/api/v1/courses/{c}/assignment_groups?{q}")
         for tok in ["t1", "t2", "t3", "to", "teacher", "tx"] for q in qs]
cases.append(("t1", f"/api/v1/courses/{c}/assignment_groups/{s['g2']}?{k5}"))

same = 0
for tok, path in cases:
    a, b = get(rails, path, tok), get(rust, path, tok)
    if a == b:
        same += 1
    else:
        print("DIFF", tok, path)
        print("  rails", a[0], a[2], json.dumps(a[3])[:2500])
        print("  rust ", b[0], b[2], json.dumps(b[3])[:2500])
print(f"{same} of {len(cases)} identical")
