#!/usr/bin/env python3
"""Gate 1: GET accounts/:id/users?include_deleted_users=true (users_api_spec "shows deleted users").
a=Rails, b=Rust; error_report_id masked, rows compared by idu_rows.sh."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def fetch(base, path, pid):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "User-Agent": "gate1", "X-Canvas-Test-Pseudonym": str(pid)}
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode()
    return r.status, re.sub(r'"error_report_id":\d+', '"error_report_id":N', re.sub(r"\b\d{4,}\b", "N", b))
cases = [("include_deleted_users", "?include_deleted_users=true"), ("with search_term", "?include_deleted_users=true&search_term=deleted")]
n = ok = 0
for label, q in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = s["sides"][side]
        res[side] = fetch(base, f"/api/v1/accounts/{d['acct']}/users{q}", d["ap"])
    n += 1; same = res["a"] == res["b"]; ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0], "" if same else f"\n  {res['a'][1][:500]}\n  {res['b'][1][:500]}")
print(f"{ok}/{n} identical")
for side in "ab": print("IDS", side, s["sides"][side]["user"], s["sides"][side]["acct"])
