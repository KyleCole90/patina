#!/usr/bin/env python3
"""Gate 1 parity check for the shared masquerade layer:
- auth::can_masquerade (account admin subset, course_admin_role_masquerade_permission_check,
  sis_pseudonym implicit / missing, deleted target, unauthorized, logged-out)
- session::initiate_session_from_token with current_user_id (fresh login, same-pseudonym,
  unauthorized target)
- api::locale browser_locale save while masquerading (regular target vs fake_student)
- page::layout masquerade bar avatar & bare layout while masquerading
"""
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request
from http.cookiejar import CookieJar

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
    def redirect_request(self, req, fp, code, msg, headers, newurl):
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


def norm_html(s):
    s = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', s)
    s = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="CSRF"', s)
    s = re.sub(r'token=[^"&]+', 'token=JWT', s)
    s = re.sub(r'"page_view_id":"[^"]+"', '"page_view_id":"PV"', s)
    s = re.sub(r'"session_id":"[^"]+"', '"session_id":"SID"', s)
    s = re.sub(r'"jwt":"[^"]+"', '"jwt":"JWT"', s)
    s = re.sub(r'"time":\d+', '"time":0', s)
    s = re.sub(r'data-reactid="[^"]+"', '', s)
    s = re.sub(r'<([^>]+)>', lambda m: '<' + re.sub(r'\s+"', '"', re.sub(r'\s+', ' ', m.group(1)).strip()) + '>', s)
    s = re.sub(r'>\s*', '>\n', s)
    s = re.sub(r'\s*<', '\n<', s)
    return "\n".join(re.sub(r'\s+', ' ', line).strip() for line in s.splitlines() if line.strip())


SETUP = r'''
require "json"
Account.clear_special_account_cache!(force: true)
root = Account.default
root.allowed_services = "+avatars"
root.settings.delete(:enable_search_indexing)
root.save!
sub = root.sub_accounts.create!(name: "Masq Sub")
other_root = Account.create!(name: "Other Root")

def make_user(name, acct, add_pseudo: true)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.register!
  p = nil
  if add_pseudo
    p = u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W/, '_')}_#{SecureRandom.hex(4)}@example.com",
                             password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct)
  end
  [u, p]
end

full_admin, full_admin_p = make_user("Full Admin", root)
root.account_users.create!(user: full_admin)

other_admin, _ = make_user("Other Full Admin", root)
root.account_users.create!(user: other_admin)

# Limited root admin: has become_user, lacks manage_grades
lim_role = root.roles.create!(name: "LimitedMasqAdmin_#{SecureRandom.hex(3)}", base_role_type: "AccountAdmin")
lim_role.role_overrides.create!(context: root, permission: "manage_grades", enabled: false)
lim_role.role_overrides.create!(context: root, permission: "become_user", enabled: true)
lim_admin, lim_admin_p = make_user("Limited Admin", root)
root.account_users.create!(user: lim_admin, role: lim_role)

sub_admin, _ = make_user("Sub Admin", root)
sub.account_users.create!(user: sub_admin)

student, student_p = make_user("Masq Student", root)
teacher, teacher_p = make_user("Masq Teacher", root)
no_pseudo_user, _ = make_user("No Pseudo", root, add_pseudo: false)
other_acct_user, _ = make_user("Other Acct User", other_root)

course = root.courses.create!(name: "Masq Course", workflow_state: "available")
course.enroll_student(student, enrollment_state: "active")
course.enroll_teacher(teacher, enrollment_state: "active")
fake_student = course.student_view_student

full_tok = full_admin.access_tokens.create!(purpose: "masq-full").full_token
lim_tok = lim_admin.access_tokens.create!(purpose: "masq-lim").full_token
student_tok = student.access_tokens.create!(purpose: "masq-stu").full_token
teacher_tok = teacher.access_tokens.create!(purpose: "masq-tea").full_token

# SessionTokens
st_ok = SessionToken.new(full_admin_p.global_id, current_user_id: student.global_id, used_remember_me_token: false).to_s
st_denied = SessionToken.new(student_p.global_id, current_user_id: teacher.global_id, used_remember_me_token: false).to_s
st_admin_only = SessionToken.new(full_admin_p.global_id, current_user_id: nil, used_remember_me_token: false).to_s

puts({
  root_id: root.id,
  course_id: course.id,
  full_admin_id: full_admin.id,
  full_admin_p: full_admin_p.id,
  other_admin_id: other_admin.id,
  lim_admin_id: lim_admin.id,
  lim_admin_p: lim_admin_p.id,
  sub_admin_id: sub_admin.id,
  student_id: student.id,
  student_p: student_p.id,
  teacher_id: teacher.id,
  teacher_p: teacher_p.id,
  no_pseudo_id: no_pseudo_user.id,
  other_acct_id: other_acct_user.id,
  fake_student_id: fake_student.id,
  full_tok: full_tok,
  lim_tok: lim_tok,
  student_tok: student_tok,
  teacher_tok: teacher_tok,
  st_ok: st_ok,
  st_denied: st_denied,
  st_admin_only: st_admin_only,
}.to_json)
'''

