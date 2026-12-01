#!/usr/bin/env python3
"""Gate 1: POST /api/v1/courses/:id/ping (Enrollment::RecentActivity on the
after_action). Paired enrollments in each starting state; compares the
response and how last_activity_at / total_activity_time moved."""
import json, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 9
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(RC)}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

# total_activity_time is shown as the increase in 30 s buckets: the two setups run seconds apart
# last activity: none, 30s ago (below the 2 min threshold), 5 min ago (adds to the total), 1 hour ago (past 10 min)
STARTS = {"none": "nil", "recent": "30.seconds.ago", "total": "5.minutes.ago", "stale": "1.hour.ago"}
def setup(start, two_sections):
    return runner(f'''
root = Account.default
u = User.create!(name: "Ping Student"); p = u.pseudonyms.create!(unique_id: "ping#{{rand(10**8)}}@example.com", account: root)
c = Course.create!(account: root, name: "Ping 101", workflow_state: "available")
e = c.enroll_student(u, enrollment_state: "active")
e2 = {"c.enroll_student(u, enrollment_state: 'active', section: c.course_sections.create!(name: 'B'), allow_multiple_enrollments: true)" if two_sections else "nil"}
Enrollment.where(id: [e.id, e2&.id].compact).update_all(last_activity_at: {STARTS[start]}, total_activity_time: 100)
puts JSON.generate(course: c.id, p: p.id, e: e.id, e2: e2&.id)
''')

def state(ids):
    return runner(f'''
r = Enrollment.where(id: [{ids["e"]}, {ids["e2"] or "nil"}].compact).order(:id).map {{ |e| [e.last_activity_at.nil? ? nil : (Time.zone.now - e.last_activity_at < 20 ? "now" : "old"), (e.total_activity_time - 100) / 30 * 30] }}
puts JSON.generate(r)
''')

def ping(base, ids):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids["p"]), "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{ids['course']}/ping", data=b"", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

ok = total = 0
for start in STARTS:
    for two in (False, True):
        a, b = setup(start, two), setup(start, two)
        (sa, ba, _), (sb, bb, rust) = ping(RAILS, a), ping(RUST, b)
        da, db = state(a), state(b)
        good = sa == sb and ba == bb and da == db and rust
        total += 1; ok += good
        print(("same " if good else "DIFF ") + f"{start} two_sections={two} ({'rust' if rust else 'fallback'}) {sa} {ba} rails={da} rust={db}")
print(f"{ok}/{total}")
