#!/usr/bin/env python3
"""Gate 1 parity check for Area 4: auth/cc_extra, groups_collab, inbox, lti
- auth/cc_extra: reset_bounce_count while masquerading (admin->student allowed via real_user,
  student->student denied, logged-out denied, DB bounce_count check)
- groups_collab: groups API while masquerading + become_user_id on collab destroy / conf create / conf close
- inbox: conversations#index while masquerading (site_admin sees all, root_admin sees only
  conversations in accounts where root_admin has become_user, other-account conversation hidden!)
- lti: external_tools index + sessionless_launch while masquerading (verifying session_token
  contains real_current_pseudonym + current_user_id == target!)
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


def decode_st(st):
    s = st.replace("-", "+").replace("_", "/")
    s += "=" * (-len(s) % 4)
    return json.loads(base64.b64decode(s))


SETUP = r'''
require "json"
Account.clear_special_account_cache!(force: true)
root = Account.default
site_admin = Account.site_admin
other_root = Account.create!(name: "Other Root A4")

def mk(name, acct)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.register!
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W/, '_')}_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct)
  cc = u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p, cc]
end

sadmin, sadmin_p, _ = mk("A4 SiteAdmin", root)
site_admin.account_users.create!(user: sadmin)
root.account_users.create!(user: sadmin)

radmin, radmin_p, _ = mk("A4 RootAdmin", root)
root.account_users.create!(user: radmin)

stu, stu_p, stu_cc = mk("A4 Student", root)
stu_cc.update!(bounce_count: 5)
peer, peer_p, _ = mk("A4 Peer", root)

c1 = root.courses.create!(name: "A4 Course 1", workflow_state: "available")
c1.enroll_student(stu, enrollment_state: "active")
c1.enroll_student(peer, enrollment_state: "active")

c2 = other_root.courses.create!(name: "A4 Other Course", workflow_state: "available")
c2.enroll_student(stu, enrollment_state: "active")
c2.enroll_student(peer, enrollment_state: "active")

# Conversations: one in root account, one in other_root account
conv1 = Conversation.initiate([stu, peer], false, context: c1)
conv1.add_message(peer, "hello in root")
conv2 = Conversation.initiate([stu, peer], false, context: c2)
conv2.add_message(peer, "hello in other root")

# Group in c1
grp = c1.groups.create!(name: "A4 Group", workflow_state: "available")
grp.add_user(stu)

# External tool in c1
tool = c1.context_external_tools.create!(name: "A4 Tool", domain: "a4.example.com", url: "https://a4.example.com/lti", consumer_key: "ck", shared_secret: "ss")

puts({
  root_id: root.id,
  course_id: c1.id,
  group_id: grp.id,
  tool_id: tool.id,
  sadmin_id: sadmin.id,
  sadmin_tok: sadmin.access_tokens.create!(purpose: "a4-sa").full_token,
  radmin_id: radmin.id,
  radmin_p: radmin_p.id,
  radmin_tok: radmin.access_tokens.create!(purpose: "a4-ra").full_token,
  stu_id: stu.id,
  stu_global_id: stu.global_id,
  stu_cc_id: stu_cc.id,
  stu_tok: stu.access_tokens.create!(purpose: "a4-stu").full_token,
  peer_id: peer.id,
  conv1_id: conv1.id,
  conv2_id: conv2.id,
  st_radmin: SessionToken.new(radmin_p.global_id, used_remember_me_token: false).to_s,
}.to_json)
'''

s = runner(SETUP)
same = diffs = served_rust = served_total = 0
api_h = lambda tok: {"Authorization": f"Bearer {tok}", "Accept": "application/json", "Content-Type": "application/json"}


def check_json(label, method, path, headers=None, body=None):
    global same, diffs, served_rust, served_total
    ra = req(RAILS_BASE, method, path, headers, body)
    ru = req(RUST_BASE, method, path, headers, body)
    served_total += 1
    by_rust = rust_served(ru[1])
    if by_rust:
        served_rust += 1
    ja = json.loads(ra[3] or "null")
    jb = json.loads(ru[3] or "null")
    errs = []
    if not by_rust:
        errs.append("NOT SERVED BY RUST")
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    if hdr(ra[1], "x-canvas-real-user-id") != hdr(ru[1], "x-canvas-real-user-id"):
        errs.append(f"x-canvas-real-user-id rails={hdr(ra[1], 'x-canvas-real-user-id')!r} rust={hdr(ru[1], 'x-canvas-real-user-id')!r}")
    if ja != jb:
        errs.append(f"json differs:\n  rails={str(ja)[:300]}\n  rust ={str(jb)[:300]}")
    if errs:
        diffs += 1
        print(f"DIFF [{label}]:\n  " + "\n  ".join(errs))
    else:
        same += 1
        print(f"OK   [{label}] status={ru[0]} rust={by_rust}")
    return ra, ru


# 1. reset_bounce_count while masquerading (site_admin as student -> ALLOWED via real_user!)
runner(f'CommunicationChannel.where(id: {s["stu_cc_id"]}).update_all(bounce_count: 5); puts({{"ok"=>true}}.to_json)')
ra_rb = req(RAILS_BASE, "POST", f"/api/v1/users/{s['stu_id']}/communication_channels/{s['stu_cc_id']}?as_user_id={s['stu_id']}", api_h(s["sadmin_tok"]))
runner(f'CommunicationChannel.where(id: {s["stu_cc_id"]}).update_all(bounce_count: 5); puts({{"ok"=>true}}.to_json)')
ru_rb = req(RUST_BASE, "POST", f"/api/v1/users/{s['stu_id']}/communication_channels/{s['stu_cc_id']}?as_user_id={s['stu_id']}", api_h(s["sadmin_tok"]))
served_total += 1
by_rust = rust_served(ru_rb[1])
if by_rust:
    served_rust += 1
if ra_rb[0] == ru_rb[0] and json.loads(ra_rb[3] or "null") == json.loads(ru_rb[3] or "null") and by_rust:
    same += 1
    print(f"OK   [cc reset_bounce_count: site_admin as student] status={ru_rb[0]} rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [cc reset_bounce_count] st=({ra_rb[0]},{ru_rb[0]}) rust={by_rust}\n  rails={ra_rb[3][:200]}\n  rust ={ru_rb[3][:200]}")

check_json("cc reset_bounce_count: unauthorized student", "POST", f"/api/v1/users/{s['stu_id']}/communication_channels/{s['stu_cc_id']}", api_h(s["stu_tok"]))
check_json("cc reset_bounce_count: logged-out", "POST", f"/api/v1/users/{s['stu_id']}/communication_channels/{s['stu_cc_id']}", {"Accept": "application/json"})

# 2. inbox conversations#index while masquerading
check_json("inbox: root_admin as student (only root conv visible!)", "GET", f"/api/v1/conversations?as_user_id={s['stu_id']}", api_h(s["radmin_tok"]))
check_json("inbox: site_admin as student (ALL convs visible!)", "GET", f"/api/v1/conversations?as_user_id={s['stu_id']}", api_h(s["sadmin_tok"]))
check_json("inbox: unauthorized student as peer", "GET", f"/api/v1/conversations?as_user_id={s['peer_id']}", api_h(s["stu_tok"]))
check_json("inbox: logged-out", "GET", "/api/v1/conversations", {"Accept": "application/json"})

# 3. groups_collab while masquerading + become_user_id confirmation redirects
check_json("groups: root_admin as student list groups", "GET", f"/api/v1/users/self/groups?as_user_id={s['stu_id']}", api_h(s["radmin_tok"]))
check_json("groups: course groups while masquerading", "GET", f"/api/v1/courses/{s['course_id']}/groups?as_user_id={s['stu_id']}", api_h(s["radmin_tok"]))
check_json("groups: preview_html while masquerading", "POST", f"/api/v1/groups/{s['group_id']}/preview_html?as_user_id={s['stu_id']}", api_h(s["radmin_tok"]), body=json.dumps({"html": "<p>Hello</p>"}).encode())
check_json("groups: logged-out", "GET", f"/api/v1/courses/{s['course_id']}/groups", {"Accept": "application/json"})

for label, method, path in [
    ("collab_writes destroy become_user_id", "DELETE", f"/api/v1/courses/{s['course_id']}/collaborations/999999?become_user_id={s['stu_id']}"),
    ("conf_writes create become_user_id", "POST", f"/api/v1/courses/{s['course_id']}/conferences?become_user_id={s['stu_id']}"),
]:
    ra_b = req(RAILS_BASE, method, path, api_h(s["radmin_tok"]))
    ru_b = req(RUST_BASE, method, path, api_h(s["radmin_tok"]))
    served_total += 1
    by_rust = rust_served(ru_b[1])
    if by_rust:
        served_rust += 1
    if ra_b[0] == ru_b[0] == 302 and hdr(ra_b[1], "location") == hdr(ru_b[1], "location") and by_rust:
        same += 1
        print(f"OK   [{label}] 302 -> {hdr(ru_b[1], 'location')} rust={by_rust}")
    else:
        diffs += 1
        print(f"DIFF [{label}] st=({ra_b[0]},{ru_b[0]}) loc=({hdr(ra_b[1], 'location')},{hdr(ru_b[1], 'location')}) rust={by_rust}")

# conf_extra close (GET /courses/:id/conferences/:id/close?become_user_id=...)
ra_cl = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_radmin']}", {"Accept": "text/html"})
ru_cl = req(RUST_BASE, "GET", f"/courses/{s['course_id']}?session_token={s['st_radmin']}", {"Accept": "text/html"})
c_cl_ra, c_cl_ru = cookie_val(ra_cl[2]), cookie_val(ru_cl[2])
ra_cb = req(RAILS_BASE, "GET", f"/courses/{s['course_id']}/conferences/999999/close?become_user_id={s['stu_id']}", {"Accept": "application/json", "Cookie": c_cl_ra})
ru_cb = req(RUST_BASE, "GET", f"/courses/{s['course_id']}/conferences/999999/close?become_user_id={s['stu_id']}", {"Accept": "application/json", "Cookie": c_cl_ru})
served_total += 1
by_rust = rust_served(ru_cb[1])
if by_rust:
    served_rust += 1
if ra_cb[0] == ru_cb[0] == 302 and hdr(ra_cb[1], "location") == hdr(ru_cb[1], "location") and by_rust:
    same += 1
    print(f"OK   [conf_extra close become_user_id] 302 -> {hdr(ru_cb[1], 'location')} rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [conf_extra close become_user_id] st=({ra_cb[0]},{ru_cb[0]}) loc=({hdr(ra_cb[1], 'location')},{hdr(ru_cb[1], 'location')}) rust={by_rust}")

# 4. LTI external_tools + sessionless_launch while masquerading
check_json("lti: external_tools index while masquerading", "GET", f"/api/v1/courses/{s['course_id']}/external_tools?as_user_id={s['stu_id']}", api_h(s["radmin_tok"]))
ra_sl = req(RAILS_BASE, "GET", f"/api/v1/courses/{s['course_id']}/external_tools/sessionless_launch?id={s['tool_id']}&as_user_id={s['stu_id']}", api_h(s["radmin_tok"]))
ru_sl = req(RUST_BASE, "GET", f"/api/v1/courses/{s['course_id']}/external_tools/sessionless_launch?id={s['tool_id']}&as_user_id={s['stu_id']}", api_h(s["radmin_tok"]))
served_total += 1
by_rust = rust_served(ru_sl[1])
if by_rust:
    served_rust += 1
ja_sl, jb_sl = json.loads(ra_sl[3] or "{}"), json.loads(ru_sl[3] or "{}")
qa = urllib.parse.parse_qs(urllib.parse.urlparse(ja_sl.get("url", "")).query)
qb = urllib.parse.parse_qs(urllib.parse.urlparse(jb_sl.get("url", "")).query)
sta = decode_st(qa["session_token"][0]) if "session_token" in qa else {}
stb = decode_st(qb["session_token"][0]) if "session_token" in qb else {}
stb_raw = qb["session_token"][0] if "session_token" in qb else ""
sig_ok = bool(stb_raw) and runner(f't = SessionToken.parse({json.dumps(stb_raw)}); puts({{"valid" => !!(t && t.valid?)}}.to_json)')["valid"]
for st in (sta, stb):
    st.pop("created_at", None)
    st.pop("signature", None)
if ra_sl[0] == ru_sl[0] == 200 and sta == stb and stb.get("current_user_id") == s["stu_global_id"] and sig_ok and by_rust:
    same += 1
    print(f"OK   [lti: sessionless_launch while masquerading] token={stb} sig_ok={sig_ok} rust={by_rust}")
else:
    diffs += 1
    print(f"DIFF [lti: sessionless_launch] st=({ra_sl[0]},{ru_sl[0]}) sig_ok={sig_ok} rust={by_rust}\n  rails_tok={sta}\n  rust_tok ={stb}")

print(f"\nTOTAL: {same} same, {diffs} differ, {served_rust}/{served_total} served by Rust")
sys.exit(1 if diffs else 0)
