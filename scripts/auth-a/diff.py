#!/usr/bin/env python3
"""auth-a gate 1. Args: rails rust setup.json mode (plain|forced)
GET user_generated_tokens for self, an admin, an outsider and logged out.
forced: access_tokens renamed (forced.sql), so the list query raises;
error_report_id is masked (the ids differ by construction)."""
import json, sys, urllib.request, urllib.error
rails, rust, setup, mode = sys.argv[1:5]
S = json.load(open(setup))
def send(base, pid, path):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(base + path, headers=h)
    try:
        with urllib.request.urlopen(req, timeout=60) as r: return r.status, r.read().decode(), r.headers
    except urllib.error.HTTPError as e: return e.code, e.read().decode(), e.headers
u = S["user_id"]
cases = [(f"{who} {p}", pid, p) for who, pid in
         [("self", S["user_pid"]), ("admin", S["admin_pid"]), ("outsider", S["outsider_pid"]), ("logged out", "")]
         for p in ([f"/api/v1/users/{u}/user_generated_tokens"] + (["/api/v1/users/self/user_generated_tokens"] if who == "self" else []))]
def norm(b):
    try: j = json.loads(b)
    except Exception: return b
    if isinstance(j, dict) and "error_report_id" in j: j["error_report_id"] = "<id>"
    return j
ok = bad = 0
for label, pid, path in cases:
    rs, rb, _ = send(rails, pid, path)
    us, ub, uh = send(rust, pid, path)
    print("RID", uh.get("X-Request-Context-Id"))
    if rs != us or norm(rb) != norm(ub):
        bad += 1; print(f"DIFF {label}: {rs} vs {us}\n  rails {rb[:300]}\n  rust  {ub[:300]}")
    else:
        ok += 1; print(f"OK   {label} ({rs}) {rb[:120]}")
print(f"SUMMARY {mode}: {ok}/{ok + bad} identical")