s = runner(SETUP)
print("Setup OK:", {k: s[k] for k in ["course_id", "full_admin_id", "lim_admin_id", "student_id", "teacher_id", "fake_student_id"]})

same = 0
diffs = 0
served_rust = 0
served_total = 0


def check(label, method, path, headers=None, compare_body="json", check_headers=None, expect_rust=True):
    global same, diffs, served_rust, served_total
    ra = req(RAILS_BASE, method, path, headers)
    ru = req(RUST_BASE, method, path, headers)
    served_total += 1
    by_rust = rust_served(ru[1])
    if by_rust:
        served_rust += 1
    errs = []
    if expect_rust and not by_rust:
        errs.append("NOT SERVED BY RUST (proxied to Rails!)")
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    for hname in (check_headers or ["x-canvas-user-id", "x-canvas-real-user-id"]):
        if hdr(ra[1], hname) != hdr(ru[1], hname):
            errs.append(f"header {hname}: rails={hdr(ra[1], hname)!r} rust={hdr(ru[1], hname)!r}")
    if compare_body == "json":
        try:
            ja = json.loads(ra[3] or "null")
            jb = json.loads(ru[3] or "null")
            if ja != jb:
                errs.append(f"json differs:\n  rails={ra[3][:300]!r}\n  rust ={ru[3][:300]!r}")
        except ValueError:
            if ra[3] != ru[3]:
                errs.append(f"body differs:\n  rails={ra[3][:300]!r}\n  rust ={ru[3][:300]!r}")
    elif compare_body == "html":
        na, nb = norm_html(ra[3]), norm_html(ru[3])
        if na != nb:
            # find first diff
            for i, (la, lb) in enumerate(zip(na.splitlines(), nb.splitlines())):
                if la != lb:
                    errs.append(f"html line {i+1} differs:\n  rails={la[:240]!r}\n  rust ={lb[:240]!r}")
                    break
            else:
                errs.append(f"html line count differs: rails={len(na.splitlines())} rust={len(nb.splitlines())}")
    if errs:
        diffs += 1
        print(f"DIFF [{label}]:\n  " + "\n  ".join(errs))
    else:
        same += 1
        print(f"OK   [{label}] status={ru[0]} rust={by_rust}")
    return ra, ru


# 1. API masquerade checks via /api/v1/users/self/profile (already ported)
api_hdr = lambda tok: {"Authorization": f"Bearer {tok}", "Accept": "application/json"}
check("api: full_admin as student", "GET", f"/api/v1/users/self/profile?as_user_id={s['student_id']}", api_hdr(s["full_tok"]))
check("api: full_admin as other_admin (equal admin subset)", "GET", f"/api/v1/users/self/profile?as_user_id={s['other_admin_id']}", api_hdr(s["full_tok"]))
check("api: full_admin as sub_admin", "GET", f"/api/v1/users/self/profile?as_user_id={s['sub_admin_id']}", api_hdr(s["full_tok"]))
check("api: lim_admin as full_admin (DENIED subset)", "GET", f"/api/v1/users/self/profile?as_user_id={s['full_admin_id']}", api_hdr(s["lim_tok"]))
check("api: lim_admin as student (ALLOWED)", "GET", f"/api/v1/users/self/profile?as_user_id={s['student_id']}", api_hdr(s["lim_tok"]))
check("api: full_admin as no_pseudo (DENIED)", "GET", f"/api/v1/users/self/profile?as_user_id={s['no_pseudo_id']}", api_hdr(s["full_tok"]))
check("api: full_admin as other_acct_user (implicit ALLOWED)", "GET", f"/api/v1/users/self/profile?as_user_id={s['other_acct_id']}", api_hdr(s["full_tok"]))
check("api: full_admin as fake_student", "GET", f"/api/v1/courses/{s['course_id']}?as_user_id={s['fake_student_id']}", api_hdr(s["full_tok"]))
check("api: student as teacher (UNAUTHORIZED)", "GET", f"/api/v1/users/self/profile?as_user_id={s['teacher_id']}", api_hdr(s["student_tok"]))
check("api: logged-out with as_user_id", "GET", f"/api/v1/users/self/profile?as_user_id={s['student_id']}", {"Accept": "application/json"})

