#!/usr/bin/env python3
"""Gate 1 for API requests with a token whose developer key requires scopes
(`validate_scopes`): in-scope requests, the format suffix, and refusals."""
import json, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()
RAILS = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000"
RUST = f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

setup = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", r'''
require "json"
Account.clear_special_account_cache!(force: true)
Account.site_admin
a = Account.default
c = a.courses.create!(name: "Scoped", workflow_state: "available")
u = User.create!(name: "Scoped Teacher")
u.pseudonyms.create!(unique_id: "scoped_#{SecureRandom.hex(4)}@example.com", account: a)
c.enroll_teacher(u, enrollment_state: "active")
q = c.quizzes.create!(title: "Quiz"); q.publish!
scopes = ["url:GET|/api/v1/courses/:course_id/quizzes", "url:GET|/api/v1/courses/:course_id/quizzes/:id",
          "url:GET|/api/v1/courses/:course_id/users", "url:GET|/api/v1/courses/:id",
          "url:GET|/api/v1/users/:user_id/profile"]
dk = a.developer_keys.create!(require_scopes: true, scopes: scopes, name: "Scoped Key")
b = dk.developer_key_account_bindings.find_or_initialize_by(account: a); b.workflow_state = "on"; b.save!
t = AccessToken.create!(user: u, developer_key: dk, scopes: scopes)
puts JSON.generate({ c: c.id, q: q.id, u: u.id, tok: t.full_token })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def get(base, path):
    req = urllib.request.Request(base + path, headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": f"Bearer {setup['tok']}", "Accept": "application/json"})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    body = json.loads(r.read() or b"null")
    # a refusal is answered by Rails in both modes, with its own ErrorReport row
    if isinstance(body, dict):
        body.pop("error_report_id", None)
    return r.status, body

c, q, u = setup["c"], setup["q"], setup["u"]
cases = [
    ("course in scope", f"/api/v1/courses/{c}"),
    ("course with .json", f"/api/v1/courses/{c}.json"),
    ("quizzes in scope", f"/api/v1/courses/{c}/quizzes"),
    ("quiz in scope", f"/api/v1/courses/{c}/quizzes/{q}"),
    ("users in scope", f"/api/v1/courses/{c}/users"),
    ("profile in scope", f"/api/v1/users/{u}/profile"),
    ("refused: assignments not in scope", f"/api/v1/courses/{c}/assignments"),
    ("refused: include param", f"/api/v1/courses/{c}?include[]=term"),
]
diffs = 0
for name, path in cases:
    r, s = get(RAILS, path), get(RUST, path)
    ok = r == s
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name:36s} rails={r[0]} rust={s[0]}")
    if not ok:
        print("  rails:", json.dumps(r[1])[:300]); print("  rust: ", json.dumps(s[1])[:300])
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
