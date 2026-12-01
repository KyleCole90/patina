#!/usr/bin/env python3
"""Gate 1 for course_paces#api_show (GET /api/v1/courses/:id/course_pacing/:id).
One seed (rust/scripts/pacing/seed.rb), the same requests to each server, then a dump of the progresses rows load_and_run_progress may
touch. Usage: pacing_show_diff.py RAILS_URL RUST_URL SEED_CMD DB_NAME"""
import json, subprocess, sys, urllib.error, urllib.request

rails, rust, seed_cmd, db = sys.argv[1:5]
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

def seed():
    return json.loads(subprocess.check_output(seed_cmd, shell=True, text=True).strip().splitlines()[-1])

def req(base, s, path, who, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z", "X-Canvas-Test-Time-Frozen": "1",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]), "X-Canvas-Test-Forgery": "0"}
    if who: h["Authorization"] = "Bearer " + s[who + "_token"]
    h.update(extra or {})
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e: r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def cases(s):
    p = lambda c, id: f"/api/v1/courses/{c}/course_pacing/{id}"
    out = []
    for k in ["c1_primary_pace", "c1_sec_pace", "c1_empty_sec_pace", "c1_user_pace"]:
        out += [("teacher", p(s["c1"], s[k]), None), ("student", p(s["c1"], s[k]), None), (None, p(s["c1"], s[k]), None)]
        out.append(("teacher", p(s["c1"], s[k]), {"Accept": "application/json+canvas-string-ids"}))
    out += [("teacher", p(s["c4_draft"], s["c4_draft_pace"]), None),
            ("teacher", p(s["c2"], s["c1_primary_pace"]), None),       # pace of another course
            ("teacher", p(s["c1"], 999999), None),
            ("teacher", p(999999, s["c1_primary_pace"]), None),
            ("teacher", p(s["c3_disabled"], 1), None),
            ("student", p(s["c1"], 999999), None),
            ("teacher", p(s["c1"], "abc"), None)]
    return out

S = seed()
def run(base):
    s = S
    res = [(who, path, req(base, s, path, who, extra)) for who, path, extra in cases(s)]
    rows = subprocess.check_output(["docker", "compose", "exec", "-T", "postgres", "psql", "-U", "postgres", "-d", db, "-tA", "-c",
        "SELECT count(*), string_agg(workflow_state || ':' || tag, ',' ORDER BY id) FROM progresses WHERE context_type = 'CoursePace'"], text=True)
    return res, rows.strip()

a, adb = run(rails)
b, bdb = run(rust)
same = 0
for (who, path, ra), (_, _, rb) in zip(a, b):
    probs = [f"status {ra[0]} vs {rb[0]}"] if ra[0] != rb[0] else []
    probs += [f"{h}: {ra[1].get(h)!r} vs {rb[1].get(h)!r}" for h in HEADERS if ra[1].get(h) != rb[1].get(h)]
    if ra[2] != rb[2]:
        try: ja, jb = json.loads(ra[2]), json.loads(rb[2])
        except ValueError: ja, jb = ra[2][:300], rb[2][:300]
        if ja != jb: probs.append(f"body\n  rails {str(ja)[:600]}\n  rust  {str(jb)[:600]}")
    if probs: print(f"DIFF {who} {path} {ra[0]}: " + "; ".join(probs))
    else: same += 1
print(f"progress rows: rails {adb!r} rust {bdb!r} {'same' if adb == bdb else 'DIFF'}")
print(f"{same} of {len(a)} identical")