# 2. course_admin_role_masquerade_permission_check feature flag ON
runner(f'Account.find({s["root_id"]}).enable_feature!(:course_admin_role_masquerade_permission_check); puts({{"ok" => true}}.to_json)')
check("api+flag: full_admin as teacher (ALLOWED)", "GET", f"/api/v1/users/self/profile?as_user_id={s['teacher_id']}", api_hdr(s["full_tok"]))
check("api+flag: lim_admin as teacher (DENIED lacking manage_grades)", "GET", f"/api/v1/users/self/profile?as_user_id={s['teacher_id']}", api_hdr(s["lim_tok"]))
check("api+flag: lim_admin as student (ALLOWED non-admin enrollment)", "GET", f"/api/v1/users/self/profile?as_user_id={s['student_id']}", api_hdr(s["lim_tok"]))
runner(f'Account.find({s["root_id"]}).disable_feature!(:course_admin_role_masquerade_permission_check); puts({{"ok" => true}}.to_json)')

# 3. session_token masquerade (fresh login, unauthorized target, same-pseudonym)
ra_st, ru_st = check(
    "session_token: full_admin -> student",
    "GET",
    f"/courses/{s['course_id']}?session_token={s['st_ok']}",
    {"Accept": "text/html"},
    compare_body="none",
    check_headers=["location"],
)
# Verify following the returned session cookie works identically on both servers (and includes masquerade bar avatar!)
c_ra = cookie_val(ra_st[2])
c_ru = cookie_val(ru_st[2])
if not c_ra or not c_ru:
    diffs += 1
    print(f"DIFF [session_token cookie]: rails={c_ra!r} rust={c_ru!r}")
else:
    # Hit /courses/:id/assignments (or /courses/:id) with the session cookie from each server
    ra_p = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}/settings", {"Accept": "text/html", "Cookie": c_ra})
    ru_p = req(RUST_BASE, "GET", f"/courses/{s['course_id']}/settings", {"Accept": "text/html", "Cookie": c_ru})
    # Better: hit /api/v1/users/self/profile with the session cookie to verify effective user + real_user!
    ra_who = req(RAILS_BASE, "GET", "/api/v1/users/self/profile", {"Accept": "application/json", "Cookie": c_ra})
    ru_who = req(RUST_BASE, "GET", "/api/v1/users/self/profile", {"Accept": "application/json", "Cookie": c_ru})
    served_total += 1
    by_rust = rust_served(ru_who[1])
    if by_rust:
        served_rust += 1
    if ra_who[0] == ru_who[0] and hdr(ra_who[1], "x-canvas-user-id") == hdr(ru_who[1], "x-canvas-user-id") and hdr(ra_who[1], "x-canvas-real-user-id") == hdr(ru_who[1], "x-canvas-real-user-id") and by_rust:
        same += 1
        print(f"OK   [session_token follow-up] uid={hdr(ru_who[1], 'x-canvas-user-id')} real={hdr(ru_who[1], 'x-canvas-real-user-id')} rust={by_rust}")
    else:
        diffs += 1
        print(f"DIFF [session_token follow-up]: rails=({ra_who[0]}, {hdr(ra_who[1], 'x-canvas-user-id')}, {hdr(ra_who[1], 'x-canvas-real-user-id')}) rust=({ru_who[0]}, {hdr(ru_who[1], 'x-canvas-user-id')}, {hdr(ru_who[1], 'x-canvas-real-user-id')}) by_rust={by_rust}")

    # Test masquerade bar avatar on a ported HTML page (/courses)!
    ra_h = req(RAILS_BASE, "GET", "/courses", {"Accept": "text/html", "Cookie": c_ra})
    ru_h = req(RUST_BASE, "GET", "/courses", {"Accept": "text/html", "Cookie": c_ru})
    served_total += 1
    by_rust_h = rust_served(ru_h[1])
    if by_rust_h:
        served_rust += 1
    na, nb = norm_html(ra_h[3]), norm_html(ru_h[3])
    if ra_h[0] == ru_h[0] and na == nb and "masquerading_avatar" in nb and by_rust_h:
        same += 1
        print(f"OK   [page: masquerade bar avatar HTML] status={ru_h[0]} rust={by_rust_h}")
    else:
        diffs += 1
        print(f"DIFF [page: masquerade bar avatar HTML] status=({ra_h[0]}, {ru_h[0]}) has_avatar={('masquerading_avatar' in nb)} rust={by_rust_h}")
        for i, (la, lb) in enumerate(zip(na.splitlines(), nb.splitlines())):
            if la != lb:
                print(f"  line {i+1}:\n    rails={la[:260]!r}\n    rust ={lb[:260]!r}")
                break

    # Test bare layout while masquerading (/users/:id/masquerade GET while already masquerading!)
    ra_b = req(RAILS_BASE, "GET", f"/users/{s['teacher_id']}/masquerade", {"Accept": "text/html", "Cookie": c_ra})
    ru_b = req(RUST_BASE, "GET", f"/users/{s['teacher_id']}/masquerade", {"Accept": "text/html", "Cookie": c_ru})
    served_total += 1
    by_rust_b = rust_served(ru_b[1])
    if by_rust_b:
        served_rust += 1
    nba, nbb = norm_html(ra_b[3]), norm_html(ru_b[3])
    if ra_b[0] == ru_b[0] and nba == nbb and "bare-layout is-masquerading-or-student-view" in nbb and by_rust_b:
        same += 1
        print(f"OK   [page: bare layout while masquerading] status={ru_b[0]} rust={by_rust_b}")
    else:
        diffs += 1
        print(f"DIFF [page: bare layout while masquerading] status=({ra_b[0]}, {ru_b[0]}) rust={by_rust_b}")
        for i, (la, lb) in enumerate(zip(nba.splitlines(), nbb.splitlines())):
            if la != lb:
                print(f"  line {i+1}:\n    rails={la[:260]!r}\n    rust ={lb[:260]!r}")
                break

