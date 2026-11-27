#!/usr/bin/env python3
"""Parity for discussion_topic sub_assignments on calendar_events, todo, missing_submissions.
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON NOW"""
import json, sys, urllib.error, urllib.request

rails, rust, fx, now = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]

def fetch(base, path, who):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw

def norm(obj):
    if isinstance(obj, list):
        return [norm(x) for x in obj]
    if isinstance(obj, dict):
        return {k: ("<secure_params>" if k == "secure_params" else norm(v)) for k, v in obj.items()}
    return obj

cid = fx["course_id"]
cases = [
    ("cal_sub_asg_teacher", "teacher", f"/api/v1/calendar_events?type=sub_assignment&context_codes[]=course_{cid}&all_events=true"),
    ("cal_sub_asg_student", "student", f"/api/v1/calendar_events?type=sub_assignment&context_codes[]=course_{cid}&all_events=true"),
    ("cal_sub_asg_outsider", "outsider", f"/api/v1/calendar_events?type=sub_assignment&context_codes[]=course_{cid}&all_events=true"),
    ("todo_student", "student", "/api/v1/users/self/todo"),
    ("missing_subs_student", "student", "/api/v1/users/self/missing_submissions"),
]

ok = 0
for name, who, path in cases:
    sx, bx = fetch(rails, path, who)
    sy, by = fetch(rust, path, who)
    nx, ny = norm(bx), norm(by)
    if sx == sy and nx == ny:
        ok += 1
    else:
        print(f"DIFF {name}: status {sx}/{sy}")
        print(f"  rails={json.dumps(nx, sort_keys=True)[:500]}")
        print(f"  rust ={json.dumps(ny, sort_keys=True)[:500]}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
