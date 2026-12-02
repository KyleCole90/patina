#!/usr/bin/env python3
"""Gate 1 for Batch 3 controllers (35 routes):
  7. authentication_providers (7 routes)
  8. accounts (19 routes)
  9. login/saml (9 routes)

Every controller tests authorized user, refused user (non-admin), sub-account
admin where root-only, and logged-out request. Verifies HTTP parity, DB row
parity on writes, and `served="rust"` on every request.
"""
import base64
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
import zlib

SCRIPTS_DIR = "/home/kyle/dev/canvas-lms/rust/scripts"
sys.path.insert(0, SCRIPTS_DIR)
from served import rust_served

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 12
RAILS_CTR = os.environ.get("CANVAS_TEST_SERVER_NAME", f"canvas-test-server-{SLOT}")
RUST_CTR = os.environ.get("CANVAS_RUST_SERVER_NAME", f"canvas-rust-test-server-{SLOT}")


def ip(ctr):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", ctr],
        text=True,
    ).strip()


RAILS_BASE = f"http://{ip(RAILS_CTR)}:3000"
RUST_BASE = f"http://{ip(RUST_CTR)}:3000"


class NoRedir(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw):
        return None


OPENER = urllib.request.build_opener(NoRedir)


def runner(code):
    p = subprocess.run(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_CTR, "bundle", "exec", "rails", "runner", code],
        text=True,
        capture_output=True,
    )
    if p.returncode != 0:
        raise RuntimeError(f"rails runner failed:\n{p.stdout}\n{p.stderr}")
    return json.loads(p.stdout.strip().splitlines()[-1])


def req(base, method, path, headers=None, body=None):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1"}
    if headers:
        h.update(headers)
    data = body.encode("utf-8") if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, method=method, headers=h)
    try:
        resp = OPENER.open(r, timeout=20)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read().decode("utf-8", "replace")


SETUP = r'''
require "json"
Account.clear_special_account_cache!(force: true)
sa = Account.site_admin
root = Account.default
root.sub_accounts.where(name: "B3 SubAccount").update_all(workflow_state: "deleted")
sub = root.sub_accounts.create!(name: "B3 SubAccount")
c1 = root.courses.create!(name: "B3 Course", workflow_state: "available")

def mk_user(name, acct)
  u = User.create!(name: name); u.register!
  p = u.pseudonyms.create!(unique_id: "b3_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct)
  t = u.access_tokens.create!(purpose: "b3")
  [u, p, t]
end

u_root, p_root, t_root = mk_user("B3 RootAdmin", root)
root.account_users.create!(user: u_root)

u_sub, p_sub, t_sub = mk_user("B3 SubAdmin", root)
sub.account_users.create!(user: u_sub)

u_reg, p_reg, t_reg = mk_user("B3 Regular", root)
c1.enroll_student(u_reg, enrollment_state: "active")

u_del1, _, _ = mk_user("B3 DelOne", root)
u_del2, _, _ = mk_user("B3 DelTwo", root)
u_bulk1, _, _ = mk_user("B3 BulkOne", root)
u_bulk2, _, _ = mk_user("B3 BulkTwo", root)

# Ensure Canvas auth provider + SAML auth provider + deleted SAML provider for restore
canvas_ap = root.authentication_providers.active.where(auth_type: "canvas").first ||
  root.authentication_providers.create!(auth_type: "canvas")

root.authentication_providers.where(idp_entity_id: ["https://b3-idp.example.com", "https://b3-del-idp.example.com"]).delete_all
saml_ap = root.authentication_providers.create!(
  auth_type: "saml",
  idp_entity_id: "https://b3-idp.example.com",
  log_in_url: "https://b3-idp.example.com/sso",
  log_out_url: "https://b3-idp.example.com/slo",
  certificate_fingerprint: "AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD",
  sig_alg: false,
)

# Report snapshot for statistics_graph
ReportSnapshot.where(account: root, report_type: "counts_progressive_detailed").delete_all
rs = ReportSnapshot.new(account: root, report_type: "counts_progressive_detailed")
rs.data = {
  "monthly" => [{"year" => 2024, "month" => 1, "courses" => 10}, {"year" => 2024, "month" => 2, "courses" => 15}],
  "weekly" => [{"year" => 2024, "week" => 10, "courses" => 18}],
}
rs.save!

# Eportfolio flagged as spam for eportfolio_moderation
ep = Eportfolio.create!(user: u_reg, name: "B3 Spam Portfolio", public: false, spam_status: "flagged_as_possible_spam")

# IP filter on root account for quiz_ip_filters
root.settings[:ip_filters] = {"Campus" => ["10.0.0.0/8"]}
root.save!

puts JSON.generate({
  root_id: root.id, sub_id: sub.id, c1_id: c1.id,
  u_root: u_root.id, p_root: p_root.id, t_root: t_root.full_token,
  u_sub: u_sub.id, p_sub: p_sub.id, t_sub: t_sub.full_token,
  u_reg: u_reg.id, p_reg: p_reg.id, t_reg: t_reg.full_token,
  u_del1: u_del1.id, u_del2: u_del2.id,
  u_bulk1: u_bulk1.id, u_bulk2: u_bulk2.id,
  canvas_ap_id: canvas_ap.id, saml_ap_id: saml_ap.id,
  ep_id: ep.id,
})
'''