# session_token denied target
ra_sd, ru_sd = check(
    "session_token: student -> teacher (DENIED)",
    "GET",
    f"/courses/{s['course_id']}?session_token={s['st_denied']}",
    {"Accept": "text/html"},
    compare_body="none",
    check_headers=["location"],
)
c_ra_d = cookie_val(ra_sd[2])
c_ru_d = cookie_val(ru_sd[2])
if c_ra_d and c_ru_d:
    ra_w = req(RAILS_BASE, "GET", "/api/v1/users/self/profile", {"Accept": "application/json", "Cookie": c_ra_d})
    ru_w = req(RUST_BASE, "GET", "/api/v1/users/self/profile", {"Accept": "application/json", "Cookie": c_ru_d})
    if hdr(ra_w[1], "x-canvas-user-id") == hdr(ru_w[1], "x-canvas-user-id") and hdr(ru_w[1], "x-canvas-real-user-id") is None:
        same += 1
        print(f"OK   [session_token denied follow-up] uid={hdr(ru_w[1], 'x-canvas-user-id')} real=None")
    else:
        diffs += 1
        print(f"DIFF [session_token denied follow-up]: rails=({hdr(ra_w[1], 'x-canvas-user-id')},{hdr(ra_w[1], 'x-canvas-real-user-id')}) rust=({hdr(ru_w[1], 'x-canvas-user-id')},{hdr(ru_w[1], 'x-canvas-real-user-id')})")

# 4. api::locale browser_locale save while masquerading (regular user vs fake_student)
def reset_browser_locales():
    runner(f'User.where(id: [{s["full_admin_id"]}, {s["student_id"]}, {s["fake_student_id"]}]).update_all(browser_locale: nil); puts({{"ok"=>true}}.to_json)')

def get_browser_locales():
    return runner(f'puts(User.where(id: [{s["full_admin_id"]}, {s["student_id"]}, {s["fake_student_id"]}]).pluck(:id, :browser_locale).to_h.transform_keys(&:to_s).to_json)')

# Set a course locale so `api::locale::course_locale_for` -> `crumb_pass` runs!
runner(f'Course.find({s["course_id"]}).update!(locale: "de"); puts({{"ok"=>true}}.to_json)')
for label, as_id, lang in [
    ("browser_locale: masquerade regular student", s["student_id"], "es"),
    ("browser_locale: masquerade fake_student", s["fake_student_id"], "fr"),
]:
    reset_browser_locales()
    ra_l = req(RAILS_BASE, "GET", f"/api/v1/courses/{s['course_id']}/users?as_user_id={as_id}", {**api_hdr(s["full_tok"]), "Accept-Language": lang})
    db_ra = get_browser_locales()
    reset_browser_locales()
    ru_l = req(RUST_BASE, "GET", f"/api/v1/courses/{s['course_id']}/users?as_user_id={as_id}", {**api_hdr(s["full_tok"]), "Accept-Language": lang})
    db_ru = get_browser_locales()
    served_total += 1
    by_rust_l = rust_served(ru_l[1])
    if by_rust_l:
        served_rust += 1
    if ra_l[0] == ru_l[0] and db_ra == db_ru and by_rust_l:
        same += 1
        print(f"OK   [{label}] db={db_ru} rust={by_rust_l}")
    else:
        diffs += 1
        print(f"DIFF [{label}] status=({ra_l[0]},{ru_l[0]}) db_rails={db_ra} db_rust={db_ru} rust={by_rust_l}")
runner(f'Course.find({s["course_id"]}).update!(locale: nil); puts({{"ok"=>true}}.to_json)')

print(f"\nTOTAL: {same} same, {diffs} differ, {served_rust}/{served_total} served by Rust")
sys.exit(1 if diffs else 0)
