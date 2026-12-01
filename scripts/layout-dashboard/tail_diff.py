#!/usr/bin/env python3
"""Gate 1 HTTP parity for the calendar/todo tail: observer overrides, calendar2 groups and include_contexts, todo course_ids and grading counts."""
import json, re, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"

def container_ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name],
        text=True,
    ).strip()

RAILS = f"http://{container_ip(RAILS_C)}:3000"
import os
DUMP = os.environ.get("DUMP")
RUST = None if DUMP else f"http://{container_ip(RUST_C)}:3000"

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, path):
    headers = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1"}
    req = urllib.request.Request(base + path, headers=headers, method="GET")
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    return r.status, hdrs, r.read().decode("utf-8", errors="replace")

def rails_runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

setup = rails_runner(r"""
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
Account.site_admin
root = Account.default
tok = ->(u) { u.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token }
mk = ->(name) { u = User.create!(name: name); u.pseudonyms.create!(unique_id: "#{name.parameterize}@example.com", account: root); u }
teacher = mk.("Tail Teacher"); student = mk.("Tail Student"); obs = mk.("Tail Observer"); obs2 = mk.("Tail Observer Two")
course = Course.create!(account: root, name: "Tail 101", course_code: "T101", workflow_state: "available", sis_source_id: "TAIL-SIS")
course.enroll_teacher(teacher, enrollment_state: "active")
sec2 = course.course_sections.create!(name: "Section 2")
course.enroll_student(student, enrollment_state: "active", section: sec2)
course.enroll_user(obs, "ObserverEnrollment", section: sec2, enrollment_state: "active")
course.enroll_user(obs2, "ObserverEnrollment", enrollment_state: "active")
a1 = course.assignments.create!(title: "Base due", due_at: Time.utc(2040, 1, 10, 12), submission_types: "online_text_entry", workflow_state: "published")
a1.assignment_overrides.create!(set: sec2, due_at: Time.utc(2040, 1, 12, 12), due_at_overridden: true)
a2 = course.assignments.create!(title: "Plain", due_at: Time.utc(2040, 1, 11, 12), submission_types: "online_text_entry", workflow_state: "published")
a3 = course.assignments.create!(title: "Only sec2", due_at: nil, only_visible_to_overrides: true, submission_types: "online_text_entry", workflow_state: "published")
a3.assignment_overrides.create!(set: sec2, due_at: Time.utc(2040, 1, 13, 12), due_at_overridden: true)
a2.submit_homework(student, body: "x")
grp = course.groups.create!(name: "Tail Group"); grp.add_user(student, "accepted")
admin = mk.("Tail Admin"); root.account_users.create!(user: admin)
course.enroll_teacher(admin, enrollment_state: "active")
other = Course.create!(account: root, name: "Unrelated", workflow_state: "available")
root.enable_feature!(:educator_dashboard)
icu = mk.("Icu Student")
["Ärzte 2", "Zebra", "apple 10", "apple 9", "Éclair", "zoo"].each do |n|
  Course.create!(account: root, name: n, workflow_state: "available").enroll_student(icu, enrollment_state: "active")
end
puts JSON.generate(teacher: tok.(teacher), student: tok.(student), obs: tok.(obs), obs2: tok.(obs2),
  student_pid: student.pseudonyms.first.id, icu: tok.(icu), admin_pid: admin.pseudonyms.first.id, course: course.id, other: other.id, grp: grp.id, other_grp: other.groups.create!(name: "Elsewhere").id)
""")

ok = fail = served = total = 0

def check(label, path, who, expect_rust=True, method="GET"):
    global ok, fail, served, total
    total += 1
    res = []
    for base in (RAILS, RUST):
        req = urllib.request.Request(base + path, method=method, headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + setup[who]})
        try:
            r = OPENER.open(req)
        except urllib.error.HTTPError as e:
            r = e
        res.append((r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode()))
    (sa, ha, ba), (sb, hb, bb) = res
    by_rust = rust_served(hb)
    served += int(by_rust)
    errs = []
    if sa != sb:
        errs.append(f"status {sa} vs {sb}")
    if expect_rust and not by_rust:
        errs.append("expected rust")
    if ha.get("link") != hb.get("link"):
        errs.append(f"link {ha.get('link')} vs {hb.get('link')}")
    ja, jb = json.loads(ba), json.loads(bb)
    if ja != jb:
        errs.append("body differs: " + json.dumps(ja)[:600] + " ||| " + json.dumps(jb)[:600])
    if errs:
        fail += 1
        print(f"DIFF {label}: " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, {sb}, {len(jb) if isinstance(jb, list) else '-'} items)")

def page_env(label, path, who):
    global ok, fail, served, total
    total += 1
    res = []
    for base in (RAILS, RUST):
        req = urllib.request.Request(base + path, headers={"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(setup[who])})
        try:
            r = OPENER.open(req)
        except urllib.error.HTTPError as e:
            r = e
        html = r.read().decode()
        m = re.search(r'"CALENDAR":(\{.*?"CONTEXTS":\[.*?\]),"', html, re.S)
        ctxs = re.search(r'"CONTEXTS":(\[.*?\]),"', html, re.S)
        res.append((r.status, ctxs.group(1) if ctxs else None, rust_served(r.headers)))
    (sa, ca, _), (sb, cb, rust) = res
    served += int(rust)
    same = sa == sb and ca == cb and rust
    ok += same; fail += not same
    print(f"{'same' if same else 'DIFF'} {label} ({'rust' if rust else 'fallback'}, {sb})" + ("" if same else f"\n  rails={str(ca)[:400]}\n  rust ={str(cb)[:400]}"))

cal = "/api/v1/calendar_events?type=assignment&start_date=2040-01-01&end_date=2040-02-01&context_codes[]=course_{}".format(setup["course"])
check("observer in overridden section", cal, "obs")
check("observer in default section", cal, "obs2")
check("student calendar assignments", cal, "student")
check("todo sis course_ids", "/api/v1/users/self/todo?course_ids[]=sis_course_id:TAIL-SIS&course_ids[]=abc", "teacher")
check("todo grading_counts", "/api/v1/users/self/todo?include[]=grading_counts", "teacher")
check("dashboard cards ICU order", "/api/v1/dashboard/dashboard_cards", "icu")
check("delete assignment_ event", "/api/v1/calendar_events/assignment_1", "teacher", method="DELETE")
page_env("calendar2 with a group", "/calendar2", "student_pid")
page_env("calendar2 extra include_contexts", f"/calendar2?include_contexts=course_{setup['other']}", "admin_pid")
page_env("calendar2 extra groups and course", f"/calendar2?include_contexts=group_{setup['other_grp']},course_{setup['other']},group_{setup['grp']}", "admin_pid")
page_env("calendar2 unreadable extra group", f"/calendar2?include_contexts=group_{setup['other_grp']}", "student_pid")
print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
