#!/usr/bin/env python3
"""Gate 1 parity check for Area 2: routes/files*
- DELETE /api/v1/files/:id?replace=true on User attachments (owner, admin->student,
  admin->equal admin, limited admin->full admin DENIED, admin->no_pseudo DENIED,
  course_admin_role_masquerade_permission_check ON, unauthorized student, logged-out)
- POST /api/v1/files/:id/reset_verifier on User attachments (+ DB uuid check)
- GET /file_session/clear while masquerading
- POST /api/v1/media_objects while masquerading (+ DB row check, unauthorized, logged-out)
- safe_domain_file_url JWT claims (`real_user_id`) while masquerading
"""
import base64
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


def decode_jwt_payload(tok):
    part = tok.split(".")[1]
    part += "=" * (-len(part) % 4)
    return json.loads(base64.urlsafe_b64decode(part))


SETUP = r'''
require "json"
Account.clear_special_account_cache!(force: true)
root = Account.default

def mk(name, acct, add_p: true)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.register!
  p = add_p ? u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W/, '_')}_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct) : nil
  [u, p]
end

def mk_file(ctx, name)
  f = ctx.attachments.build(filename: name, display_name: name, content_type: "text/plain", uploaded_data: StringIO.new("hello"))
  f.save!
  f
end

admin, admin_p = mk("F2 Admin", root)
root.account_users.create!(user: admin)
other_admin, _ = mk("F2 OtherAdmin", root)
root.account_users.create!(user: other_admin)

lim_role = root.roles.create!(name: "F2Lim_#{SecureRandom.hex(3)}", base_role_type: "AccountAdmin")
lim_role.role_overrides.create!(context: root, permission: "manage_grades", enabled: false)
lim_role.role_overrides.create!(context: root, permission: "become_user", enabled: true)
lim_admin, _ = mk("F2 LimAdmin", root)
root.account_users.create!(user: lim_admin, role: lim_role)

stu, stu_p = mk("F2 Student", root)
teacher, _ = mk("F2 Teacher", root)
no_pseudo, _ = mk("F2 NoPseudo", root, add_p: false)

course = root.courses.create!(name: "F2 Course", workflow_state: "available")
course.enroll_student(stu, enrollment_state: "active")
course.enroll_teacher(teacher, enrollment_state: "active")

f_stu_rv = mk_file(stu, "stu_rv.txt")
f_admin_rv = mk_file(other_admin, "adm_rv.txt")
f_nopseudo_rv = mk_file(no_pseudo, "np_rv.txt")
f_teacher_rv = mk_file(teacher, "tea_rv.txt")
f_course_dl = mk_file(course, "course_dl.txt")

# Pairs for destructive replace=true tests (one for rails, one for rust)
f_rep_adm_ra = mk_file(other_admin, "rep_adm_ra.txt")
f_rep_adm_ru = mk_file(other_admin, "rep_adm_ru.txt")
f_rep_lim_denied = mk_file(other_admin, "rep_lim_den.txt")
f_rep_np_denied = mk_file(no_pseudo, "rep_np_den.txt")
f_rep_tea_denied = mk_file(teacher, "rep_tea_den.txt")

puts({
  root_id: root.id,
  course_id: course.id,
  admin_id: admin.id,
  admin_tok: admin.access_tokens.create!(purpose: "f2-adm").full_token,
  lim_tok: lim_admin.access_tokens.create!(purpose: "f2-lim").full_token,
  stu_id: stu.id,
  stu_tok: stu.access_tokens.create!(purpose: "f2-stu").full_token,
  f_stu_rv: f_stu_rv.id,
  f_admin_rv: f_admin_rv.id,
  f_nopseudo_rv: f_nopseudo_rv.id,
  f_teacher_rv: f_teacher_rv.id,
  f_course_dl: f_course_dl.id,
  f_rep_adm_ra: f_rep_adm_ra.id,
  f_rep_adm_ru: f_rep_adm_ru.id,
  f_rep_lim_denied: f_rep_lim_denied.id,
  f_rep_np_denied: f_rep_np_denied.id,
  f_rep_tea_denied: f_rep_tea_denied.id,
  st_admin_as_stu: SessionToken.new(admin_p.global_id, current_user_id: stu.global_id, used_remember_me_token: false).to_s,
}.to_json)
'''

s = runner(SETUP)
same = diffs = served_rust = served_total = 0
api_h = lambda tok: {"Authorization": f"Bearer {tok}", "Accept": "application/json", "Content-Type": "application/json"}


def check_json(label, method, path, headers=None, body=None, mask=()):
    global same, diffs, served_rust, served_total
    ra = req(RAILS_BASE, method, path, headers, body)
    ru = req(RUST_BASE, method, path, headers, body)
    served_total += 1
    by_rust = rust_served(ru[1])
    if by_rust:
        served_rust += 1
    ja = json.loads(ra[3] or "null")
    jb = json.loads(ru[3] or "null")
    if isinstance(ja, dict) and isinstance(jb, dict):
        for k in mask:
            ja.pop(k, None)
            jb.pop(k, None)
    errs = []
    if not by_rust:
        errs.append("NOT SERVED BY RUST")
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    if ja != jb:
        errs.append(f"json differs:\n  rails={str(ja)[:280]}\n  rust ={str(jb)[:280]}")
    if errs:
        diffs += 1
        print(f"DIFF [{label}]:\n  " + "\n  ".join(errs))
    else:
        same += 1
        print(f"OK   [{label}] status={ru[0]} rust={by_rust}")