def norm_json(body):
    try:
        return json.loads(body)
    except Exception:
        return body


def norm_html(body):
    t = re.search(r"<title>(.*?)</title>", body, re.S)
    return {
        "title": t.group(1).strip() if t else None,
        "has_ctx_list": 'id="context_list"' in body,
        "has_reports_mount": 'id="reports_mount_point"' in body,
        "has_eport_mod": "Eportfolio Moderation" in body,
        "has_confirm_del": "Confirm Delete" in body,
    }


def norm_saml_redirect(loc):
    if not loc:
        return None
    u = urllib.parse.urlparse(loc)
    qs = urllib.parse.parse_qs(u.query)
    xml = None
    if "SAMLRequest" in qs:
        raw = base64.b64decode(qs["SAMLRequest"][0])
        xml = zlib.decompress(raw, -15).decode("utf-8", "replace")
        # strip volatile ID and IssueInstant
        xml = re.sub(r'ID="[^"]*"', 'ID="_ID"', xml)
        xml = re.sub(r'IssueInstant="[^"]*"', 'IssueInstant="TS"', xml)
    return {"base": f"{u.scheme}://{u.netloc}{u.path}", "keys": sorted(qs.keys()), "xml": xml}


def norm_saml_metadata(body):
    return re.sub(r'ID="[^"]*"', 'ID="_ID"', body).strip()


