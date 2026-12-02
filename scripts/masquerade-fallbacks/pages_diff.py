#!/usr/bin/env python3
"""Gate 1 parity check for Area 3: HTML pages & courses
- courses/invitation.rs: pending course invitation while masquerading
- modules/html_views.rs: ExternalUrl module item page in Student View (fake_student)
- modules/html_views/tool_item.rs: ExternalTool module item page in Student View (fake_student)
- speedgrader/page.rs: Classic SpeedGrader HTML page while masquerading (with avatars enabled)
Plus unauthorized and logged-out cases.
"""
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request

SCRIPTS_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, SCRIPTS_DIR)
from served import rust_served

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
RAILS_CTR = os.environ.get("CANVAS_TEST_SERVER_NAME", f"canvas-test-server-{SLOT}")
RUST_CTR = os.environ.get("CANVAS_RUST_SERVER_NAME", f"canvas-rust-test-server-{SLOT}")


def ip(ctr):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", ctr],
        text=True,
    ).strip()


RAILS_BASE = f"http://{ip(RAILS_CTR)}:3000"
RUST_BASE = f"http://{ip(RUST_CTR)}:3000"


def runner(code):
    p = subprocess.run(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_CTR, "bundle", "exec", "rails", "runner", code],
        text=True,
        capture_output=True,
    )
    if p.returncode != 0:
        raise RuntimeError(f"rails runner failed ({p.returncode}):\nSTDOUT:\n{p.stdout}\nSTDERR:\n{p.stderr}")
    return json.loads(p.stdout.strip().splitlines()[-1])


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def req(base, method, path, headers=None):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Accept": "text/html"}
    if headers:
        h.update(headers)
    r = urllib.request.Request(base + path, method=method, headers=h)
    try:
        with OPENER.open(r, timeout=20) as resp:
            return resp.status, dict(resp.headers.items()), resp.headers.get_all("Set-Cookie") or [], resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers.items()), e.headers.get_all("Set-Cookie") or [], e.read().decode("utf-8", "replace")


def hdr(headers, name):
    for k, v in headers.items():
        if k.lower() == name.lower():
            return v
    return None


def cookie_val(set_cookies, name="_normandy_session"):
    for sc in set_cookies:
        if sc.startswith(name + "="):
            return sc.split(";", 1)[0]
    return None


def norm_html(s):
    s = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', s)
    s = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="CSRF"', s)
    s = re.sub(r'token=[^"&]+', 'token=JWT', s)
    s = re.sub(r'"page_view_id":"[^"]+"', '"page_view_id":"PV"', s)
    s = re.sub(r'"session_id":"[^"]+"', '"session_id":"SID"', s)
    s = re.sub(r'"jwt":"[^"]+"', '"jwt":"JWT"', s)
    s = re.sub(r'"time":\d+', '"time":0', s)
    s = re.sub(r'"LTI_TOOL_FORM_ID":"[^"]+"', '"LTI_TOOL_FORM_ID":"F"', s)
    s = re.sub(r'id="tool_form_\d+"', 'id="tool_form_F"', s)
    s = re.sub(r'tool_content_\d+', 'tool_content_F', s)
    s = re.sub(r'data-tool-wrapper-id="[0-9a-f-]+"', 'data-tool-wrapper-id="UUID"', s)
    s = re.sub(r'<!--.*?-->', '', s, flags=re.S)
    s = re.sub(r'nonce="[^"]+"', 'nonce="N"', s)
    s = re.sub(r'oauth_nonce&quot;:&quot;[^&]+&quot;', 'oauth_nonce&quot;:&quot;N&quot;', s)
    s = re.sub(r'oauth_timestamp&quot;:&quot;\d+&quot;', 'oauth_timestamp&quot;:&quot;0&quot;', s)
    s = re.sub(r'oauth_signature&quot;:&quot;[^&]+&quot;', 'oauth_signature&quot;:&quot;S&quot;', s)
    s = re.sub(r'(name="oauth_(?:timestamp|nonce|signature)" id="oauth_(?:timestamp|nonce|signature)" value=")[^"]+"', r'\1X"', s)
    s = re.sub(r'<([^>]+)>', lambda m: '<' + re.sub(r'="\s+', '="', re.sub(r'\s+"', '"', re.sub(r'\s+', ' ', m.group(1)).strip())) + '>', s)
    s = re.sub(r'>\s*', '>\n', s)
    s = re.sub(r'\s*<', '\n<', s)
    return "\n".join(re.sub(r'\s+', ' ', line).strip() for line in s.splitlines() if line.strip())


