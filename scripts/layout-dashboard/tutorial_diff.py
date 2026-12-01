#!/usr/bin/env python3
"""Gate 1 HTTP parity for `new_user_tutorial` (`layout feature flag`)."""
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
RUST = f"http://{container_ip(RUST_C)}:3000"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
BODY_RE = re.compile(r'<body class="([^"]*)">')

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, path, pseudonym=None):
    headers = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1"}
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(base + path, headers=headers)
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

setup = rails_runner(r'''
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
root = Account.default
root.enable_feature!(:new_user_tutorial)
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)

t_new = User.create!(name: "New Teacher")
t_new.pseudonyms.create!(unique_id: "tnew@example.com", account: root)
t_new.enable_feature!(:new_user_tutorial_on_off)

t_old = User.create!(name: "Old Teacher")
t_old.pseudonyms.create!(unique_id: "told@example.com", account: root)
User.where(id: t_old.id).update_all(created_at: Time.utc(2016, 1, 1))

stu = User.create!(name: "Student")
stu.pseudonyms.create!(unique_id: "stu@example.com", account: root)
stu.enable_feature!(:new_user_tutorial_on_off)

out = User.create!(name: "Outsider")
out.pseudonyms.create!(unique_id: "out@example.com", account: root)

course = Course.create!(account: root, name: "Tutorial 101", workflow_state: "available")
course.enroll_teacher(t_new, enrollment_state: "active")
course.enroll_teacher(t_old, enrollment_state: "active")
course.enroll_student(stu, enrollment_state: "active")
User.update_all(features_used: "cc_prefs")

puts JSON.generate(
  course: course.id,
  p_new: t_new.pseudonym.id,
  p_old: t_old.pseudonym.id,
  p_stu: stu.pseudonym.id,
  p_out: out.pseudonym.id,
)
''')

def extract_summary(html):
    m_env = ENV_RE.search(html)
    env = json.loads(m_env.group(1)) if m_env else {}
    m_body = BODY_RE.search(html)
    body_classes = sorted(m_body.group(1).split()) if m_body else []
    return {
        "has_full_width": "full-width" in body_classes,
        "has_toggle": 'class="TutorialToggleHolder"' in html,
        "has_tray": 'class="NewUserTutorialTray__Container"' in html,
        "has_css": "new_user_tutorials" in html,
        "NEW_USER_TUTORIALS": env.get("NEW_USER_TUTORIALS"),
        "NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT": env.get("NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT"),
    }

ok = fail = served = total = 0

def check(label, path, pseudonym, expect_rust=True):
    global ok, fail, served, total
    total += 1
    ra = fetch(RAILS, path, pseudonym)
    rb = fetch(RUST, path, pseudonym)
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected rust, got fallback")
    if ra[0] == 200 and rb[0] == 200:
        sa, sb = extract_summary(ra[2]), extract_summary(rb[2])
        if sa != sb:
            errs.append(f"tutorial diff rails={sa} rust={sb}")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, status={rb[0]})")

cid = setup["course"]
for suffix in ["", "/assignments", "/pages", "/modules", "/gradebook", "/quizzes", "/settings", "/users", "/files", "/announcements", "/discussion_topics", "/content_migrations", "/assignments/syllabus"]:
    check(f"new_teacher /courses/:id{suffix}", f"/courses/{cid}{suffix}", setup["p_new"], expect_rust=True)

check("old_teacher /courses/:id", f"/courses/{cid}", setup["p_old"], expect_rust=True)
check("student /courses/:id", f"/courses/{cid}", setup["p_stu"], expect_rust=True)
check("outsider /courses/:id (refused)", f"/courses/{cid}", setup["p_out"], expect_rust=False)

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
