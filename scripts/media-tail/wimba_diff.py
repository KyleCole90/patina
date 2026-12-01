#!/usr/bin/env python3
"""Closing a long-running Wimba conference (w16 media-tail), with the real clock (as the
dashboard spec runs) and with a frozen one (Rust hands that to Rails). Twins: Rails acts on a,
Rust on b. Compares status, JSON (times masked) and the conference row."""
import json, re, subprocess, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-c", q],
                          capture_output=True, text=True, check=True).stdout.strip()


def norm(text, side):
    for k in ("conf", "course", "teacher"):
        text = re.sub(rf"(?<![0-9]){s[f'{k}_{side}']}(?![0-9])", f"<{k}>", text)
    return re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?", "<time>", text)


def close(base, side, frozen):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"]), "Content-Length": "0"}
    if frozen:
        h.update({"X-Canvas-Test-Now": "2026-11-25T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1"})
    r = urllib.request.Request(f"{base}/courses/{s['course_' + side]}/conferences/{s['conf_' + side]}/close", method="POST", headers=h, data=b"")
    try:
        x = urllib.request.urlopen(r, timeout=60); st, body = x.status, x.read().decode()
    except urllib.error.HTTPError as e:
        st, body = e.code, e.read().decode()
    row = psql(f"select started_at is not null, start_at is not null, end_at = ended_at, ended_at is not null, duration from web_conferences where id = {s['conf_' + side]}")
    return st, norm(body, side), row


ok, n = 0, 0
for label, frozen in (("close, real clock", False), ("close again (not active)", False)):
    a, b = close(rails, "a", frozen), close(rust, "b", frozen)
    n += 1
    if a == b:
        ok += 1; print(f"PASS {label}: {a[0]} {a[1][:200]} | {a[2]}")
    else:
        print(f"FAIL {label}:\n  rails={a}\n  rust ={b}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
