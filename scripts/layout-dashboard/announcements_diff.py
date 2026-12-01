#!/usr/bin/env python3
"""Gate 1 HTTP parity for global announcements on the dashboard."""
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
author = User.create!(name: "Author")
student = User.create!(name: "Ann Student"); sp = student.pseudonyms.create!(unique_id: "as@example.com", account: root)
teacher = User.create!(name: "Ann Teacher"); tp = teacher.pseudonyms.create!(unique_id: "at@example.com", account: root)
sub = root.sub_accounts.create!(name: "Sub O'Brien & Co")
course = Course.create!(account: sub, name: "Ann 101", workflow_state: "available")
course.enroll_student(student, enrollment_state: "active")
course.enroll_teacher(teacher, enrollment_state: "active")
n1 = AccountNotification.create!(account: root, user: author, subject: "Heads up & <b>news</b>", icon: "information",
  message: "<p>Hello {{CANVAS_USER_ID}} at %7B%7BACCOUNT_DOMAIN}}</p>", start_at: 1.day.ago, end_at: 2.days.from_now)
n2 = AccountNotification.create!(account: root, user: author, subject: "Closed one", message: "bye", start_at: 1.day.ago, end_at: 2.days.from_now)
n3 = AccountNotification.create!(account: root, user: author, subject: "Teachers only", icon: "calendar_icon", message: "t",
  start_at: 1.day.ago, end_at: 2.days.from_now, account_notification_roles: [AccountNotificationRole.new(role: Role.get_built_in_role("TeacherEnrollment", root_account_id: root.id))])
n4 = AccountNotification.create!(account: sub, user: author, subject: "From sub", icon: "error", message: "<em>sub</em>", start_at: 1.day.ago, end_at: 2.days.from_now)
puts JSON.generate(student: sp.id, teacher: tp.id)
""")

ok = fail = served = total = 0

import re
def section(html):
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
        req = urllib.request.Request(base + "/", headers={"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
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
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, {sb}, {xb.count('account_notification\"')} announcements)")

check("student dashboard", "student")
check("teacher dashboard", "teacher")
print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
