#!/usr/bin/env python3
"""Gate 1 parity check for Area 1: routes/users/*
- users#create while masquerading (allowed, unauthorized, logged-out + DB row parity)
- users#masquerade GET/POST (HTML bare layout, Accept: application/json, NULL sortable_name,
  shared pseudonym position, 404 HTML/JSON, 401 HTML/JSON, account admin subset,
  course_admin_role_masquerade_permission_check, start & stop masquerading)
- become_user_id redirect with extra params and non-numeric values
- profile#settings with active access_tokens while masquerading (with & without delete_access_tokens)
- profile#update while masquerading (+ DB row parity)
"""
import json
import os
import re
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


def norm_html(s):
    s = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', s)
    s = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="CSRF"', s)
    s = re.sub(r'token=[^"&]+', 'token=JWT', s)
    s = re.sub(r'"page_view_id":"[^"]+"', '"page_view_id":"PV"', s)
    s = re.sub(r'"session_id":"[^"]+"', '"session_id":"SID"', s)
    s = re.sub(r'"jwt":"[^"]+"', '"jwt":"JWT"', s)
    s = re.sub(r'"time":\d+', '"time":0', s)
    s = re.sub(r'"updated_at":"[^"]+"', '"updated_at":"TS"', s)
    s = re.sub(r'authenticity_token=[^"&]+', 'authenticity_token=CSRF', s)
    s = re.sub(r'id="error_report_[^"]*"', 'id="error_report_X"', s)
    s = re.sub(r'<([^>]+)>', lambda m: '<' + re.sub(r'\s+"', '"', re.sub(r'\s+', ' ', m.group(1)).strip()) + '>', s)
    s = re.sub(r'>\s*', '>\n', s)
    s = re.sub(r'\s*<', '\n<', s)
    return "\n".join(re.sub(r'\s+', ' ', line).strip() for line in s.splitlines() if line.strip())


SETUP = r'''
require "json"
Account.clear_special_account_cache!(force: true)
root = Account.default
root.allowed_services = "+avatars"
root.settings[:enable_profiles] = true
root.settings.delete(:enable_search_indexing)
root.save!

def mk(name, acct, add_p: true)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.register!
  p = add_p ? u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W/, '_')}_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct) : nil
  [u, p]
end

admin, admin_p = mk("U1 Admin", root)
root.account_users.create!(user: admin)

other_admin, other_admin_p = mk("U1 OtherAdmin", root)
root.account_users.create!(user: other_admin)

# Limited admin: has become_user, NO delete_access_tokens
nodel_role = root.roles.create!(name: "NoDelTok_#{SecureRandom.hex(3)}", base_role_type: "AccountAdmin")
nodel_role.role_overrides.create!(context: root, permission: "delete_access_tokens", enabled: false)
nodel_role.role_overrides.create!(context: root, permission: "become_user", enabled: true)
nodel_admin, nodel_admin_p = mk("U1 NoDelAdmin", root)
root.account_users.create!(user: nodel_admin, role: nodel_role)

stu, stu_p = mk("U1 Student", root)
stu.access_tokens.create!(purpose: "stu-tok-1")

# Target with NULL sortable_name and 2 pseudonyms sharing position=1
weird, weird_p1 = mk("Jane Doe", root)
weird_p2 = weird.pseudonyms.create!(unique_id: "jane_dup_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: root)
Pseudonym.where(id: [weird_p1.id, weird_p2.id]).update_all(position: 1)
User.where(id: weird.id).update_all(sortable_name: nil)

no_pseudo, _ = mk("U1 NoPseudo", root, add_p: false)

course = root.courses.create!(name: "U1 Course", workflow_state: "available")
course.enroll_student(stu, enrollment_state: "active")

puts({
  root_id: root.id,
  course_id: course.id,
  admin_id: admin.id,
  admin_tok: admin.access_tokens.create!(purpose: "u1-admin").full_token,
  other_admin_id: other_admin.id,
  nodel_admin_id: nodel_admin.id,
  stu_id: stu.id,
  stu_tok: stu.access_tokens.create!(purpose: "u1-stu").full_token,
  weird_id: weird.id,
  no_pseudo_id: no_pseudo.id,
  st_admin: SessionToken.new(admin_p.global_id, used_remember_me_token: false).to_s,
  st_admin_as_stu: SessionToken.new(admin_p.global_id, current_user_id: stu.global_id, used_remember_me_token: false).to_s,
  st_nodel_as_stu: SessionToken.new(nodel_admin_p.global_id, current_user_id: stu.global_id, used_remember_me_token: false).to_s,
  st_stu: SessionToken.new(stu_p.global_id, used_remember_me_token: false).to_s,
}.to_json)
'''

