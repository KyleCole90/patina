#!/usr/bin/env python3
"""Gate 1 parity for GET /api/v1/appointment_groups/:id/users with context_code
(possible_participants through normalize_recipients)."""
import json, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

s = runner(r'''
Account.site_admin
root = Account.default
tok = ->(u) { u.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token }
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("AGU Teacher"); a = mk.("Zed Student"); b = mk.("Amy Student"); c2s = mk.("Other Course Kid")
c1 = Course.create!(account: root, name: "AGU 1", workflow_state: "available"); c2 = Course.create!(account: root, name: "AGU 2", workflow_state: "available")
[c1, c2].each { |c| c.enroll_teacher(t, enrollment_state: "active") }
c1.enroll_student(a, enrollment_state: "active"); c1.enroll_student(b, enrollment_state: "active"); c2.enroll_student(c2s, enrollment_state: "active")
c1.student_view_student
ag = AppointmentGroup.create!(title: "AGU", contexts: [c1, c2], new_appointments: [[Time.utc(2040, 1, 1, 12), Time.utc(2040, 1, 1, 13)]])
ag.publish!
puts JSON.generate(t: tok.(t), ag: ag.id, c1: c1.id, c2: c2.id)
''')

def get(base, q):
    req = urllib.request.Request(f"{base}/api/v1/appointment_groups/{s['ag']}/users{q}", headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + s["t"]})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    h = {k.lower(): v for k, v in r.headers.items()}
    return r.status, r.read().decode(), h.get("link"), rust_served(h)

ok = total = 0
for label, q, rust_expected in [("course 1", f"?context_code=course_{s['c1']}", True), ("course 2", f"?context_code=course_{s['c2']}", True),
                                ("array of one", f"?context_code[]=course_{s['c1']}", True), ("missing course", "?context_code=course_999999999", False),
                                ("registered", f"?context_code=course_{s['c1']}&registration_status=registered", True), ("no code", "", True)]:
    total += 1
    a, b = get(RAILS, q), get(RUST, q)
    errs = []
    if a[:3] != b[:3]: errs.append(f"rails={a[:3]}\n  rust ={b[:3]}")
    if b[3] != rust_expected: errs.append(f"rust={b[3]}")
    ok += not errs
    names = [u.get("name") for u in json.loads(a[1])] if a[0] == 200 else a[1][:80]
    print(("same " if not errs else "DIFF ") + f"{label} ({'rust' if b[3] else 'fallback'}, {b[0]}) {names}" + ("" if not errs else ": " + "; ".join(errs)))
print(f"{ok}/{total} same")