def run_suite(base, s, tag):
    rows = {}
    auth_root = {"Authorization": f"Bearer {s['t_root']}", "Accept": "application/json"}
    auth_sub = {"Authorization": f"Bearer {s['t_sub']}", "Accept": "application/json"}
    auth_reg = {"Authorization": f"Bearer {s['t_reg']}", "Accept": "application/json"}
    sess_root = {"X-Canvas-Test-Pseudonym": str(s["p_root"]), "Accept": "text/html"}
    sess_sub = {"X-Canvas-Test-Pseudonym": str(s["p_sub"]), "Accept": "text/html"}
    sess_reg = {"X-Canvas-Test-Pseudonym": str(s["p_reg"]), "Accept": "text/html"}

    def rec(name, st, h, val):
        rows[name] = (rust_served(h), st, val)

    # ---- 7. AUTHENTICATION_PROVIDERS (7 routes) ----
    for who, hd in [("root", auth_root), ("sub_refused", auth_sub), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/authentication_providers/{s['saml_ap_id']}", hd)
        rec(f"auth_prov: web show saml ({who})", st, h, norm_json(b))
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/authentication_providers/{s['canvas_ap_id']}", hd)
        rec(f"auth_prov: web show canvas ({who})", st, h, norm_json(b))

    # Restore deleted auth provider (create fresh deleted one per side)
    del_id = runner(f'''
root = Account.find({s["root_id"]})
ap = root.authentication_providers.create!(auth_type: "cas", auth_base: "https://cas-restore.example.com")
ap.destroy!
puts JSON.generate(ap.id)
''')
    for who, hd in [("sub_refused", auth_sub), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "PUT", f"/api/v1/accounts/{s['root_id']}/authentication_providers/{del_id}/restore", hd)
        rec(f"auth_prov: restore ({who})", st, h, norm_json(b))
    st, h, b = req(base, "PUT", f"/api/v1/accounts/{s['root_id']}/authentication_providers/{del_id}/restore", auth_root)
    rj = norm_json(b)
    if isinstance(rj, dict):
        rj = {k: v for k, v in rj.items() if k not in ("id", "position")}
    rec("auth_prov: restore ok", st, h, rj)
    # Restore again when already active -> 400
    st, h, b = req(base, "PUT", f"/api/v1/accounts/{s['root_id']}/authentication_providers/{del_id}/restore", auth_root)
    rec("auth_prov: restore already active 400", st, h, norm_json(b))

    # refresh_metadata: non-saml (400), saml without metadata_uri (400), refused
    st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/authentication_providers/{s['canvas_ap_id']}/refresh_metadata", auth_root)
    rec("auth_prov: refresh_metadata non-saml 400", st, h, norm_json(b))
    st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/authentication_providers/{s['saml_ap_id']}/refresh_metadata", auth_root)
    rec("auth_prov: refresh_metadata blank uri 400", st, h, norm_json(b))
    st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/authentication_providers/{s['saml_ap_id']}/refresh_metadata", auth_reg)
    rec("auth_prov: refresh_metadata refused", st, h, norm_json(b))

    # LDAP test routes (no LDAP provider configured -> [], logins -> 400)
    for path in (
        f"/accounts/{s['root_id']}/test_ldap_binds",
        f"/accounts/{s['root_id']}/test_ldap_searches",
        f"/accounts/{s['root_id']}/test_ldap_logins",
        f"/accounts/{s['root_id']}/test_ldap_logins?username=u&password=p",
    ):
        for who, hd in [("root", auth_root), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
            st, h, b = req(base, "GET", path, hd)
            rec(f"auth_prov: GET {path} ({who})", st, h, norm_json(b))
    st, h, b = req(base, "POST", f"/accounts/{s['root_id']}/test_ldap_logins",
                   {**auth_root, "Content-Type": "application/json"}, '{"username":"u","password":"p"}')
    rec("auth_prov: POST test_ldap_logins", st, h, norm_json(b))

    # ---- 8. ACCOUNTS (19 routes) ----
    for accept in ("text/html", "application/json"):
        st, h, b = req(base, "GET", "/acceptable_use_policy", {"Accept": accept})
        rec(f"accounts: acceptable_use_policy ({accept})", st, h, norm_json(b) if "json" in accept else norm_html(b))

    for who, hd in [("root", auth_root), ("reg", auth_reg), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "GET", "/api/v1/course_creation_accounts", hd)
        val = norm_json(b)
        rec(f"accounts: course_creation_accounts ({who})", st, h, sorted(x["id"] for x in val) if isinstance(val, list) else val)

        st, h, b = req(base, "GET", f"/api/v1/accounts/{s['root_id']}/terms_of_service", hd)
        rec(f"accounts: terms_of_service ({who})", st, h, norm_json(b))

        st, h, b = req(base, "GET", f"/api/v1/accounts/{s['root_id']}/help_links", hd)
        rec(f"accounts: help_links ({who})", st, h, norm_json(b))

        st, h, b = req(base, "GET", f"/api/v1/accounts/{s['root_id']}/quiz_ip_filters", hd)
        rec(f"accounts: quiz_ip_filters ({who})", st, h, norm_json(b))

    for who, hd in [("root", sess_root), ("reg", sess_reg), ("anon", {"Accept": "text/html"})]:
        st, h, b = req(base, "GET", "/accounts", hd)
        rec(f"accounts: web index html ({who})", st, h, norm_html(b) if st == 200 else h.get("location"))

    st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/courses/{s['c1_id']}", sess_reg)
    rec("accounts: courses_redirect", st, h, h.get("location"))

    for p in (f"/accounts/{s['root_id']}/search", f"/accounts/{s['root_id']}/search/users"):
        for who, hd in [("root", sess_root), ("reg_refused", sess_reg), ("anon", {"Accept": "text/html"})]:
            st, h, b = req(base, "GET", p, hd)
            rec(f"accounts: {p} ({who})", st, h, norm_html(b) if st == 200 else h.get("location"))

    for who, hd in [("root", sess_root), ("sub_refused", sess_sub), ("reg_refused", sess_reg), ("anon", {"Accept": "text/html"})]:
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/eportfolio_moderation", hd)
        rec(f"accounts: eportfolio_moderation ({who})", st, h, norm_html(b) if st == 200 else h.get("location"))
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/reports", hd)
        rec(f"accounts: reports ({who})", st, h, norm_html(b) if st == 200 else h.get("location"))

    for fmt in ("", ".json"):
        for who, hd in [("root", auth_root), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
            st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/statistics/over_time/courses{fmt}", hd)
            rec(f"accounts: statistics_graph{fmt} ({who})", st, h, norm_json(b))
    for who, hd in [
        ("root_session", {"X-Canvas-Test-Pseudonym": str(s["p_root"]), "Accept": "text/csv"}),
        ("reg_refused", {"X-Canvas-Test-Pseudonym": str(s["p_reg"]), "Accept": "text/csv"}),
        ("bearer_refused", {"Authorization": f"Bearer {s['t_root']}", "Accept": "text/csv"}),
        ("anon", {"Accept": "text/csv"}),
    ]:
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/statistics/over_time/courses.csv", hd)
        rec(f"accounts: statistics_graph.csv ({who})", st, h, (h.get("content-type"), h.get("content-disposition"), b))

    for who, hd in [("root", auth_root), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/turnitin_confirmation", hd)
        rec(f"accounts: turnitin_confirmation ({who})", st, h, norm_json(b))

    # confirm_delete_user, web remove_user, restore_user
    target_uid = s["u_del1"] if tag == "rails" else s["u_del2"]
    for who, hd in [("root", sess_root), ("sub_refused", sess_sub), ("reg_refused", sess_reg), ("anon", {"Accept": "text/html"})]:
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/users/{target_uid}/delete", hd)
        rec(f"accounts: confirm_delete_user ({who})", st, h, norm_html(b) if st == 200 else h.get("location"))
    # Refused web delete
    st, h, b = req(base, "DELETE", f"/accounts/{s['root_id']}/users/{target_uid}", sess_reg)
    rec("accounts: web remove_user refused", st, h, h.get("location"))
    # Authorized web delete
    st, h, b = req(base, "DELETE", f"/accounts/{s['root_id']}/users/{target_uid}", sess_root)
    rec("accounts: web remove_user ok", st, h, h.get("location"))
    del_db = runner(f'puts JSON.generate([Pseudonym.where(user_id: {target_uid}, account_id: {s["root_id"]}).pluck(:workflow_state), UserAccountAssociation.where(user_id: {target_uid}, account_id: {s["root_id"]}).count])')
    rec("accounts: web remove_user db", 200, {}, del_db)
    # Restore user (refused + authorized)
    st, h, b = req(base, "PUT", f"/api/v1/accounts/{s['root_id']}/users/{target_uid}/restore", auth_reg)
    rec("accounts: restore_user refused", st, h, norm_json(b))
    st, h, b = req(base, "PUT", f"/api/v1/accounts/{s['root_id']}/users/{target_uid}/restore", auth_root)
    ru = norm_json(b)
    rec("accounts: restore_user ok", st, h, ru.get("id") == target_uid if isinstance(ru, dict) else ru)
    res_db = runner(f'puts JSON.generate([Pseudonym.where(user_id: {target_uid}, account_id: {s["root_id"]}).pluck(:workflow_state), UserAccountAssociation.where(user_id: {target_uid}, account_id: {s["root_id"]}).count])')
    rec("accounts: restore_user db", 200, {}, res_db)

    # Bulk update_users & remove_users (refused + >100 error + valid progress)
    buid = s["u_bulk1"] if tag == "rails" else s["u_bulk2"]
    for meth, p, body in [
        ("PUT", f"/api/v1/accounts/{s['root_id']}/users/bulk_update", json.dumps({"user_ids": [buid], "user": {"event": "suspend"}})),
        ("DELETE", f"/api/v1/accounts/{s['root_id']}/users", json.dumps({"user_ids": [buid]})),
    ]:
        for who, hd in [("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
            st, h, b = req(base, meth, p, {**hd, "Content-Type": "application/json"}, body)
            rec(f"accounts: {meth} {p} ({who})", st, h, norm_json(b))
        st, h, b = req(base, meth, p, {**auth_root, "Content-Type": "application/json"}, body)
        pj = norm_json(b)
        rec(f"accounts: {meth} {p} ok", st, h, (pj.get("tag"), pj.get("workflow_state")) if isinstance(pj, dict) else pj)

    # ---- 9. LOGIN/SAML (9 routes) ----
    st, h, b = req(base, "GET", "/saml2")
    rec("saml: metadata /saml2", st, h, (h.get("content-type"), norm_saml_metadata(b)))

    for p in ("/login/saml", f"/login/saml/{s['saml_ap_id']}"):
        st, h, b = req(base, "GET", p)
        rec(f"saml: GET {p}", st, h, norm_saml_redirect(h.get("location")))

    for p in ("/login/saml", "/saml_consume"):
        st, h, b = req(base, "POST", p, {"Content-Type": "application/x-www-form-urlencoded"}, "SAMLResponse=invalid")
        rec(f"saml: POST {p} invalid", st, h, b)

    for meth, p in (("GET", "/login/saml/logout"), ("POST", "/login/saml/logout"), ("GET", "/saml_logout")):
        st, h, b = req(base, meth, p)
        rec(f"saml: {meth} {p} invalid", st, h, b)

    st, h, b = req(base, "GET", "/saml_observee")
    rec("saml: GET /saml_observee", st, h, h.get("location"))

    return rows


s = runner(SETUP)
ra = run_suite(RAILS_BASE, s, "rails")
ru = run_suite(RUST_BASE, s, "rust")

diffs = 0
not_rust = 0
for k in ra:
    r_val = ra[k][1:]
    by_rust = ru[k][0]
    u_val = ru[k][1:]
    if not by_rust and not k.endswith(" db"):
        not_rust += 1
    if r_val == u_val:
        print(f"OK   [{('rust' if by_rust else 'PROXY')}] {k}")
    else:
        diffs += 1
        print(f"DIFF [{('rust' if by_rust else 'PROXY')}] {k}\n  rails: {r_val}\n  rust : {u_val}")

total = len(ra)
print(f"\nBatch 3 Gate 1: {total - diffs}/{total} identical ({total - not_rust}/{total} served by Rust)")
sys.exit(1 if diffs or not_rust else 0)