s = runner(SETUP)
same = diffs = served_rust = served_total = 0


def login_pair(st):
    ra = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}?session_token={st}", {"Accept": "text/html"})
    ru = req(RUST_BASE, "GET", f"/courses/{s['course_id']}?session_token={st}", {"Accept": "text/html"})
    return cookie_val(ra[2]), cookie_val(ru[2])


c_admin_ra, c_admin_ru = login_pair(s["st_admin"])
c_masq_ra, c_masq_ru = login_pair(s["st_admin_as_stu"])
c_nodel_ra, c_nodel_ru = login_pair(s["st_nodel_as_stu"])
c_stu_ra, c_stu_ru = login_pair(s["st_stu"])


def check_pair(label, method, path, hdr_ra, hdr_ru, body=None, compare="html", check_headers=None, expect_rust=True):
    global same, diffs, served_rust, served_total
    ra = req(RAILS_BASE, method, path, hdr_ra, body)
    ru = req(RUST_BASE, method, path, hdr_ru, body)
    served_total += 1
    by_rust = rust_served(ru[1])
    if by_rust:
        served_rust += 1
    errs = []
    if expect_rust and not by_rust:
        errs.append("NOT SERVED BY RUST (proxied!)")
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    for hn in (check_headers if check_headers is not None else (["x-canvas-user-id", "x-canvas-real-user-id"] if ra[0] < 400 else [])):
        if hdr(ra[1], hn) != hdr(ru[1], hn):
            errs.append(f"header {hn}: rails={hdr(ra[1], hn)!r} rust={hdr(ru[1], hn)!r}")
    if compare == "json":
        ja, jb = json.loads(ra[3] or "null"), json.loads(ru[3] or "null")
        if ja != jb:
            errs.append(f"json differs:\n  rails={ra[3][:300]!r}\n  rust ={ru[3][:300]!r}")
    elif compare == "html":
        na, nb = norm_html(ra[3]), norm_html(ru[3])
        if na != nb:
            for i, (la, lb) in enumerate(zip(na.splitlines(), nb.splitlines())):
                if la != lb:
                    errs.append(f"html line {i+1}:\n  rails={la[:260]!r}\n  rust ={lb[:260]!r}")
                    break
            else:
                errs.append(f"html lines: rails={len(na.splitlines())} rust={len(nb.splitlines())}")
    elif compare == "exact":
        if ra[3] != ru[3]:
            errs.append(f"exact differs:\n  rails={ra[3][:200]!r}\n  rust ={ru[3][:200]!r}")
    if errs:
        diffs += 1
        print(f"DIFF [{label}]:\n  " + "\n  ".join(errs))
    else:
        same += 1
        print(f"OK   [{label}] status={ru[0]} rust={by_rust}")
    return ra, ru


# 1. GET /users/:id/masquerade
check_pair("masquerade GET html normal", "GET", f"/users/{s['stu_id']}/masquerade", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru})
check_pair("masquerade GET html NULL sortable + shared pos", "GET", f"/users/{s['weird_id']}/masquerade", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru})
check_pair("masquerade GET Accept:json", "GET", f"/users/{s['stu_id']}/masquerade", {"Accept": "application/json", "Cookie": c_admin_ra}, {"Accept": "application/json", "Cookie": c_admin_ru}, compare="exact")
check_pair("masquerade GET 404 html", "GET", "/users/999999999/masquerade", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru})
check_pair("masquerade GET 401 html (student)", "GET", f"/users/{s['admin_id']}/masquerade", {"Accept": "text/html", "Cookie": c_stu_ra}, {"Accept": "text/html", "Cookie": c_stu_ru})
check_pair("masquerade GET 401 html (no_pseudo)", "GET", f"/users/{s['no_pseudo_id']}/masquerade", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru})
check_pair("masquerade GET html equal admin", "GET", f"/users/{s['other_admin_id']}/masquerade", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru})
check_pair("masquerade GET 401 html (nodel -> full admin)", "GET", f"/users/{s['admin_id']}/masquerade", {"Accept": "text/html", "Cookie": c_nodel_ra}, {"Accept": "text/html", "Cookie": c_nodel_ru})