SETUP = r'''
require "json"
Account.clear_special_account_cache!(force: true)
root = Account.default
root.allowed_services = nil
root.settings[:allow_invitation_previews] = true
root.settings.delete(:enable_search_indexing)
root.save!

def mk(name, acct)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.register!
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W/, '_')}_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct)
  [u, p]
end

admin, admin_p = mk("P3 Admin", root)
root.account_users.create!(user: admin)
teacher, teacher_p = mk("P3 Teacher", root)
stu, stu_p = mk("P3 Student", root)
inv_stu, _ = mk("P3 Invited", root)

course = root.courses.create!(name: "P3 Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(stu, enrollment_state: "active")
course.enroll_student(inv_stu, enrollment_state: "invited")
fake_stu = course.student_view_student

asgn = course.assignments.create!(title: "P3 Asgn", workflow_state: "published", points_possible: 10, submission_types: "online_text_entry")
mod = course.context_modules.create!(name: "P3 Mod", workflow_state: "active")
url_tag = mod.add_item(type: "external_url", title: "Example Link", url: "https://example.com")
url_tag.update!(workflow_state: "active")
tool = course.context_external_tools.create!(name: "P3 Tool", domain: "tool.example.com", consumer_key: "ck", shared_secret: "ss")
tool_tag = mod.add_item(type: "context_external_tool", id: tool.id, title: "Tool Item", url: "https://tool.example.com/launch")
tool_tag.update!(workflow_state: "active")

puts({
  course_id: course.id,
  asgn_id: asgn.id,
  url_tag_id: url_tag.id,
  tool_tag_id: tool_tag.id,
  st_admin_as_teacher: SessionToken.new(admin_p.global_id, current_user_id: teacher.global_id, used_remember_me_token: false).to_s,
  st_admin_as_invited: SessionToken.new(admin_p.global_id, current_user_id: inv_stu.global_id, used_remember_me_token: false).to_s,
  st_teacher_as_fake: SessionToken.new(teacher_p.global_id, current_user_id: fake_stu.global_id, used_remember_me_token: false).to_s,
  st_stu: SessionToken.new(stu_p.global_id, used_remember_me_token: false).to_s,
}.to_json)
'''

s = runner(SETUP)
same = diffs = served_rust = served_total = 0


def login_pair(st):
    ra = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}?session_token={st}")
    ru = req(RUST_BASE, "GET", f"/courses/{s['course_id']}?session_token={st}")
    return cookie_val(ra[2]), cookie_val(ru[2])


c_at_ra, c_at_ru = login_pair(s["st_admin_as_teacher"])
c_ai_ra, c_ai_ru = login_pair(s["st_admin_as_invited"])
c_sv_ra, c_sv_ru = login_pair(s["st_teacher_as_fake"])
c_st_ra, c_st_ru = login_pair(s["st_stu"])


def check_html(label, path, c_ra, c_ru, expect_rust=True):
    global same, diffs, served_rust, served_total
    h_ra = {"Cookie": c_ra} if c_ra else {}
    h_ru = {"Cookie": c_ru} if c_ru else {}
    ra = req(RAILS_BASE, "GET", path, h_ra)
    ru = req(RUST_BASE, "GET", path, h_ru)
    served_total += 1
    by_rust = rust_served(ru[1])
    if by_rust:
        served_rust += 1
    errs = []
    if expect_rust and not by_rust:
        errs.append("NOT SERVED BY RUST")
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    for hn in ("x-canvas-user-id", "x-canvas-real-user-id", "location"):
        if hdr(ra[1], hn) != hdr(ru[1], hn):
            errs.append(f"header {hn}: rails={hdr(ra[1], hn)!r} rust={hdr(ru[1], hn)!r}")
    if ra[0] == 200 and ru[0] == 200:
        na, nb = norm_html(ra[3]), norm_html(ru[3])
        if na != nb:
            for i, (la, lb) in enumerate(zip(na.splitlines(), nb.splitlines())):
                if la != lb:
                    errs.append(f"html line {i+1}:\n  rails={la[:260]!r}\n  rust ={lb[:260]!r}")
                    break
            else:
                errs.append(f"html lines: rails={len(na.splitlines())} rust={len(nb.splitlines())}")
    if errs:
        diffs += 1
        print(f"DIFF [{label}]:\n  " + "\n  ".join(errs))
    else:
        same += 1
        print(f"OK   [{label}] status={ru[0]} rust={by_rust}")


# 1. SpeedGrader while masquerading (+ unauthorized student + logged-out)
check_html("speedgrader: admin as teacher", f"/courses/{s['course_id']}/gradebook/speed_grader?assignment_id={s['asgn_id']}", c_at_ra, c_at_ru)
check_html("speedgrader: unauthorized student", f"/courses/{s['course_id']}/gradebook/speed_grader?assignment_id={s['asgn_id']}", c_st_ra, c_st_ru, expect_rust=False)
check_html("speedgrader: logged-out", f"/courses/{s['course_id']}/gradebook/speed_grader?assignment_id={s['asgn_id']}", None, None, expect_rust=False)

# 2. Module ExternalUrl & ExternalTool item in Student View (+ logged-out)
check_html("module url_show: student view", f"/courses/{s['course_id']}/modules/items/{s['url_tag_id']}", c_sv_ra, c_sv_ru)
check_html("module tool_item: student view", f"/courses/{s['course_id']}/modules/items/{s['tool_tag_id']}", c_sv_ra, c_sv_ru)
check_html("module url_show: logged-out", f"/courses/{s['course_id']}/modules/items/{s['url_tag_id']}", None, None, expect_rust=False)

# 3. Course pending invitation preview while masquerading
check_html("course invitation preview: admin as invited student", f"/courses/{s['course_id']}", c_ai_ra, c_ai_ru)

print(f"\nTOTAL: {same} same, {diffs} differ, {served_rust}/{served_total} served by Rust")
sys.exit(1 if diffs else 0)
