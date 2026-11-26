#!/usr/bin/env python3
"""Parity for POST /courses/:id/assignments (assignments#create web JSON).
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON NOW"""
import json, sys, urllib.error, urllib.parse, urllib.request

rails, rust, fx, now = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]

def send(base, path, who, data):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json, text/javascript, */*; q=0.01",
        "X-Requested-With": "XMLHttpRequest",
        "Content-Type": "application/x-www-form-urlencoded",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": now,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    body_bytes = urllib.parse.urlencode(data).encode("utf-8")
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=body_bytes, headers=h, method="POST"), timeout=60)
        return r.status, json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", "replace")
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, raw

def normalize(obj):
    if isinstance(obj, dict) and "assignment" in obj and isinstance(obj["assignment"], dict):
        a = dict(obj["assignment"])
        for k in ("id", "position", "lti_context_id", "created_at", "updated_at"):
            if k in a:
                a[k] = f"<{k}>"
        return {"assignment": a}
    return obj

cid = fx["course_id"]
agid = fx["assignment_group_id"]
cases = [
    ("teacher_minimal", "teacher", {"assignment[title]": "Quick Add 1", "assignment[assignment_group_id]": str(agid)}),
    ("teacher_with_points_due", "teacher", {
        "assignment[title]": "Quick Add 2",
        "assignment[points_possible]": "25",
        "assignment[due_at]": "2026-12-15T23:59:59Z",
        "assignment[submission_types]": "online_text_entry",
        "assignment[assignment_group_id]": str(agid),
    }),
    ("student_refused", "student", {"assignment[title]": "Should Fail"}),
]

ok = 0
for name, who, data in cases:
    sx, bx = send(rails, f"/courses/{cid}/assignments", who, data)
    sy, by = send(rust, f"/courses/{cid}/assignments", who, data)
    nx, ny = normalize(bx), normalize(by)
    if sx == sy and nx == ny:
        ok += 1
    else:
        print(f"DIFF {name}: status {sx}/{sy}")
        if isinstance(nx, dict) and isinstance(ny, dict) and "assignment" in nx and "assignment" in ny:
            ax, ay = nx["assignment"], ny["assignment"]
            for k in sorted(set(ax) | set(ay)):
                if ax.get(k) != ay.get(k):
                    print(f"  [{k}] rails={ax.get(k)!r} rust={ay.get(k)!r}")
        else:
            print(f"  rails={str(nx)[:400]}\n  rust ={str(ny)[:400]}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