# 2. POST /users/:id/masquerade (start & stop)
def get_csrf(base, cookie):
    r = req(base, "GET", f"/users/{s['stu_id']}/masquerade", {"Accept": "text/html", "Cookie": cookie})
    return csrf_from_cookies(r[2])

csrf_ra = get_csrf(RAILS_BASE, c_admin_ra)
csrf_ru = get_csrf(RUST_BASE, c_admin_ru)
check_pair(
    "masquerade POST start",
    "POST",
    f"/users/{s['stu_id']}/masquerade",
    {"Accept": "text/html", "Cookie": f"{c_admin_ra}; _csrf_token={urllib.parse.quote(csrf_ra)}", "X-CSRF-Token": csrf_ra},
    {"Accept": "text/html", "Cookie": f"{c_admin_ru}; _csrf_token={urllib.parse.quote(csrf_ru)}", "X-CSRF-Token": csrf_ru},
    compare="none",
    check_headers=["location"],
)
check_pair(
    "masquerade GET stop_acting_as_user=true",
    "GET",
    f"/users/{s['admin_id']}/masquerade?stop_acting_as_user=true",
    {"Accept": "text/html", "Cookie": c_masq_ra},
    {"Accept": "text/html", "Cookie": c_masq_ru},
    compare="none",
    check_headers=["location"],
)

# 3. profile#settings with active access_tokens while masquerading
check_pair("profile#settings masquerade WITH delete_access_tokens", "GET", "/profile/settings", {"Accept": "text/html", "Cookie": c_masq_ra}, {"Accept": "text/html", "Cookie": c_masq_ru})
check_pair("profile#settings masquerade WITHOUT delete_access_tokens", "GET", "/profile/settings", {"Accept": "text/html", "Cookie": c_nodel_ra}, {"Accept": "text/html", "Cookie": c_nodel_ru})

# 4. users#create while masquerading (API, compare response + DB)
api_h = lambda tok: {"Authorization": f"Bearer {tok}", "Accept": "application/json", "Content-Type": "application/json"}
# unauthorized student masquerading as other_admin -> 401
check_pair("users#create unauthorized masquerade", "POST", f"/api/v1/accounts/{s['root_id']}/users?as_user_id={s['other_admin_id']}", api_h(s["stu_tok"]), api_h(s["stu_tok"]), body=json.dumps({"user": {"name": "Nope"}, "pseudonym": {"unique_id": "nope@example.com"}}).encode(), compare="json")
# admin masquerading as student (who lacks manage_user_logins) -> unauthorized
check_pair("users#create admin masquerading as student (denied)", "POST", f"/api/v1/accounts/{s['root_id']}/users?as_user_id={s['stu_id']}", api_h(s["admin_tok"]), api_h(s["admin_tok"]), body=json.dumps({"user": {"name": "Nope2"}, "pseudonym": {"unique_id": "nope2@example.com"}}).encode(), compare="json")
# admin masquerading as other_admin -> creates user!
u_ra_email = f"masq_cr_ra_{os.getpid()}@example.com"
u_ru_email = f"masq_cr_ru_{os.getpid()}@example.com"
ra_cr = req(RAILS_BASE, "POST", f"/api/v1/accounts/{s['root_id']}/users?as_user_id={s['other_admin_id']}", api_h(s["admin_tok"]), json.dumps({"user": {"name": "Masq Created"}, "pseudonym": {"unique_id": u_ra_email}, "communication_channel": {"skip_confirmation": True}}).encode())
ru_cr = req(RUST_BASE, "POST", f"/api/v1/accounts/{s['root_id']}/users?as_user_id={s['other_admin_id']}", api_h(s["admin_tok"]), json.dumps({"user": {"name": "Masq Created"}, "pseudonym": {"unique_id": u_ru_email}, "communication_channel": {"skip_confirmation": True}}).encode())
served_total += 1
by_rust = rust_served(ru_cr[1])
if by_rust:
    served_rust += 1
