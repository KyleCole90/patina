#!/usr/bin/env python3
"""Turnitin resubmit extended parity: online_upload, VeriCite, and LTI outcome_response."""
import json, re, subprocess, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
NOW = "2026-11-25T12:00:00Z"


def psql(q):
    return subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "canvas_test_4", "-At", "-c", q],
        capture_output=True, text=True, check=True,
    ).stdout.strip()


def norm(text, side):
    for k in ("sub_up", "sub_lti", "asg_up", "asg_lti", "pdf", "png", "tool", "student", "course"):
        text = re.sub(rf"(?<![0-9]){s[f'{k}_{side}']}(?![0-9])", f"<{k}>", text)
    return text


def resubmit(base, kind, side):
    h = {
        "Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest",
        "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"]), "Content-Type": "application/x-www-form-urlencoded",
    }
    n = int(psql("select coalesce(max(id),0) from delayed_jobs"))
    url = f"{base}/courses/{s['course_' + side]}/assignments/{s[f'asg_{kind}_{side}']}/submissions/{s['student_' + side]}/turnitin/resubmit"
    try:
        r = urllib.request.urlopen(urllib.request.Request(url, method="POST", headers=h, data=b""), timeout=60)
        st, body = r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        st, body = e.code, e.read().decode()
    sub = psql(f"select turnitin_data, updated_at from submissions where id = {s[f'sub_{kind}_{side}']}")
    user = psql(f"select updated_at from users where id = {s['student_' + side]}")
    jobs = psql(f"select tag, strand, priority, max_attempts, run_at, singleton, handler from delayed_jobs where id > {n} order by tag, id")
    return [st, body, norm(sub, side), user, norm(jobs, side)]


ok, n = 0, 0
for kind in ("up", "lti"):
    a, b = resubmit(rails, kind, "a"), resubmit(rust, kind, "b")
    n += 1
    if a == b:
        ok += 1
        print(f"PASS turnitin {kind}: {a[0]} | jobs={a[4].count('---')}")
    else:
        print(f"FAIL turnitin {kind}:")
        for x, y, label in zip(a, b, ("status", "body", "submission", "student", "jobs")):
            if x != y:
                print(f"  {label}:\n    rails={x!r}\n    rust ={y!r}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
