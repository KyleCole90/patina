#!/usr/bin/env python3
"""Gate 1 HTTP parity for CanvasSanitize + api_user_content in html_message,
calendar_events (create/update/show/index), and activity_stream."""
import json, subprocess, sys, urllib.error, urllib.parse, urllib.request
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

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, method, path, pseudonym=None, accept="application/json", data=None, token=None):
    headers = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    elif pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    body = None
    if data is not None:
        body = urllib.parse.urlencode(data, doseq=True).encode("utf-8")
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, data=body, headers=headers, method=method)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    return r.status, hdrs, r.read().decode("utf-8", errors="replace")

def rails_runner(code):
    p = subprocess.run(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        sys.stderr.write(p.stderr + "\n" + p.stdout + "\n")
        raise RuntimeError(f"rails runner failed ({p.returncode})")
    return json.loads(p.stdout.strip().splitlines()[-1])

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
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
Account.ensure_dummy_root_account
root = Account.default(force_create: true)
sa = Account.site_admin(force_create: true)

admin = User.create!(name: "Site Admin")
admin.pseudonyms.create!(unique_id: "sa@example.com", account: root)
sa.account_users.create!(user: admin)

teacher = User.create!(name: "Teacher")
teacher.pseudonyms.create!(unique_id: "teacher@example.com", account: root)

student = User.create!(name: "Student")
student.pseudonyms.create!(unique_id: "student@example.com", account: root)

course = Course.create!(account: root, name: "Sanitize 101", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

att = course.attachments.create!(
  filename: "pic.png",
  display_name: "pic.png",
  content_type: "image/png",
  file_state: "available",
  folder: Folder.root_folders(course).first
)
locked_att = course.attachments.create!(
  filename: "secret.png",
  display_name: "secret.png",
  content_type: "image/png",
  file_state: "available",
  locked: true,
  folder: Folder.root_folders(course).first
)
tok_teacher = teacher.access_tokens.create!(purpose: "diff").full_token
tok_student = student.access_tokens.create!(purpose: "diff").full_token

msg = Message.create!(
  user: student,
  to: "student@example.com",
  subject: "Welcome",
  body: "plain",
  html_body: '<p>Hello <b>world</b>!</p><script>alert(1)</script><a href="javascript:alert(1)">bad</a><a href="https://example.com" style="color: red;">ok</a>'
)

rich_html = <<~HTML
  <p>
    Visit <a href="/courses/#{course.id}/pages/home">Home</a>
    <img data-testid="1" src="/courses/#{course.id}/files/#{att.id}/preview" alt="pic">
    <a href="/media_objects/qwerty" class="instructure_inline_media_comment video_comment" id="media_comment_qwerty"><img></a>
  </p>
  <iframe data-testid="2" src="/media_attachments_iframe/#{att.id}"></iframe>
HTML

ev = course.calendar_events.create!(
  title: "HTML Event",
  start_at: Time.utc(2026, 12, 1, 10, 0, 0),
  end_at: Time.utc(2026, 12, 1, 11, 0, 0),
  description: rich_html,
  saving_user: teacher
)
ev_locked = course.calendar_events.create!(
  title: "Locked File Event",
  start_at: Time.utc(2026, 12, 1, 12, 0, 0),
  end_at: Time.utc(2026, 12, 1, 13, 0, 0),
  description: "<p><img src=\"/courses/#{course.id}/files/#{locked_att.id}/preview\"></p>",
  saving_user: teacher
)

topic = course.discussion_topics.create!(
  title: "Stream Topic",
  message: rich_html,
  user: teacher
)
topic.discussion_entries.create!(
  message: '<p>Reply <a href="/courses/' + course.id.to_s + '/assignments">Assignments</a> <a href="/media_objects/abc12" class="instructure_inline_media_comment audio_comment" id="media_comment_abc12"><img></a></p>',
  user: student
)

puts JSON.generate(
  course: course.id,
  p_admin: admin.pseudonym.id,
  p_teacher: teacher.pseudonym.id,
  p_student: student.pseudonym.id,
  tok_teacher: tok_teacher,
  tok_student: tok_student,
  student_id: student.id,
  msg_id: msg.id,
  ev_id: ev.id,
  ev_locked_id: ev_locked.id,
)
''')

ok = fail = served = total = 0

def norm_event(obj):
    if isinstance(obj, dict):
        return {k: norm_event(v) for k, v in obj.items() if k not in ("id", "created_at", "updated_at", "url", "html_url")}
    if isinstance(obj, list):
        return [norm_event(x) for x in obj]
    return obj

def check(label, method, path, pseudonym=None, accept="application/json", data=None, expect_rust=True, is_create=False, token=None):
    global ok, fail, served, total
    total += 1
    ra = fetch(RAILS, method, path, pseudonym, accept, data, token=token)
    rb = fetch(RUST, method, path, pseudonym, accept, data, token=token)
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected rust, got fallback")
    if accept == "application/json":
        try:
            ja, jb = json.loads(ra[2]), json.loads(rb[2])
            if is_create:
                ja, jb = norm_event(ja), norm_event(jb)
            if ja != jb:
                errs.append(f"json differs\n  rails={json.dumps(ja)[:300]}\n  rust ={json.dumps(jb)[:300]}")
        except Exception:
            if ra[2] != rb[2]:
                errs.append(f"body differs rails={ra[2][:200]!r} rust={rb[2][:200]!r}")
    else:
        if ra[2] != rb[2]:
            errs.append(f"html differs\n  rails={ra[2][:250]!r}\n  rust ={rb[2][:250]!r}")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, status={rb[0]})")

cid = setup["course"]
# 1. html_message (site admin + refused student + anon)
check("html_message site_admin", "GET", f"/users/{setup['student_id']}/messages/{setup['msg_id']}/html_message", setup["p_admin"], accept="text/html")
check("html_message refused student", "GET", f"/users/{setup['student_id']}/messages/{setup['msg_id']}/html_message", setup["p_student"], accept="text/html", expect_rust=False)
check("html_message anon", "GET", f"/users/{setup['student_id']}/messages/{setup['msg_id']}/html_message", None, accept="text/html", expect_rust=False)

# 2. calendar_events GET (api_user_content: session, token+verifier, no_verifiers, locked att for student)
check("calendar_events show html+media (session)", "GET", f"/api/v1/calendar_events/{setup['ev_id']}", setup["p_teacher"])
check("calendar_events show html+media (token)", "GET", f"/api/v1/calendar_events/{setup['ev_id']}", token=setup["tok_teacher"])
check("calendar_events show html+media (no_verifiers)", "GET", f"/api/v1/calendar_events/{setup['ev_id']}?no_verifiers=true", token=setup["tok_teacher"])
check("calendar_events show locked att (student token)", "GET", f"/api/v1/calendar_events/{setup['ev_locked_id']}", token=setup["tok_student"], expect_rust=False)
check("calendar_events index html desc", "GET", f"/api/v1/calendar_events?context_codes[]=course_{cid}&all_events=true", setup["p_teacher"])

# 3. calendar_events create/update with HTML sanitization (+ refused student)
xss_html = '<p>Safe <em>text</em> <a href="https://example.com" style="color: blue;">link</a></p><script>alert(1)</script><img src="x" onerror="alert(2)">'
check("calendar_events create HTML sanitize", "POST", "/api/v1/calendar_events", setup["p_teacher"], data={
    "calendar_event[context_code]": f"course_{cid}",
    "calendar_event[title]": "Sanitized Create",
    "calendar_event[description]": xss_html,
    "calendar_event[start_at]": "2026-12-02T10:00:00Z",
    "calendar_event[end_at]": "2026-12-02T11:00:00Z",
}, is_create=True)
check("calendar_events update HTML sanitize", "PUT", f"/api/v1/calendar_events/{setup['ev_id']}", setup["p_teacher"], data={
    "calendar_event[description]": xss_html,
}, is_create=True)
check("calendar_events create refused student", "POST", "/api/v1/calendar_events", setup["p_student"], data={
    "calendar_event[context_code]": f"course_{cid}",
    "calendar_event[title]": "Refused",
    "calendar_event[description]": xss_html,
})

# 4. activity_stream with HTML+media message & reply (session, token+verifier, anon)
check("activity_stream html+media (session)", "GET", "/api/v1/users/activity_stream.json", setup["p_student"])
check("activity_stream html+media (token)", "GET", "/api/v1/users/activity_stream.json", token=setup["tok_student"])
check("activity_stream anon", "GET", "/api/v1/users/activity_stream.json", None)

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