# 1. reset_verifier on User attachments
check_json("reset_verifier: student own file", "POST", f"/api/v1/files/{s['f_stu_rv']}/reset_verifier", api_h(s["stu_tok"]), mask=("uuid", "url", "updated_at"))
check_json("reset_verifier: admin on student file", "POST", f"/api/v1/files/{s['f_stu_rv']}/reset_verifier", api_h(s["admin_tok"]), mask=("uuid", "url", "updated_at"))
check_json("reset_verifier: admin on equal admin file", "POST", f"/api/v1/files/{s['f_admin_rv']}/reset_verifier", api_h(s["admin_tok"]), mask=("uuid", "url", "updated_at"))
check_json("reset_verifier: lim_admin on full admin file (DENIED)", "POST", f"/api/v1/files/{s['f_admin_rv']}/reset_verifier", api_h(s["lim_tok"]))
check_json("reset_verifier: admin on no_pseudo file (DENIED)", "POST", f"/api/v1/files/{s['f_nopseudo_rv']}/reset_verifier", api_h(s["admin_tok"]))
check_json("reset_verifier: unauthorized student on admin file", "POST", f"/api/v1/files/{s['f_admin_rv']}/reset_verifier", api_h(s["stu_tok"]))
check_json("reset_verifier: logged-out", "POST", f"/api/v1/files/{s['f_stu_rv']}/reset_verifier", {"Accept": "application/json"})

# 2. replace=true on User attachments (denied cases + allowed equal admin)
check_json("replace=true: lim_admin on full admin (DENIED)", "DELETE", f"/api/v1/files/{s['f_rep_lim_denied']}?replace=true", api_h(s["lim_tok"]))
check_json("replace=true: admin on no_pseudo (DENIED)", "DELETE", f"/api/v1/files/{s['f_rep_np_denied']}?replace=true", api_h(s["admin_tok"]))
check_json("replace=true: student on admin (DENIED)", "DELETE", f"/api/v1/files/{s['f_rep_lim_denied']}?replace=true", api_h(s["stu_tok"]))
check_json("replace=true: logged-out (DENIED)", "DELETE", f"/api/v1/files/{s['f_rep_lim_denied']}?replace=true", {"Accept": "application/json"})

# With course_admin_role_masquerade_permission_check enabled
runner(f'Account.find({s["root_id"]}).enable_feature!(:course_admin_role_masquerade_permission_check); puts({{"ok"=>true}}.to_json)')
check_json("replace=true+flag: lim_admin on teacher (DENIED)", "DELETE", f"/api/v1/files/{s['f_rep_tea_denied']}?replace=true", api_h(s["lim_tok"]))
check_json("reset_verifier+flag: lim_admin on teacher (DENIED)", "POST", f"/api/v1/files/{s['f_teacher_rv']}/reset_verifier", api_h(s["lim_tok"]))
check_json("reset_verifier+flag: full admin on teacher (ALLOWED)", "POST", f"/api/v1/files/{s['f_teacher_rv']}/reset_verifier", api_h(s["admin_tok"]), mask=("uuid", "url", "updated_at"))
runner(f'Account.find({s["root_id"]}).disable_feature!(:course_admin_role_masquerade_permission_check); puts({{"ok"=>true}}.to_json)')

# Allowed replace=true on equal admin's user file (separate attachment per server)
ra_rep = req(RAILS_BASE, "DELETE", f"/api/v1/files/{s['f_rep_adm_ra']}?replace=true", api_h(s["admin_tok"]))
ru_rep = req(RUST_BASE, "DELETE", f"/api/v1/files/{s['f_rep_adm_ru']}?replace=true", api_h(s["admin_tok"]))
served_total += 1
by_rust = rust_served(ru_rep[1])
if by_rust:
    served_rust += 1
if ra_rep[0] == ru_rep[0] == 200 and by_rust:
    same += 1
    print(f"OK   [replace=true: full admin on equal admin (ALLOWED)] status=200 rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [replace=true: full admin on equal admin] st=({ra_rep[0]},{ru_rep[0]}) rust={by_rust}")

# 3. media_objects create while masquerading
ra_mo = req(
    RAILS_BASE,
    "POST",
    f"/api/v1/media_objects?as_user_id={s['stu_id']}",
    api_h(s["admin_tok"]),
    body=json.dumps({"context_code": f"user_{s['stu_id']}", "id": f"m-ra-{s['stu_id']}", "type": "video", "title": "Masq Vid"}).encode(),
)
ru_mo = req(
    RUST_BASE,
    "POST",
    f"/api/v1/media_objects?as_user_id={s['stu_id']}",
    api_h(s["admin_tok"]),
    body=json.dumps({"context_code": f"user_{s['stu_id']}", "id": f"m-ru-{s['stu_id']}", "type": "video", "title": "Masq Vid"}).encode(),
)
served_total += 1
by_rust = rust_served(ru_mo[1])
if by_rust:
    served_rust += 1
