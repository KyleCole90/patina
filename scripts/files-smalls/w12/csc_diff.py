#!/usr/bin/env python3
"""Gate 1: POST /api/v1/users/self/content_shares, Rails on side a, Rust on side b."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def post(base, side, body):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[side]["sender_p"])}
    r = urllib.request.Request(base + "/api/v1/users/self/content_shares", data=urllib.parse.urlencode(body).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(r, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_14", "-Atc", q], capture_output=True, text=True).stdout.strip()
def norm(side, t):
    m = {str(v): f"<{k}>" for k, v in s[side].items() if isinstance(v, int)}
    t = re.sub(r'"(created_at|updated_at)":"[^"]*"', '"\\1":"<t>"', t)
    t = re.sub(r"\b\d+\b", lambda x: m.get(x.group(0), "<n>"), t)
    t = re.sub(r"\"anonymous_id\":\"[0-9a-z]+\"", "\"anonymous_id\":\"<anon>\"", t)
    return t.replace("CSC a", "CSC X").replace("CSC b", "CSC X")
def shares(side):
    return psql(f"select type, read_state, name, (sender_id is not null), (root_account_id is not null) from content_shares where content_export_id in (select id from content_exports where user_id={s[side]['sender']}) order by type, user_id")
cases = [
    ("share assignment", lambda side: {"content_type": "assignment", "content_id": s[side]["assignment"], "receiver_ids[]": s[side]["recv"]}),
    ("share page", lambda side: {"content_type": "page", "content_id": s[side]["page"], "receiver_ids[]": s[side]["recv"]}),
    ("share module", lambda side: {"content_type": "module", "content_id": s[side]["module"], "receiver_ids[]": s[side]["recv"]}),
    ("bad type", lambda side: {"content_type": "course", "content_id": 1, "receiver_ids[]": s[side]["recv"]}),
    ("missing content", lambda side: {"content_type": "assignment", "content_id": 999999999, "receiver_ids[]": s[side]["recv"]}),
    ("no receivers found", lambda side: {"content_type": "assignment", "content_id": s[side]["assignment"], "receiver_ids[]": 999999999}),
    ("no content", lambda side: {"receiver_ids[]": s[side]["recv"]}),
]
same = 0
for label, body in cases:
    a = post(rails, "a", body("a"))
    b = post(rust, "b", body("b"))
    ok = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    same += ok
    print(("SAME " if ok else "DIFF ") + f"{label}: {a[0]} {a[1][:120]}" + ("" if ok else f"\n  rust {b[0]} {norm('b', b[1])[:500]}\n  rails {norm('a', a[1])[:500]}"))
ra, rb = shares("a"), shares("b")
print("share rows", "SAME" if ra == rb else f"DIFF\n{ra}\n--\n{rb}")
ea = psql(f"select export_type, workflow_state, settings from content_exports where user_id={s['a']['sender']} order by id")
eb = psql(f"select export_type, workflow_state, settings from content_exports where user_id={s['b']['sender']} order by id")
na = re.sub(r"\b\d+\b", "<n>", ea); nb = re.sub(r"\b\d+\b", "<n>", eb)
print("export rows", "SAME" if na == nb else f"DIFF\n{ea}\n--\n{eb}")
print(f"{same}/{len(cases)} identical")
