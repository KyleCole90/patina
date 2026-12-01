#!/usr/bin/env python3
"""Gate 1: DELETE /api/v1/courses/:id?event=delete on a course with
enrollments (update_enrolled_users + User.update_account_associations).
Paired courses; compares the response, enrollments, enrollment states,
each user's account associations and touches."""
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

def setup(kind):
    return runner(f'''
root = Account.default
kind = "{kind}"
admin = User.create!(name: "Del Admin"); ap = admin.pseudonyms.create!(unique_id: "deladmin#{{rand(10**8)}}@example.com", account: root)
root.account_users.create!(user: admin)
sub = root.sub_accounts.create!(name: "Del Sub")
subsub = sub.sub_accounts.create!(name: "Del SubSub")
acct = {{"root" => root, "sub" => sub, "subsub" => subsub, "pending" => sub, "other" => subsub, "rejected" => sub}}[kind]
mk = ->(n) {{ u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{{n.parameterize}}#{{rand(10**8)}}@example.com", account: root); u }}
t = mk.("Del Teacher"); s = mk.("Del Student")
c = Course.create!(account: acct, name: "Del 101", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
users = [t, s]
if kind == "pending"
  p = User.create!(name: "Del Pending", workflow_state: "creation_pending"); c.enroll_student(p); users << p
end
if kind == "other"
  # the student keeps the sub account through another course
  c2 = Course.create!(account: sub, name: "Del Other", workflow_state: "available"); c2.enroll_student(s, enrollment_state: "active")
end
if kind == "rejected"
  r = mk.("Del Rejected"); e = c.enroll_student(r); e.reject!; users << r
end
User.where(id: users.map(&:id)).update_all(updated_at: 1.hour.ago)
Enrollment.where(course_id: c.id).update_all(updated_at: 1.hour.ago)
puts JSON.generate(course: c.id, admin_p: ap.id, users: users.map(&:id), accts: {{root.id => "root", sub.id => "sub", subsub.id => "subsub"}})
''')

def state(ids):
    return runner(f'''
names = {json.dumps({str(k): v for k, v in ids["accts"].items()})}
c = Course.find({ids["course"]})
es = c.all_enrollments.order(:id).map {{ |e| [e.type, e.workflow_state, e.archived_at, e.updated_at > 1.minute.ago, e.enrollment_state&.state, e.enrollment_state&.lock_version] }}
uaa = {ids["users"]}.map {{ |u| UserAccountAssociation.where(user_id: u).order(:account_id).map {{ |a| [names[a.account_id.to_s] || "other", a.depth] }}.sort }}
touched = User.where(id: {ids["users"]}).order(:id).map {{ |u| u.updated_at > 1.minute.ago }}
puts JSON.generate(wf: c.workflow_state, enrollments: es, uaa: uaa, touched: touched)
''')

def delete(base, ids):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids["admin_p"])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/api/v1/courses/{ids['course']}?event=delete", method="DELETE", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

ok = total = 0
for kind in ("root", "sub", "subsub", "pending", "other", "rejected"):
    a, b = setup(kind), setup(kind)
    before = state(b)
    (sa, ba, _), (sb, bb, rust) = delete(RAILS, a), delete(RUST, b)
    da, db = state(a), state(b)
    checks = [("status", sa == sb), ("body", ba == bb), ("state", da == db), ("served", rust)]
    for _, g in checks:
        total += 1; ok += g
    bad = [n for n, g in checks if not g]
    print(("same " if not bad else "DIFF ") + f"{kind} ({'rust' if rust else 'fallback'}) {sa} {ba} uaa before={before['uaa']} after={db['uaa']} {bad}")
    if bad:
        print("  rails", da, "\n  rust ", db)
print(f"{ok}/{total}")