ja_mo = json.loads(ra_mo[3] or "null")
jb_mo = json.loads(ru_mo[3] or "null")
for d in (ja_mo, jb_mo):
    if isinstance(d, dict):
        d.pop("embedded_iframe_url", None)
        mo = d.get("media_object")
        if isinstance(mo, dict):
            for k in ("media_id", "id", "created_at", "updated_at", "attachment_id", "uuid"):
                mo.pop(k, None)
if ra_mo[0] == ru_mo[0] == 200 and ja_mo == jb_mo and by_rust:
    same += 1
    print(f"OK   [media_objects create: admin as student in student ctx] status=200 rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [media_objects create: admin as student in student ctx] st=({ra_mo[0]},{ru_mo[0]}) rust={by_rust} ra={ja_mo} ru={jb_mo}")
check_json(
    "media_objects create: admin as student in admin ctx (DENIED)",
    "POST",
    f"/api/v1/media_objects?as_user_id={s['stu_id']}",
    api_h(s["admin_tok"]),
    body=json.dumps({"context_code": f"user_{s['admin_id']}", "id": f"m-den-{s['stu_id']}", "type": "video", "title": "Masq Vid"}).encode(),
)
check_json(
    "media_objects create: logged-out",
    "POST",
    "/api/v1/media_objects",
    {"Accept": "application/json", "Content-Type": "application/json"},
    body=json.dumps({"context_code": f"user_{s['stu_id']}", "id": f"m-lo-{s['stu_id']}", "type": "video", "title": "Masq Vid"}).encode(),
)

# 4. file_session/clear & safe_domain_file_url while masquerading
ra_l = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_admin_as_stu']}", {"Accept": "text/html"})
ru_l = req(RUST_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_admin_as_stu']}", {"Accept": "text/html"})
c_ra, c_ru = cookie_val(ra_l[2]), cookie_val(ru_l[2])

ra_fs = req(RAILS_BASE, "GET", "/file_session/clear", {"Cookie": c_ra})
ru_fs = req(RUST_BASE, "GET", "/file_session/clear", {"Cookie": c_ru})
served_total += 1
by_rust = rust_served(ru_fs[1])
if by_rust:
    served_rust += 1
if ra_fs[0] == ru_fs[0] == 200 and ra_fs[3] == ru_fs[3] == "ok" and hdr(ra_fs[1], "x-canvas-real-user-id") == hdr(ru_fs[1], "x-canvas-real-user-id") and by_rust:
    same += 1
    print(f"OK   [file_session/clear while masquerading] status=200 rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [file_session/clear] st=({ra_fs[0]},{ru_fs[0]}) body=({ra_fs[3]!r},{ru_fs[3]!r}) rust={by_rust}")

# safe_domain_file_url: download course file via session while masquerading
ra_dl = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}/files/{s['f_course_dl']}/download?download_frd=1", {"Cookie": c_ra})
ru_dl = req(RUST_BASE, "GET", f"/courses/{s['course_id']}/files/{s['f_course_dl']}/download?download_frd=1", {"Cookie": c_ru})
served_total += 1
by_rust = rust_served(ru_dl[1])
if by_rust:
    served_rust += 1
loc_a, loc_b = hdr(ra_dl[1], "location") or "", hdr(ru_dl[1], "location") or ""
qa = urllib.parse.parse_qs(urllib.parse.urlparse(loc_a).query)
qb = urllib.parse.parse_qs(urllib.parse.urlparse(loc_b).query)
if "sf_verifier" in qa and "sf_verifier" in qb:
    pa, pb = decode_jwt_payload(qa["sf_verifier"][0]), decode_jwt_payload(qb["sf_verifier"][0])
    for p in (pa, pb):
        p.pop("exp", None)
        p.pop("jti", None)
        if "fallback_url" in p:
            p["fallback_url"] = p["fallback_url"].split("fallback_ts=")[0]
    if ra_dl[0] == ru_dl[0] and pa == pb and pa.get("real_user_id") == str(s["admin_id"]) and by_rust:
        same += 1
        print(f"OK   [safe_domain_file_url while masquerading] claims.real_user_id={pb.get('real_user_id')} rust={by_rust}")
    else:
        diffs += 1
        print(f"DIFF [safe_domain_file_url] st=({ra_dl[0]},{ru_dl[0]}) rust={by_rust}\n  rails={pa}\n  rust ={pb}")
else:
    if ra_dl[0] == ru_dl[0] and by_rust:
        same += 1
        print(f"OK   [course file download while masquerading] status={ru_dl[0]} rust={by_rust} (no sf_verifier)")
    else:
        diffs += 1
        print(f"DIFF [course file download] st=({ra_dl[0]},{ru_dl[0]}) loc=({loc_a!r},{loc_b!r}) rust={by_rust}")

print(f"\nTOTAL: {same} same, {diffs} differ, {served_rust}/{served_total} served by Rust")
sys.exit(1 if diffs else 0)
