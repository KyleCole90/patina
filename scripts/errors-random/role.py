#!/usr/bin/env python3
"""Gate 1: GET courses/:id/enrollments with a role name that doesn't exist (BadRequest +
ErrorReport), plus a real role and a logged-out refusal. Side a goes to Rails, b to Rust."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def fetch(base, path, pid):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "User-Agent": "gate1"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode()
    b = re.sub(r'"error_report_id":\d+', '"error_report_id":N', b)
    b = re.sub(r'\d{3,}', 'N', re.sub(r'teacher[ab]', 'teacher', re.sub(r'\d\dT\d\d:\d\d:\d\dZ', 'TIME', b))) if r.status == 200 else b
    return r.status, r.headers.get("Content-Type"), b
cases = [
    ("bad role", "?role[]=garbage", "tp"),
    ("bad role among good", "?role[]=TeacherEnrollment&role[]=nope", "tp"),
    ("good role", "?role[]=TeacherEnrollment", "tp"),
    ("logged out bad role", "?role[]=garbage", None),
]
n = ok = 0
for label, q, who in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = s["sides"][side]
        res[side] = fetch(base, f"/api/v1/courses/{d['course']}/enrollments{q}", d[who] if who else None)
    n += 1; same = res["a"] == res["b"]; ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0])
    if not same:
        a, b = res["a"][2], res["b"][2]
        i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
        print("  at", i, "rails:", a[max(0, i - 80):i + 120]); print("  at", i, "rust: ", b[max(0, i - 80):i + 120])
print(f"{ok}/{n} identical")
for side in "ab": print("IDS", side, s["sides"][side]["user"], s["sides"][side]["course"])
