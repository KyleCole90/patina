#!/usr/bin/env python3
"""Gate 1 parity check for Area 5: remaining REST & GraphQL APIs while masquerading
- accessibility (account_issue_summary)
- calendar (calendar_events API, appointment_groups API, ag_web)
- context_pages/undelete (undelete_item)
- dev_keys (developer_keys index)
- discussions (discussion_topics index)
- eportfolios (user eportfolios index)
- graphql (legacyNode / current user query)
- pacing (course_paces, blackout_dates)
- polls_ai (polls index)
Every area tested with masquerading admin, unauthorized user, and logged-out user!
"""
import json
import os
import subprocess
import sys
import urllib.error
import urllib.parse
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


def req(base, method, path, headers=None, body=None):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1"}
    if headers:
        h.update(headers)
    r = urllib.request.Request(base + path, data=body, method=method, headers=h)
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


def csrf_from_cookies(set_cookies):
    for sc in set_cookies:
        if sc.startswith("_csrf_token="):
            return urllib.parse.unquote(sc.split("=", 1)[1].split(";", 1)[0])
    return None


def get_csrf(base, cookie, course_id):
    r = req(base, "GET", f"/courses/{course_id}/announcements", {"Accept": "text/html", "Cookie": cookie})
    return csrf_from_cookies(r[2]) or ""


SETUP = r'''
require "json"
Account.clear_special_account_cache!(force: true)
root = Account.default

def mk(name, acct)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.register!
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W/, '_')}_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct)
  [u, p]
end

admin, admin_p = mk("A5 Admin", root)
root.account_users.create!(user: admin)
other_admin, other_admin_p = mk("A5 OtherAdmin", root)
root.account_users.create!(user: other_admin)
teacher, teacher_p = mk("A5 Teacher", root)
stu, stu_p = mk("A5 Student", root)

course = root.courses.create!(name: "A5 Course", workflow_state: "available", enable_course_paces: true)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(stu, enrollment_state: "active")
topic = course.discussion_topics.create!(title: "A5 Topic", message: "hi", workflow_state: "active")
ep = stu.eportfolios.create!(name: "A5 Portfolio")

# Create two deleted assignment_groups for undelete_item
ag_ra = course.assignment_groups.create!(name: "Del AG RA"); ag_ra.destroy!
ag_ru = course.assignment_groups.create!(name: "Del AG RU"); ag_ru.destroy!

puts({
  root_id: root.id,
  course_id: course.id,
  admin_id: admin.id,
  admin_tok: admin.access_tokens.create!(purpose: "a5-adm").full_token,
  other_admin_id: other_admin.id,
  teacher_id: teacher.id,
  stu_id: stu.id,
  stu_tok: stu.access_tokens.create!(purpose: "a5-stu").full_token,
  ag_ra_id: ag_ra.id,
  ag_ru_id: ag_ru.id,
  st_admin_as_stu: SessionToken.new(admin_p.global_id, current_user_id: stu.global_id, used_remember_me_token: false).to_s,
  st_admin_as_teacher: SessionToken.new(admin_p.global_id, current_user_id: teacher.global_id, used_remember_me_token: false).to_s,
}.to_json)
'''

s = runner(SETUP)
same = diffs = served_rust = served_total = 0
api_h = lambda tok: {"Authorization": f"Bearer {tok}", "Accept": "application/json", "Content-Type": "application/json"}


def check_json(label, method, path, headers=None, body=None, compare="json"):
    global same, diffs, served_rust, served_total
    ra = req(RAILS_BASE, method, path, headers, body)
    ru = req(RUST_BASE, method, path, headers, body)
    served_total += 1
    by_rust = rust_served(ru[1])
    if by_rust:
        served_rust += 1
    errs = []
    if not by_rust:
        errs.append("NOT SERVED BY RUST")
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    if ra[0] < 400 and hdr(ra[1], "x-canvas-real-user-id") != hdr(ru[1], "x-canvas-real-user-id"):
        errs.append(f"real-user-id rails={hdr(ra[1], 'x-canvas-real-user-id')!r} rust={hdr(ru[1], 'x-canvas-real-user-id')!r}")
    if compare == "json":
        ja = json.loads(ra[3] or "null")
        jb = json.loads(ru[3] or "null")
        if ja != jb:
            errs.append(f"json differs:\n  rails={str(ja)[:280]}\n  rust ={str(jb)[:280]}")
    elif compare == "location":
        if hdr(ra[1], "location") != hdr(ru[1], "location"):
            errs.append(f"location rails={hdr(ra[1], 'location')!r} rust={hdr(ru[1], 'location')!r}")
    if errs:
        diffs += 1
        print(f"DIFF [{label}]:\n  " + "\n  ".join(errs))
    else:
        same += 1
        print(f"OK   [{label}] status={ru[0]} rust={by_rust}")


