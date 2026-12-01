#!/usr/bin/env python3
"""Gate 1 HTTP parity for /dashboard-sidebar checkpoints and peer review sub-assignments."""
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
teacher = User.create!(name: "Side Teacher"); tp = teacher.pseudonyms.create!(unique_id: "st@example.com", account: root)
student = User.create!(name: "Side Student"); sp = student.pseudonyms.create!(unique_id: "ss@example.com", account: root)
dual = User.create!(name: "Dual"); dp = dual.pseudonyms.create!(unique_id: "sd@example.com", account: root)
root.enable_feature!(:discussion_checkpoints)
ca = Course.create!(account: root, name: "Checkpoints 101", course_code: "CP101", workflow_state: "available")
ca.enroll_teacher(teacher, enrollment_state: "active"); ca.enroll_student(student, enrollment_state: "active")
topic = ca.discussion_topics.create!(title: "Big Debate", user: teacher)
asg = ca.assignments.build(submission_types: "discussion_topic", title: topic.title); asg.infer_times; asg.saved_by = :discussion_topic
topic.assignment = asg; topic.save!
rtt = Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
  dates: [{ type: "everyone", due_at: 1.day.from_now }], points_possible: 5)
Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
  dates: [{ type: "everyone", due_at: 3.days.from_now }], points_possible: 5, replies_required: 3)
rtt.submit_homework(student, body: "reply")
cb = Course.create!(account: root, name: "Peer 101", course_code: "PR101", workflow_state: "available")
cb.enroll_teacher(teacher, enrollment_state: "active"); cb.enroll_student(dual, enrollment_state: "active"); cb.enroll_teacher(dual, enrollment_state: "active")
parent = cb.assignments.create!(title: "Parent Essay", points_possible: 20, peer_reviews: true, peer_review_count: 1, submission_types: "online_text_entry", workflow_state: "published")
cb.enable_feature!(:peer_review_allocation_and_grading)
prsa = PeerReview::PeerReviewCreatorService.call(parent_assignment: parent, points_possible: 10, grading_type: "points",
  due_at: 3.days.from_now, unlock_at: 1.day.ago, lock_at: 2.weeks.from_now)
prsa.submit_homework(dual, submission_type: "online_text_entry", body: "my review")
prsa.grade_student(dual, grade: 5, grader: teacher)
plain = cb.assignments.create!(title: "Plain HW", points_possible: 8, due_at: 2.days.from_now, submission_types: "online_text_entry", workflow_state: "published")
plain.submit_homework(dual, body: "x"); plain.grade_student(dual, grade: 6, grader: teacher)
modt = User.create!(name: "Mod Teacher"); mp = modt.pseudonyms.create!(unique_id: "sm@example.com", account: root)
cm = Course.create!(account: root, name: "Moderated 101", course_code: "MOD101", workflow_state: "available")
cm.enroll_teacher(modt, enrollment_state: "active")
ms = User.create!(name: "Mod Student"); cm.enroll_student(ms, enrollment_state: "active")
ma = cm.assignments.create!(title: "Moderated essay", submission_types: "online_text_entry", moderated_grading: true,
  grader_count: 2, final_grader: modt, points_possible: 7, due_at: 2.days.from_now, workflow_state: "published")
ma.submit_homework(ms, body: "submission")
ma.grade_student(ms, grade: "1", grader: modt, provisional: true)
mixed = User.create!(name: "TA Mixed"); xp = mixed.pseudonyms.create!(unique_id: "sx@example.com", account: root)
mixed2 = User.create!(name: "TA Mixed Two"); xp2 = mixed2.pseudonyms.create!(unique_id: "sx2@example.com", account: root)
tc = Course.create!(account: root, name: "TA Course", workflow_state: "available")
sc = Course.create!(account: root, name: "Stud Course", course_code: "SC1", workflow_state: "available")
sc2 = Course.create!(account: root, name: "Stud Course Two", course_code: "SC2", workflow_state: "available")
[[mixed, sc], [mixed2, sc2]].each do |u, c|
  tc.enroll_teacher(u, enrollment_state: "active"); c.enroll_student(u, enrollment_state: "active")
  rev = User.create!(name: "Reviewee #{c.id}"); c.enroll_student(rev, enrollment_state: "active")
  pa = c.assignments.create!(title: "Essay with Peer Review", submission_types: "online_text_entry", peer_reviews: true, peer_review_count: 1, points_possible: 20)
  pa.publish
  c.enable_feature!(:peer_review_allocation_and_grading)
  pr = PeerReview::PeerReviewCreatorService.call(parent_assignment: pa, points_possible: 10, grading_type: "points")
  pa.submit_homework(rev, body: "essay"); pa.submit_homework(u, body: "assessor")
  AssessmentRequest.create!(user: rev, asset: pa.submissions.find_by(user: rev), assessor_asset: pa.submissions.find_by(user: u),
    assessor: u, peer_review_sub_assignment: pr, workflow_state: "assigned")
