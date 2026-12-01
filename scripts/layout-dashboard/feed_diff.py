#!/usr/bin/env python3
"""Gate 1 HTTP parity for /feeds/calendars/:feed_code.{ics,atom}."""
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
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)

teacher = User.create!(name: "Feed Teacher")
teacher.pseudonyms.create!(unique_id: "ft@example.com", account: root)
student = User.create!(name: "Feed Student")
student.pseudonyms.create!(unique_id: "fs@example.com", account: root)
outsider = User.create!(name: "Outsider")
outsider.pseudonyms.create!(unique_id: "fo@example.com", account: root)

course = Course.create!(account: root, name: "Feed 101", course_code: "F101", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

now = Time.utc(Time.now.utc.year, Time.now.utc.month, Time.now.utc.day, 12, 0, 0)
ev = course.calendar_events.create!(
  title: "Lecture 1",
  start_at: now + 1.day,
  end_at: now + 1.day + 1.hour,
  location_name: "Room 101",
  location_address: "123 Main St",
  description: "<p>Welcome to <b>Feed 101</b>!</p>"
)
allday_ev = course.calendar_events.create!(
  title: "Holiday",
  start_at: now + 2.days,
  end_at: now + 2.days,
  all_day: true,
  all_day_date: (now + 2.days).to_date
)
asg = course.assignments.create!(
  title: "Homework 1",
  due_at: now + 3.days,
  description: "<p>Do problems 1-5</p>",
  workflow_state: "published"
)
locked_asg = course.assignments.create!(
  title: "Locked Exam",
  due_at: now + 5.days,
  unlock_at: now + 4.days,
  description: "Top secret exam prompt",
  workflow_state: "published"
)
ag = AppointmentGroup.create!(
  title: "Office Hours",
  participants_per_appointment: 3,
  new_appointments: [[now + 4.days, now + 4.days + 1.hour]],
  contexts: [course]
)
ag.appointments.first.reserve_for(student, student, comments: "Need help")
allday_asg = course.assignments.create!(title: "i am all day", due_at: (now + 6.days).end_of_day, workflow_state: "published")
sec_parent = course.calendar_events.create!(title: "Sectioned", start_at: now + 7.days, end_at: now + 7.days + 1.hour,
  description: "<p>See <a href=\"/courses/#{course.id}/pages/x\">page</a>, notes; and \\ more</p><ul><li>one</li></ul>")
sec_parent.child_events.create!(title: "Sectioned s1", start_at: now + 7.days, end_at: now + 7.days + 1.hour,
  context: course.default_section, description: "<h2>Heading</h2><img src=\"/images/x.png\" alt=\"x\">")
long_ev = course.calendar_events.create!(title: "A very long event title that must be folded across several lines, with commas", start_at: now + 8.days, end_at: now + 8.days)
merged_old = User.create!(name: "Merged Old")
course.enroll_student(merged_old, enrollment_state: "active")
merged_code = merged_old.feed_code
merged_new = User.create!(name: "Merged New")
UserMerge.from(merged_old).into(merged_new)

puts JSON.generate(
  teacher_code: teacher.feed_code,
  student_code: student.feed_code,
  outsider_code: outsider.feed_code,
  course_code: course.feed_code,
  merged_code: merged_code,
)
''')

def norm_atom(xml):
    # the feed-level <updated> and trailing <dc:date> are Time.now at render time
    xml = re.sub(r"(<feed[^>]*>.*?<updated>)[^<]+(</updated>)", r"\1TS\2", xml, count=1, flags=re.S)
    return re.sub(r"<dc:date>[^<]+</dc:date>(\s*</feed>)", r"<dc:date>TS</dc:date>\1", xml)

ok = fail = served = total = 0

def norm_html(t):
    t = t.replace("&#x2f;", "/")
    t = re.sub(r"\s+", " ", t)
    t = re.sub(r">\s*<", ">\n<", t).strip()
    for pat, rep in [(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="X"'), (r'csrf-token" content="[^"]+"', 'csrf-token" content="X"'),
                     (r'nonce="[^"]+"', 'nonce="X"'), (r'"nonce":"[^"]+"', '"nonce":"X"'), (r'"(SESSION_TIMEOUT|TIMEZONE_OFFSET|DEEP_LINKING_POST_MESSAGE_ORIGIN)":[^,]+,', '')]:
        t = re.sub(pat, rep, t)
    return t

def check(label, path, kind="ics", expect_rust=True):
    global ok, fail, served, total
    total += 1
    ra = fetch(RAILS, path)
    if DUMP:
        os.makedirs(DUMP, exist_ok=True)
        open(f"{DUMP}/{label.replace(' ','_')}", "w").write(f"{ra[0]} {ra[1].get('content-type')}\n{ra[2]}")
        return
    rb = fetch(RUST, path)
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected rust, got fallback")
    ba, bb = ra[2], rb[2]
    if kind == "atom":
        ba, bb = norm_atom(ba), norm_atom(bb)
    if kind == "html":
        ba, bb = norm_html(ba), norm_html(bb)
    if ba != bb:
        # Find first differing line for clear diagnosis
        la, lb = ba.splitlines(), bb.splitlines()
        diff_line = ""
        for i in range(max(len(la), len(lb))):
            sa = la[i] if i < len(la) else "<EOF>"
            sb = lb[i] if i < len(lb) else "<EOF>"
            if sa != sb:
                diff_line = f"line {i+1}: rails={sa!r} rust={sb!r}"
                break
        errs.append(f"body differs ({diff_line})")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, status={rb[0]})")

check("teacher user.ics", f"/feeds/calendars/{setup['teacher_code']}.ics", "ics")
check("student user.ics", f"/feeds/calendars/{setup['student_code']}.ics", "ics")
check("outsider user.ics", f"/feeds/calendars/{setup['outsider_code']}.ics", "ics")
check("merged user.ics", f"/feeds/calendars/{setup['merged_code']}.ics", "ics")
check("course.ics", f"/feeds/calendars/{setup['course_code']}.ics", "ics")
check("teacher user.atom", f"/feeds/calendars/{setup['teacher_code']}.atom", "atom", expect_rust=False)
check("student user.atom", f"/feeds/calendars/{setup['student_code']}.atom", "atom")
check("course.atom", f"/feeds/calendars/{setup['course_code']}.atom", "atom", expect_rust=False)
check("outsider user.atom", f"/feeds/calendars/{setup['outsider_code']}.atom", "atom")
check("bad code user_garbage.ics", "/feeds/calendars/user_garbage.ics", "html")
check("bad code course_nope.atom", "/feeds/calendars/course_nope.atom", "html")

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