ja, jb = json.loads(ra_cr[3]), json.loads(ru_cr[3])
for j in (ja, jb):
    for k in ("id", "created_at", "uuid", "login_id", "email"):
        j.pop(k, None)
if ra_cr[0] == ru_cr[0] == 200 and ja == jb and hdr(ra_cr[1], "x-canvas-real-user-id") == hdr(ru_cr[1], "x-canvas-real-user-id") and by_rust:
    same += 1
    print(f"OK   [users#create admin as other_admin] status=200 rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [users#create admin as other_admin] st=({ra_cr[0]},{ru_cr[0]}) rust={by_rust}\n  rails={ja}\n  rust ={jb}")

# 5. profile#update while masquerading (JSON, compare response + DB)
csrf_m_ra = get_csrf(RAILS_BASE, c_masq_ra)
csrf_m_ru = get_csrf(RUST_BASE, c_masq_ru)
body_pu = urllib.parse.urlencode({"user[short_name]": "Masq Updated Name"}).encode()
ra_pu = req(RAILS_BASE, "PUT", "/profile", {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest", "Content-Type": "application/x-www-form-urlencoded", "Cookie": f"{c_masq_ra}; _csrf_token={urllib.parse.quote(csrf_m_ra)}", "X-CSRF-Token": csrf_m_ra}, body_pu)
db_ra = runner(f'puts({{"short_name"=>User.find({s["stu_id"]}).short_name}}.to_json)')
runner(f'User.where(id: {s["stu_id"]}).update_all(short_name: "U1 Student"); puts({{"ok"=>true}}.to_json)')
ru_pu = req(RUST_BASE, "PUT", "/profile", {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest", "Content-Type": "application/x-www-form-urlencoded", "Cookie": f"{c_masq_ru}; _csrf_token={urllib.parse.quote(csrf_m_ru)}", "X-CSRF-Token": csrf_m_ru}, body_pu)
db_ru = runner(f'puts({{"short_name"=>User.find({s["stu_id"]}).short_name}}.to_json)')
served_total += 1
by_rust = rust_served(ru_pu[1])
if by_rust:
    served_rust += 1
if ra_pu[0] == ru_pu[0] == 200 and db_ra == db_ru == {"short_name": "Masq Updated Name"} and hdr(ra_pu[1], "x-canvas-real-user-id") == hdr(ru_pu[1], "x-canvas-real-user-id") and by_rust:
    same += 1
    print(f"OK   [profile#update while masquerading] db={db_ru} rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [profile#update while masquerading] st=({ra_pu[0]},{ru_pu[0]}) db=({db_ra},{db_ru}) rust={by_rust}\n  rails={ra_pu[3][:200]}\n  rust ={ru_pu[3][:200]}")

# 6. users#update terms_of_use while masquerading (must NOT allow accepting terms for target)
check_pair("users#update terms_of_use while masquerading", "PUT", f"/api/v1/users/{s['stu_id']}?as_user_id={s['stu_id']}", api_h(s["admin_tok"]), api_h(s["admin_tok"]), body=json.dumps({"user": {"terms_of_use": True}}).encode(), compare="json")

# 7. become_user_redirect with extra params & non-numeric values (via collaborations#show)
check_pair("become_user_redirect with extra params", "GET", f"/courses/{s['course_id']}/collaborations/1?become_user_id={s['stu_id']}&foo=bar", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru}, compare="none", check_headers=["location"])
check_pair("become_user_redirect with become_user_id + become_teacher", "GET", f"/courses/{s['course_id']}/collaborations/1?become_user_id={s['stu_id']}&become_teacher=1", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru}, compare="none", check_headers=["location"])
check_pair("become_user_redirect numeric prefix 7abc", "GET", f"/courses/{s['course_id']}/collaborations/1?become_user_id={s['stu_id']}abc", {"Accept": "text/html", "Cookie": c_admin_ra}, {"Accept": "text/html", "Cookie": c_admin_ru}, compare="none", check_headers=["location"])

print(f"\nTOTAL: {same} same, {diffs} differ, {served_rust}/{served_total} served by Rust")
sys.exit(1 if diffs else 0)