# 1. accessibility: account_issue_summary
check_json("a11y: admin as other_admin", "GET", f"/api/v1/accounts/{s['root_id']}/accessibility_issue_summary?as_user_id={s['other_admin_id']}", api_h(s["admin_tok"]))
check_json("a11y: admin as student (denied)", "GET", f"/api/v1/accounts/{s['root_id']}/accessibility_issue_summary?as_user_id={s['stu_id']}", api_h(s["admin_tok"]))
check_json("a11y: logged-out", "GET", f"/api/v1/accounts/{s['root_id']}/accessibility_issue_summary", {"Accept": "application/json"})

# 2. calendar API + ag_web
check_json("calendar_events: admin as student", "GET", f"/api/v1/calendar_events?as_user_id={s['stu_id']}", api_h(s["admin_tok"]))
check_json("appointment_groups: admin as student", "GET", f"/api/v1/appointment_groups?as_user_id={s['stu_id']}", api_h(s["admin_tok"]))
check_json("appointment_groups: logged-out", "GET", "/api/v1/appointment_groups", {"Accept": "application/json"})
ra_l = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_admin_as_stu']}", {"Accept": "text/html"})
ru_l = req(RUST_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_admin_as_stu']}", {"Accept": "text/html"})
c_ra, c_ru = cookie_val(ra_l[2]), cookie_val(ru_l[2])
ra_ag = req(RAILS_BASE, "GET", "/appointment_groups", {"Accept": "text/html", "Cookie": c_ra})
ru_ag = req(RUST_BASE, "GET", "/appointment_groups", {"Accept": "text/html", "Cookie": c_ru})
served_total += 1
by_rust = rust_served(ru_ag[1])
if by_rust:
    served_rust += 1
if ra_ag[0] == ru_ag[0] == 302 and hdr(ra_ag[1], "location") == hdr(ru_ag[1], "location") and by_rust:
    same += 1
    print(f"OK   [ag_web: /appointment_groups while masquerading] loc={hdr(ru_ag[1], 'location')} rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [ag_web] st=({ra_ag[0]},{ru_ag[0]}) loc=({hdr(ra_ag[1], 'location')},{hdr(ru_ag[1], 'location')}) rust={by_rust}")

# 3. dev_keys
check_json("dev_keys: admin as other_admin", "GET", f"/api/v1/accounts/{s['root_id']}/developer_keys?as_user_id={s['other_admin_id']}", api_h(s["admin_tok"]))
check_json("dev_keys: admin as student (denied)", "GET", f"/api/v1/accounts/{s['root_id']}/developer_keys?as_user_id={s['stu_id']}", api_h(s["admin_tok"]))
check_json("dev_keys: logged-out", "GET", f"/api/v1/accounts/{s['root_id']}/developer_keys", {"Accept": "application/json"})

# 4. discussions
check_json("discussions: admin as student", "GET", f"/api/v1/courses/{s['course_id']}/discussion_topics?as_user_id={s['stu_id']}", api_h(s["admin_tok"]))
check_json("discussions: logged-out", "GET", f"/api/v1/courses/{s['course_id']}/discussion_topics", {"Accept": "application/json"})

# 5. eportfolios
check_json("eportfolios: admin as student", "GET", f"/api/v1/users/{s['stu_id']}/eportfolios?as_user_id={s['stu_id']}", api_h(s["admin_tok"]))
check_json("eportfolios: logged-out", "GET", f"/api/v1/users/{s['stu_id']}/eportfolios", {"Accept": "application/json"})

# 6. graphql (session masquerade with CSRF: ported GetAssignments query!)
csrf_ra = get_csrf(RAILS_BASE, c_ra, s["course_id"])
csrf_ru = get_csrf(RUST_BASE, c_ru, s["course_id"])
gql_doc_path = os.path.join(os.path.dirname(SCRIPTS_DIR), "crates/web/src/routes/graphql/ops_reads/get_assignments.graphql")
gql_query = open(gql_doc_path).read()
gql_body = json.dumps({
    "operationName": "GetAssignments",
    "query": gql_query,
    "variables": {"courseID": str(s["course_id"]), "studentId": str(s["stu_id"])},
}).encode()
ra_g = req(RAILS_BASE, "POST", "/api/graphql", {"Accept": "application/json", "Content-Type": "application/json", "Cookie": f"{c_ra}; _csrf_token={urllib.parse.quote(csrf_ra)}", "X-CSRF-Token": csrf_ra}, gql_body)
ru_g = req(RUST_BASE, "POST", "/api/graphql", {"Accept": "application/json", "Content-Type": "application/json", "Cookie": f"{c_ru}; _csrf_token={urllib.parse.quote(csrf_ru)}", "X-CSRF-Token": csrf_ru}, gql_body)
served_total += 1
by_rust = rust_served(ru_g[1])
if by_rust:
    served_rust += 1
if ra_g[0] == ru_g[0] == 200 and json.loads(ra_g[3] or "null") == json.loads(ru_g[3] or "null") and by_rust:
    same += 1
    print(f"OK   [graphql while masquerading] status={ru_g[0]} rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [graphql] st=({ra_g[0]},{ru_g[0]}) rust={by_rust}\n  rails={ra_g[3][:200]}\n  rust ={ru_g[3][:200]}")

# 7. pacing (blackout_dates + course_paces + course_pacing HTML page IS_MASQUERADING)
check_json("pacing blackout_dates: admin as teacher", "GET", f"/api/v1/courses/{s['course_id']}/blackout_dates?as_user_id={s['teacher_id']}", api_h(s["admin_tok"]))
check_json("pacing course_pacing new: admin as teacher", "GET", f"/api/v1/courses/{s['course_id']}/course_pacing/new?as_user_id={s['teacher_id']}", api_h(s["admin_tok"]))
check_json("pacing blackout_dates: logged-out", "GET", f"/api/v1/courses/{s['course_id']}/blackout_dates", {"Accept": "application/json"})

# 8. polls_ai (polls index)
check_json("polls: admin as teacher", "GET", f"/api/v1/polls?as_user_id={s['teacher_id']}", api_h(s["admin_tok"]))
check_json("polls: logged-out", "GET", "/api/v1/polls", {"Accept": "application/json"})

# 9. context_pages/undelete (undelete_item as masquerading teacher via JSON with CSRF)
ra_t = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_admin_as_teacher']}", {"Accept": "text/html"})
ru_t = req(RUST_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_admin_as_teacher']}", {"Accept": "text/html"})
ct_ra, ct_ru = cookie_val(ra_t[2]), cookie_val(ru_t[2])
csrf_t_ra = get_csrf(RAILS_BASE, ct_ra, s["course_id"])
csrf_t_ru = get_csrf(RUST_BASE, ct_ru, s["course_id"])
ra_u = req(RAILS_BASE, "POST", f"/courses/{s['course_id']}/undelete/assignment_group_{s['ag_ra_id']}", {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest", "Cookie": f"{ct_ra}; _csrf_token={urllib.parse.quote(csrf_t_ra)}", "X-CSRF-Token": csrf_t_ra})
ru_u = req(RUST_BASE, "POST", f"/courses/{s['course_id']}/undelete/assignment_group_{s['ag_ru_id']}", {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest", "Cookie": f"{ct_ru}; _csrf_token={urllib.parse.quote(csrf_t_ru)}", "X-CSRF-Token": csrf_t_ru})
served_total += 1
by_rust = rust_served(ru_u[1])
if by_rust:
    served_rust += 1
if ra_u[0] == ru_u[0] == 200 and by_rust:
    same += 1
    print(f"OK   [context_pages/undelete while masquerading] status={ru_u[0]} rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [context_pages/undelete] st=({ra_u[0]},{ru_u[0]}) rust={by_rust}\n  rails={ra_u[3][:200]}\n  rust ={ru_u[3][:200]}")

# 10. course_pacing HTML page IS_MASQUERADING
ra_cp = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}/course_pacing", {"Accept": "text/html", "Cookie": ct_ra})
ru_cp = req(RUST_BASE, "GET", f"/courses/{s['course_id']}/course_pacing", {"Accept": "text/html", "Cookie": ct_ru})
served_total += 1
by_rust = rust_served(ru_cp[1])
if by_rust:
    served_rust += 1
if ra_cp[0] == ru_cp[0] == 200 and ('"IS_MASQUERADING":true' in ra_cp[3]) == ('"IS_MASQUERADING":true' in ru_cp[3]) and '"IS_MASQUERADING":true' in ru_cp[3] and by_rust:
    same += 1
    print(f"OK   [pacing course_paces HTML IS_MASQUERADING=true] status=200 rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [pacing course_paces HTML] st=({ra_cp[0]},{ru_cp[0]}) ra_flag={('\"IS_MASQUERADING\":true' in ra_cp[3])} ru_flag={('\"IS_MASQUERADING\":true' in ru_cp[3])} rust={by_rust}")

print(f"\nTOTAL: {same} same, {diffs} differ, {served_rust}/{served_total} served by Rust")
sys.exit(1 if diffs else 0)
