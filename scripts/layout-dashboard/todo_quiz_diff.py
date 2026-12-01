#!/usr/bin/env python3
"""Gate 1 HTTP parity for /api/v1/users/self/todo?include[]=ungraded_quizzes."""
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
student = User.create!(name: "Quiz Student")
student.pseudonyms.create!(unique_id: "qs@example.com", account: root)
teacher = User.create!(name: "Quiz Teacher")
teacher.pseudonyms.create!(unique_id: "qt@example.com", account: root)
course = Course.create!(account: root, name: "Quiz 101", course_code: "Q101", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
survey = course.quizzes.create!(title: "Survey A", quiz_type: "survey", due_at: 1.day.from_now, description: "<p>tell us</p>")
survey.publish!
practice = course.quizzes.create!(title: "Practice B", quiz_type: "practice_quiz", due_at: 3.days.from_now)
practice.publish!
past = course.quizzes.create!(quiz_type: "survey", due_at: 1.day.ago); past.publish!
hidden = course.quizzes.create!(title: "Other section", quiz_type: "survey", due_at: 1.day.from_now, only_visible_to_overrides: true)
hidden.publish!
hidden.assignment_overrides.create!(set: course.course_sections.create!(name: "S2"))
mine = course.quizzes.create!(title: "My section", quiz_type: "survey", due_at: 2.days.from_now, only_visible_to_overrides: true)
mine.publish!
mine.assignment_overrides.create!(set: course.default_section)
a = course.assignments.create!(title: "Homework", due_at: 2.days.from_now, workflow_state: "published", submission_types: "online_text_entry")
puts JSON.generate(student: student.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token,
                   teacher: teacher.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token, course: course.id)
""")

ok = fail = served = total = 0

def check(label, path, who, expect_rust=True):
    global ok, fail, served, total
    total += 1
    res = []
    for base in (RAILS, RUST):
        req = urllib.request.Request(base + path, headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + setup[who]})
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

check("student todo + quizzes", "/api/v1/users/self/todo?include[]=ungraded_quizzes", "student")
check("student todo", "/api/v1/users/self/todo", "student")
check("teacher todo + quizzes", "/api/v1/users/self/todo?include[]=ungraded_quizzes", "teacher")
import re as _re
def pages(label, path, who):
    # follow each server's own rel="next" and compare page by page
    global ok, fail, served, total
    urls = [path, path]
    for n in range(6):
        total += 1
        res = []
        for base, u in zip((RAILS, RUST), urls):
            req = urllib.request.Request(base + u, headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + setup[who]})
            r = OPENER.open(req)
            res.append((r.status, r.headers.get("Link") or "", json.loads(r.read().decode()), rust_served(r.headers)))
        (sa, la, ja, _), (sb, lb, jb, rust) = res
        served += int(rust)
        same = sa == sb and la == lb and ja == jb and rust
        ok += same
        fail += not same
        print(f"{'same' if same else 'DIFF'} {label} page {n + 1} ({'rust' if rust else 'fallback'}, {len(jb)} items)" + ("" if same else f"\n  rails link={la}\n  rust  link={lb}"))
        nxt = [_re.search(r'<http://[^/]+([^>]*)>; rel="next"', l) for l in (la, lb)]
        if not nxt[0] or not nxt[1]:
            break
        urls = [m.group(1) for m in nxt]

pages("student todo paged", "/api/v1/users/self/todo?include[]=ungraded_quizzes&per_page=2", "student")
check("course todo + quizzes", f"/api/v1/courses/{setup['course']}/todo?include[]=ungraded_quizzes", "student")
print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
