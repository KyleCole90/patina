#!/usr/bin/env python3
"""Gate 1 HTTP parity for CSRF token handling:
- quizzes#backup skips CSRF
- external_content#selection_test skips CSRF
- /api/graphql and /api/v1/* return 422 JSON for bad CSRF when in_app?
"""
import json, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 3
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"

def container_ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name],
        text=True,
    ).strip()

RAILS = f"http://{container_ip(RAILS_C)}:3000"
RUST = f"http://{container_ip(RUST_C)}:3000"

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def rails_runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

setup = rails_runner(r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c = a.courses.create!(name: "CSRF Course", workflow_state: "available")
t = User.create!(name: "Teacher")
tp = t.pseudonyms.create!(unique_id: "csrf_t@example.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Student")
sp = s.pseudonyms.create!(unique_id: "csrf_s@example.com", account: a)
c.enroll_student(s, enrollment_state: "active")
q = c.quizzes.create!(title: "Q1", workflow_state: "available")
puts JSON.generate({ cid: c.id, qid: q.id, tp: tp.id, sp: sp.id })
''')

def post(base, path, body, ct, pid, forgery=True, extra_hdrs=None):
    hdrs = {
        "Host": "127.0.0.1:3000",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "1" if forgery else "0",
    }
    if ct:
        hdrs["Content-Type"] = ct
    if pid is not None:
        hdrs["X-Canvas-Test-Pseudonym"] = str(pid)
    if extra_hdrs:
        hdrs.update(extra_hdrs)
    req = urllib.request.Request(base + path, data=body.encode(), headers=hdrs, method="POST")
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", errors="replace")

cases = [
    ("quiz_backup_no_csrf", f"/courses/{setup['cid']}/quizzes/{setup['qid']}/submissions/backup", "{}", "application/json", setup["sp"], True, None),
    ("selection_test_no_csrf", "/selection_test", "content_items=%7B%7D", "application/x-www-form-urlencoded", setup["tp"], True, {"Accept": "text/html"}),
    ("graphql_bad_csrf_422", "/api/graphql", '{"query":"{__typename}"}', "application/json", setup["tp"], True, {"X-Requested-With": "XMLHttpRequest"}),
    ("api_assignments_bad_csrf_422", f"/api/v1/courses/{setup['cid']}/assignments.json", "assignment[name]=BadCsrf&authenticity_token=wrong", "application/x-www-form-urlencoded", setup["tp"], True, None),
    ("api_assignments_student_bad_csrf_422", f"/api/v1/courses/{setup['cid']}/assignments.json", "assignment[name]=BadCsrf&authenticity_token=wrong", "application/x-www-form-urlencoded", setup["sp"], True, None),
]

diffs = 0
for name, path, body, ct, pid, forg, extra in cases:
    r_st, r_h, r_b = post(RAILS, path, body, ct, pid, forg, extra)
    u_st, u_h, u_b = post(RUST, path, body, ct, pid, forg, extra)
    ok = (r_st == u_st) and (r_b == u_b)
    print(f"{'OK  ' if ok else 'DIFF'} {name:38s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        print(f"  rails: ct={r_h.get('content-type')!r} body={r_b[:250]!r}")
        print(f"  rust:  ct={u_h.get('content-type')!r} body={u_b[:250]!r}")

print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
