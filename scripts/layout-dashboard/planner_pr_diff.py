#!/usr/bin/env python3
"""Gate 1 HTTP parity for peer reviews in /api/v1/planner/items."""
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
s1 = User.create!(name: "Reviewer"); s1.pseudonyms.create!(unique_id: "r1@example.com", account: root)
s2 = User.create!(name: "Reviewee"); s2.pseudonyms.create!(unique_id: "r2@example.com", account: root)
s3 = User.create!(name: "Reviewee Two"); s3.pseudonyms.create!(unique_id: "r3@example.com", account: root)
course = Course.create!(account: root, name: "PR 101", course_code: "PR101", workflow_state: "available")
[s1, s2, s3].each { |u| course.enroll_student(u, enrollment_state: "active") }
a = course.assignments.create!(title: "Essay", due_at: 2.days.from_now, peer_reviews: true, automatic_peer_reviews: false,
  submission_types: "online_text_entry", workflow_state: "published", points_possible: 10)
a.submit_homework(s2, body: "mine")
ar1 = a.assign_peer_review(s1, s2)
b2 = course.assignments.create!(title: "Anon essay", due_at: 3.days.from_now, peer_reviews: true, anonymous_peer_reviews: true,
  peer_reviews_due_at: 4.days.from_now, submission_types: "online_text_entry", workflow_state: "published")
b2.submit_homework(s3, body: "x")
ar2 = b2.assign_peer_review(s1, s3)
PlannerOverride.create!(plannable: ar2, user: s1, marked_complete: true)
c3 = course.assignments.create!(title: "Submitted essay", due_at: 5.days.from_now, peer_reviews: true,
  submission_types: "online_text_entry", workflow_state: "published")
c3.submit_homework(s2, body: "y"); c3.submit_homework(s1, body: "z")
c3.assign_peer_review(s1, s2)
d4 = course.assignments.create!(title: "Submitted anon", due_at: 6.days.from_now, peer_reviews: true, anonymous_peer_reviews: true,
  submission_types: "online_text_entry", workflow_state: "published")
d4.submit_homework(s3, body: "y"); d4.submit_homework(s1, body: "z")
d4.assign_peer_review(s1, s3)
sub = root.sub_accounts.create!(name: "Cal Sub", account_calendar_visible: true, account_calendar_subscription_type: "auto")
sub2 = root.sub_accounts.create!(name: "Cal Manual", account_calendar_visible: true)
[sub, sub2].each do |a|
  ac = Course.create!(account: a, name: "In #{a.name}", workflow_state: "available"); ac.enroll_student(s1, enrollment_state: "active")
  a.calendar_events.create!(title: "Event of #{a.name}", start_at: 2.days.from_now, end_at: 2.days.from_now + 1.hour)
end
s1.set_preference(:enabled_account_calendars, [sub2.id])
hidden = root.sub_accounts.create!(name: "Hidden Cal", account_calendar_visible: false)
puts JSON.generate(sub: sub.id, sub2: sub2.id, hidden: hidden.id, course: course.id, student: s1.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token,
                   teacher: s2.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token, course: course.id)
""")

ok = fail = served = total = 0

DUMP_JSON = __import__("os").environ.get("DUMPJ")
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
    if DUMP_JSON:
        print(label, json.dumps(json.loads(ba), indent=1))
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

import datetime
st = (datetime.date.today() - datetime.timedelta(days=7)).isoformat()
en = (datetime.date.today() + datetime.timedelta(days=14)).isoformat()
check("planner items", f"/api/v1/planner/items?start_date={st}&end_date={en}", "student")
check("planner incomplete", f"/api/v1/planner/items?start_date={st}&end_date={en}&filter=incomplete_items", "student")
check("planner complete", f"/api/v1/planner/items?start_date={st}&end_date={en}&filter=complete_items", "student")
check("planner per_page 1", f"/api/v1/planner/items?start_date={st}&end_date={en}&per_page=1", "student")
check("planner include account_calendars", f"/api/v1/planner/items?start_date={st}&end_date={en}&context_codes[]=course_{setup['course']}&include[]=account_calendars", "student")
check("planner course codes only", f"/api/v1/planner/items?start_date={st}&end_date={en}&context_codes[]=course_{setup['course']}", "student")
check("planner explicit account code", f"/api/v1/planner/items?start_date={st}&end_date={en}&context_codes[]=account_{setup['sub2']}", "student")
check("ungraded with account code", f"/api/v1/planner/items?start_date={st}&end_date={en}&filter=all_ungraded_todo_items&context_codes[]=course_{setup['course']}&context_codes[]=account_{setup['sub']}", "student")
check("ungraded with hidden account", f"/api/v1/planner/items?start_date={st}&end_date={en}&filter=all_ungraded_todo_items&context_codes[]=account_{setup['hidden']}", "student")
check("reviewee planner", f"/api/v1/planner/items?start_date={st}&end_date={en}", "teacher")
print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