end
ot = User.create!(name: "Over Admin"); op = ot.pseudonyms.create!(unique_id: "so@example.com", account: root)
root.account_users.create!(user: ot)
co = Course.create!(account: root, name: "Overrides 101", course_code: "OV101", workflow_state: "available")
co.enroll_teacher(ot, enrollment_state: "active")
nsec = co.course_sections.create!(name: "New Section")
os = User.create!(name: "Over Student"); co.enroll_student(os, enrollment_state: "active", section: nsec)
ov = co.assignments.create!(title: "Overridden topic", due_at: 1.day.from_now, submission_types: "online_text_entry", workflow_state: "published", points_possible: 3)
ov.assignment_overrides.create!(set: nsec, due_at: 2.days.from_now, due_at_overridden: true)
adh = cb.assignments.create!(title: "Adhoc due", due_at: 2.days.from_now, submission_types: "online_text_entry", workflow_state: "published")
ao = adh.assignment_overrides.build(due_at: 4.days.from_now, due_at_overridden: true); ao.assignment_override_students.build(user: dual); ao.save!
sc.enable_feature!(:assignments_2_student)
sc2.disable_feature!(:assignments_2_student)
puts JSON.generate(teacher: tp.id, student: sp.id, dual: dp.id, mod: mp.id, mixed: xp.id, mixed2: xp2.id, over: op.id)
""")

ok = fail = served = total = 0

import re
def normalize(html):
    html = re.sub(r'nonce="[^"]+"', "", html).replace("&#x2f;", "/")
    html = re.sub(r"\s+", " ", html)
    return re.sub(r">\s*<", ">\n<", html).strip()

def section(html):
    return normalize(html)

def old_section(html):
    m = re.search(r"<div id='announcementWrapper'>(.*?)<div id=\"dashboard-activity\"|<div id='announcementWrapper'>(.*?)</div>\s*(?=<div|$)", html, re.S)
    i = html.find("<div id='announcementWrapper'>")
    j = html.find("ic-dashboard-app", i) if i >= 0 else -1
    seg = html[i:i + 20000] if i >= 0 else ""
    k = min([x for x in (seg.find("dashboard_header_container"), seg.find("<script>\nINST"), seg.find("post_message_forwarding")) if x > 0] or [len(seg)])
    seg = seg[:k].replace("&#x2f;", "/")
    seg = re.sub(r'nonce="[^"]+"', "", seg)
    seg = re.sub(r"\s+", " ", seg)
    return re.sub(r">\s*<", ">\n<", seg).strip()

def check(label, who):
    global ok, fail, served, total
    total += 1
    res = []
    for base in (RAILS, RUST):
        req = urllib.request.Request(base + "/dashboard-sidebar", headers={"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
                                                         "X-Canvas-Test-Pseudonym": str(setup[who])})
        try:
            r = OPENER.open(req)
        except urllib.error.HTTPError as e:
            r = e
        res.append((r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode()))
    (sa, ha, ba), (sb, hb, bb) = res
    by_rust = rust_served(hb)
    served += int(by_rust)
    xa, xb = section(ba), section(bb)
    errs = []
    if sa != sb:
        errs.append(f"status {sa} vs {sb}")
    if not by_rust:
        errs.append("expected rust")
    if xa != xb:
        la, lb = xa.split("\n"), xb.split("\n")
        for n in range(max(len(la), len(lb))):
            if n >= len(la) or n >= len(lb) or la[n] != lb[n]:
                errs.append(f"line {n}: {la[n] if n < len(la) else None!r} vs {lb[n] if n < len(lb) else None!r}")
                break
    if errs:
        fail += 1
        print(f"DIFF {label}: " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, {sb}, {xb.count('class=\"event\"')} events, {xb.count('class=\"todo\"')} todos)")

check("teacher sidebar", "teacher")
check("student sidebar", "student")
check("dual sidebar", "dual")
check("moderator sidebar", "mod")
check("PRSA a2 on sidebar", "mixed")
check("PRSA a2 off sidebar", "mixed2")
check("admin overrides sidebar", "over")
print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
