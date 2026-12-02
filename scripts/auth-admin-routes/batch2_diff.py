#!/usr/bin/env python3
"""Gate 1 for Batch 2 controllers (48 routes):
  1. info (11 routes)
  2. jobs_v2 (6 routes)
  3. release_notes (7 routes)
  4. rate_limiting_settings (7 routes)
  5. role_overrides (8 routes)
  6. page_views (9 routes)

Every controller tests: authorized user, refused user (non-admin), sub-account
admin where root/site-admin-only, and logged-out request. Verifies HTTP parity,
DB row parity on writes, and `served="rust"` on every request.
"""
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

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
sub = root.sub_accounts.create!(name: "B2 SubAccount")

def mk_user(name, acct)
  u = User.create!(name: name); u.register!
  p = u.pseudonyms.create!(unique_id: "b2_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: acct)
  t = u.access_tokens.create!(purpose: "b2")
  [u, p, t]
end

u_sa, p_sa, t_sa = mk_user("B2 SiteAdmin", sa)
sa.account_users.create!(user: u_sa)
# Grant manage_rate_limiting to AccountAdmin on site_admin so site_admin user can manage rate limits
sa_admin_role = Role.get_built_in_role("AccountAdmin", root_account_id: sa.id)
RoleOverride.manage_role_override(sa, sa_admin_role, "manage_rate_limiting", override: true)

u_root, p_root, t_root = mk_user("B2 RootAdmin", root)
root.account_users.create!(user: u_root)

u_sub, p_sub, t_sub = mk_user("B2 SubAdmin", root)
sub.account_users.create!(user: u_sub)

u_reg, p_reg, t_reg = mk_user("B2 Regular", root)

# Message for /mr/:id
msg = Message.create!(to: "test@example.com", subject: "sub", body: "body", url: "http://127.0.0.1:3000/courses/1")
msg_no_url = Message.create!(to: "test@example.com", subject: "sub2", body: "body2", url: nil)
sig_ok = AssetSignature.generate(msg)
sig_no_url = AssetSignature.generate(msg_no_url)

# Stuck strand and stuck singleton in delayed_jobs
Delayed::Job.where("strand LIKE 'b2_stuck_%' OR singleton LIKE 'b2_stuck_%'").delete_all
Delayed::Job.create!(handler: "--- !ruby/object:Object {}", run_at: Time.now.utc, strand: "b2_stuck_strand_1", next_in_strand: false)
Delayed::Job.create!(handler: "--- !ruby/object:Object {}", run_at: Time.now.utc, singleton: "b2_stuck_sing_1", next_in_strand: false)

# Page views for u_reg
PageView.where(user_id: u_reg.id).delete_all
pv1 = PageView.create!(
  request_id: SecureRandom.uuid, user: u_reg, account: root,
  url: "http://127.0.0.1:3000/courses", controller: "courses", action: "index",
  http_method: "GET", remote_ip: "127.0.0.1", interaction_seconds: 5.5,
  render_time: 0.12, user_request: true, participated: false,
  created_at: Time.utc(2025, 6, 1, 12, 0, 0)
)

# Clean old test rate limit configs
OAuthClientConfig.where(root_account: sa).where("identifier LIKE 'b2-%'").delete_all

puts JSON.generate({
  sa_id: sa.id, root_id: root.id, sub_id: sub.id,
  u_sa: u_sa.id, p_sa: p_sa.id, t_sa: t_sa.full_token,
  u_root: u_root.id, p_root: p_root.id, t_root: t_root.full_token,
  u_sub: u_sub.id, p_sub: p_sub.id, t_sub: t_sub.full_token,
  u_reg: u_reg.id, p_reg: p_reg.id, t_reg: t_reg.full_token,
  sig_ok: sig_ok, sig_no_url: sig_no_url,
  pv1_id: pv1.request_id,
})
'''


def norm_html_title_and_env(body):
    title = re.search(r"<title>(.*?)</title>", body, re.S)
    env_m = re.search(r"ENV\s*=\s*(\{.*?\});", body, re.S)
    env = None
    if env_m:
        try:
            d = json.loads(env_m.group(1))
            # keep route-specific keys, drop volatile csrf/timestamps
            env = {k: d[k] for k in sorted(d) if k in (
                "ACCOUNT", "manage_jobs", "jobs_scope_filter",
                "release_notes_langs", "release_notes_envs",
                "ACCOUNT_ENABLE_ALERTS", "active_context_tab",
            )}
        except Exception:
            env = "PARSE_ERR"
    return {
        "title": title.group(1).strip() if title else None,
        "env": env,
        "has_rate_mount": 'id="rate_limiting_settings_mount"' in body,
        "has_not_found": "Page Not Found" in body,
    }


def norm_readiness(body):
    d = json.loads(body)
    def strip_times(comps):
        return [{"name": c["name"], "status": c["status"], "message": c["message"]} for c in comps]
    out = {"status": d["status"]}
    if "components" in d:
        out["components"] = strip_times(d["components"])
    if "readiness" in d:
        out["readiness"] = {"status": d["readiness"]["status"], "components": strip_times(d["readiness"]["components"])}
        out["critical"] = strip_times(d["critical"])
        out["secondary"] = strip_times(d["secondary"])
    return out


def norm_json(body):
    try:
        return json.loads(body)
    except Exception:
        return body


def run_suite(base, s, tag):
    rows = {}
    auth_sa = {"Authorization": f"Bearer {s['t_sa']}", "Accept": "application/json"}
    auth_root = {"Authorization": f"Bearer {s['t_root']}", "Accept": "application/json"}
    auth_sub = {"Authorization": f"Bearer {s['t_sub']}", "Accept": "application/json"}
    auth_reg = {"Authorization": f"Bearer {s['t_reg']}", "Accept": "application/json"}
    sess_sa = {"X-Canvas-Test-Pseudonym": str(s["p_sa"]), "Accept": "text/html"}
    sess_root = {"X-Canvas-Test-Pseudonym": str(s["p_root"]), "Accept": "text/html"}
    sess_sub = {"X-Canvas-Test-Pseudonym": str(s["p_sub"]), "Accept": "text/html"}
    sess_reg = {"X-Canvas-Test-Pseudonym": str(s["p_reg"]), "Accept": "text/html"}

    def rec(name, st, h, val):
        rows[name] = (rust_served(h), st, val)

    # ---- 1. INFO (11 routes) ----
    st, h, b = req(base, "GET", "/browserconfig.xml")
    rec("info: browserconfig.xml", st, h, (h.get("cache-control"), b))

    st, h, b = req(base, "GET", "/web-app-manifest/manifest.json")
    rec("info: manifest.json", st, h, norm_json(b))

    st, h, b = req(base, "GET", "/shard_info")
    rec("info: shard_info", st, h, norm_json(b))

    st, h, b = req(base, "GET", "/health_prognosis")
    rec("info: health_prognosis", st, h, norm_json(b))

    for p in ("/readiness", "/internal/readiness", "/deep"):
        st, h, b = req(base, "GET", p)
        rec(f"info: {p}", st, h, norm_readiness(b))

    st, h, b = req(base, "GET", "/live_events/heartbeat")
    rec("info: live_events/heartbeat", st, h, (b.startswith("heartbeat event sent at "), h.get("content-type")))

    for lbl, sig in [("valid", s["sig_ok"]), ("no_url", s["sig_no_url"]), ("bad_sig", "1-deadbeef")]:
        st, h, b = req(base, "GET", f"/mr/{sig}")
        rec(f"info: mr/{lbl}", st, h, h.get("location"))

    st, h, b = req(base, "GET", "/test_error", {"Accept": "text/html"})
    rec("info: test_error default 404", st, h, norm_html_title_and_env(b)["has_not_found"])
    st, h, b = req(base, "GET", "/test_error?status=401", {"Accept": "application/json"})
    rec("info: test_error 401 json", st, h, norm_json(b))
    st, h, b = req(base, "GET", "/test_error?status=404&message=1", {"Accept": "text/html"})
    rec("info: test_error 404 msg", st, h, "(test_error message details)" in b)
    st, h, b = req(base, "GET", "/test_error?status=422", {"Accept": "text/html"})
    rec("info: test_error 422", st, h, "Session Timeout" in b)
    st, h, b = req(base, "GET", "/styleguide", {"Accept": "text/html"})
    rec("info: styleguide", st, h, norm_html_title_and_env(b)["title"])

    # ---- 2. JOBS_V2 (6 routes) ----
    for who, hd in [("sa", auth_sa), ("root_refused", auth_root), ("sub_refused", auth_sub), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "GET", "/api/v1/jobs2/clusters", hd)
        val = norm_json(b)
        if st == 200 and isinstance(val, list):
            # normalize dynamic job counts shape
            val = [{"id": x["id"], "database_server_id": x["database_server_id"], "domain": x["domain"],
                    "block_stranded_shard_ids": x["block_stranded_shard_ids"], "jobs_held_shard_ids": x["jobs_held_shard_ids"],
                    "count_keys": sorted(x["counts"].keys())} for x in val]
        rec(f"jobs_v2: clusters ({who})", st, h, val)

        st, h, b = req(base, "GET", "/api/v1/jobs2/stuck/strands", hd)
        rec(f"jobs_v2: stuck/strands ({who})", st, h, norm_json(b))

        st, h, b = req(base, "GET", "/api/v1/jobs2/stuck/singletons", hd)
        rec(f"jobs_v2: stuck/singletons ({who})", st, h, norm_json(b))

    for who, hd in [("sa", sess_sa), ("root_refused", sess_root), ("reg_refused", sess_reg), ("anon", {"Accept": "text/html"})]:
        st, h, b = req(base, "GET", "/jobs", hd)
        rec(f"jobs_v2: /jobs ({who})", st, h, h.get("location"))
        st, h, b = req(base, "GET", "/jobs_v2", hd)
        rec(f"jobs_v2: /jobs_v2 ({who})", st, h, norm_html_title_and_env(b) if st == 200 else h.get("location"))
        st, h, b = req(base, "GET", "/job_stats", hd)
        rec(f"jobs_v2: /job_stats ({who})", st, h, norm_html_title_and_env(b) if st == 200 else h.get("location"))

    # ---- 3. RELEASE_NOTES (7 routes) ----
    for who, hd in [("sa", sess_sa), ("root_refused", sess_root), ("sub_refused", sess_sub), ("reg_refused", sess_reg), ("anon", {"Accept": "text/html"})]:
        st, h, b = req(base, "GET", f"/accounts/{s['sa_id']}/release_notes", hd)
        rec(f"release_notes: manage sa acct ({who})", st, h, norm_html_title_and_env(b) if st == 200 else h.get("location"))
    st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/release_notes", sess_sa)
    rec("release_notes: manage non-sa acct 404", st, h, st)

    for meth, p in [
        ("GET", "/api/v1/release_notes"),
        ("POST", "/api/v1/release_notes"),
        ("PUT", "/api/v1/release_notes/test-id"),
        ("DELETE", "/api/v1/release_notes/test-id"),
        ("PUT", "/api/v1/release_notes/test-id/published"),
        ("DELETE", "/api/v1/release_notes/test-id/published"),
    ]:
        for who, hd in [("root_refused", auth_root), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
            st, h, b = req(base, meth, p, hd)
            rec(f"release_notes: {meth} {p} ({who})", st, h, norm_json(b))

    # ---- 4. RATE_LIMITING_SETTINGS (7 routes) ----
    sa_rl_html = f"/accounts/{s['sa_id']}/rate_limiting"
    sa_rl = f"/accounts/{s['sa_id']}/rate_limiting_settings"
    for who, hd in [("sa", sess_sa), ("root_refused", sess_root), ("sub_refused", sess_sub), ("reg_refused", sess_reg), ("anon", {"Accept": "text/html"})]:
        st, h, b = req(base, "GET", sa_rl_html, hd)
        rec(f"rate_limit: html ({who})", st, h, norm_html_title_and_env(b) if st == 200 else h.get("location"))
    for who, hd in [("root_refused", auth_root), ("sub_refused", auth_sub), ("reg_refused", auth_reg), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "GET", sa_rl, hd)
        rec(f"rate_limit: json index ({who})", st, h, norm_json(b))

    # CRUD + DB parity
    ident = f"b2-{tag}-client-123456"
    payload = json.dumps({
        "rate_limit_setting": {
            "type": "custom",
            "identifier": ident,
            "throttle_high_water_mark": 900,
            "throttle_outflow": 15,
            "client_name": "B2 Client",
            "comment": "Gate1",
        }
    })
    st, h, b = req(base, "POST", sa_rl, {**auth_sa, "Content-Type": "application/json"}, payload)
    created = norm_json(b)
    cid = created.get("id") if isinstance(created, dict) else None
    norm_c = {k: v for k, v in created.items() if k not in ("id", "created_at", "updated_at")} if isinstance(created, dict) else created
    rec("rate_limit: create", st, h, norm_c)

    # Duplicate create -> 422
    st, h, b = req(base, "POST", sa_rl, {**auth_sa, "Content-Type": "application/json"}, payload)
    rec("rate_limit: create dup 422", st, h, norm_json(b))

    # Show
    st, h, b = req(base, "GET", f"{sa_rl}/{cid}", auth_sa)
    shown = norm_json(b)
    norm_s = {k: v for k, v in shown.items() if k not in ("id", "created_at", "updated_at")} if isinstance(shown, dict) else shown
    rec("rate_limit: show", st, h, norm_s)

    st, h, b = req(base, "GET", f"{sa_rl}/999999999", auth_sa)
    rec("rate_limit: show 404", st, h, norm_json(b))

    # Index sorted
    st, h, b = req(base, "GET", f"{sa_rl}?order_by=client_name&direction=asc", auth_sa)
    idx_list = norm_json(b)
    rec("rate_limit: index sorted", st, h, [x["identifier_value"] for x in idx_list if x["identifier_value"] == ident] if isinstance(idx_list, list) else idx_list)

    # PATCH update
    upd = json.dumps({"rate_limit_setting": {"throttle_high_water_mark": 1200, "comment": "Updated PATCH"}})
    st, h, b = req(base, "PATCH", f"{sa_rl}/{cid}", {**auth_sa, "Content-Type": "application/json"}, upd)
    u1 = norm_json(b)
    rec("rate_limit: patch update", st, h, (u1.get("rate_limit"), u1.get("comment")) if isinstance(u1, dict) else u1)

    # PUT update
    upd2 = json.dumps({"rate_limit_setting": {"throttle_high_water_mark": 1500, "comment": "Updated PUT"}})
    st, h, b = req(base, "PUT", f"{sa_rl}/{cid}", {**auth_sa, "Content-Type": "application/json"}, upd2)
    u2 = norm_json(b)
    rec("rate_limit: put update", st, h, (u2.get("rate_limit"), u2.get("comment")) if isinstance(u2, dict) else u2)
    rl_db = runner(f'puts JSON.generate(OAuthClientConfig.where(id: {int(cid)}).pluck(:type, :throttle_high_water_mark, :throttle_maximum, :throttle_outflow, :comment, :workflow_state))') if cid else None
    rec("rate_limit: update db row", 200, {"x-canvas-rust": "1"}, rl_db)

    # DELETE
    st, h, b = req(base, "DELETE", f"{sa_rl}/{cid}", auth_sa)
    rec("rate_limit: destroy", st, h, b)
    rl_del_db = runner(f'puts JSON.generate(OAuthClientConfig.where(id: {int(cid)}).pluck(:workflow_state))') if cid else None
    rec("rate_limit: destroy db row", 200, {"x-canvas-rust": "1"}, rl_del_db)

    # ---- 5. ROLE_OVERRIDES (8 routes) ----
    for who, hd in [("root", sess_root), ("sub_refused", sess_sub), ("reg_refused", sess_reg), ("anon", {"Accept": "text/html"})]:
        st, h, b = req(base, "GET", f"/accounts/{s['root_id']}/role_overrides", hd)
        rec(f"role_overrides: index alias ({who})", st, h, norm_html_title_and_env(b) if st == 200 else h.get("location"))

    for who, hd in [("root", auth_root), ("reg", auth_reg), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "GET", f"/api/v1/accounts/{s['root_id']}/permissions/manage_catalog", hd)
        rec(f"role_overrides: check_account_permission manage_catalog ({who})", st, h, norm_json(b))
    st, h, b = req(base, "GET", f"/api/v1/accounts/{s['root_id']}/permissions/not_whitelisted", auth_root)
    rec("role_overrides: check_account_permission bad 400", st, h, norm_json(b))

    role_name = f"B2Role-{tag}"
    form_add = urllib.parse.urlencode({"role_type": role_name, "base_role_type": "AccountMembership", "account_roles": "1"})
    st, h, b = req(base, "POST", f"/accounts/{s['root_id']}/permissions/add_role",
                   {**sess_root, "Content-Type": "application/x-www-form-urlencoded"}, form_add)
    rec("role_overrides: web add_role", st, h, h.get("location"))

    # Find role id
    rid = runner(f'puts JSON.generate(Role.where(account_id: {s["root_id"]}, name: {json.dumps(role_name)}).pluck(:id, :workflow_state))')
    rec("role_overrides: add_role db", 200, {"x-canvas-rust": "1"}, [len(rid), rid[0][1] if rid else None])

    if rid:
        form_create = urllib.parse.urlencode({
            f"permissions[read_reports][{rid[0][0]}][override]": "checked",
            "account_roles": "1",
        })
        st, h, b = req(base, "POST", f"/accounts/{s['root_id']}/role_overrides",
                       {**sess_root, "Content-Type": "application/x-www-form-urlencoded"}, form_create)
        rec("role_overrides: web create override", st, h, h.get("location"))

        st, h, b = req(base, "POST", f"/accounts/{s['root_id']}/permissions",
                       {**sess_root, "Content-Type": "application/x-www-form-urlencoded"}, form_create)
        rec("role_overrides: web permissions create override", st, h, h.get("location"))

        # Remove role
        st, h, b = req(base, "DELETE", f"/accounts/{s['root_id']}/permissions/remove_role?id={rid[0][0]}&account_roles=1", sess_root)
        rec("role_overrides: web remove_role", st, h, h.get("location"))

        # Remove already-inactive role via /role_overrides/remove_role -> 400
        st, h, b = req(base, "DELETE", f"/accounts/{s['root_id']}/role_overrides/remove_role?id={rid[0][0]}&account_roles=1",
                       {**auth_root, "Accept": "application/json"})
        rec("role_overrides: web role_overrides remove_role inactive 400", st, h, norm_json(b))

    # Refused user on role_overrides write
    st, h, b = req(base, "POST", f"/accounts/{s['root_id']}/role_overrides/add_role",
                   {**sess_reg, "Content-Type": "application/x-www-form-urlencoded"}, form_add)
    rec("role_overrides: web add_role refused", st, h, h.get("location"))

    # ---- 6. PAGE_VIEWS (9 routes) ----
    for meth in ("PUT", "PATCH"):
        for who, hd in [
            ("session", {**sess_reg, "Accept": "application/json", "Content-Type": "application/json"}),
            ("bearer_refused", {**auth_reg, "Content-Type": "application/json"}),
            ("anon", {"Accept": "application/json", "Content-Type": "application/json"}),
        ]:
            st, h, b = req(base, meth, f"/page_views/{s['pv1_id']}", hd, '{"page_view":{"interaction_seconds":10}}')
            rec(f"page_views: {meth} /page_views/:id ({who})", st, h, norm_json(b))

    for who, hd in [("self", auth_reg), ("root_admin", auth_root), ("sub_refused", auth_sub), ("anon", {"Accept": "application/json"})]:
        st, h, b = req(base, "GET", f"/users/{s['u_reg']}/page_views", hd)
        val = norm_json(b)
        if st == 200 and isinstance(val, list):
            val = [x.get("id") for x in val]
        rec(f"page_views: web json ({who})", st, h, val)

    for who, hd in [
        ("root_session", {"X-Canvas-Test-Pseudonym": str(s["p_root"]), "Accept": "text/csv"}),
        ("reg_refused", {"X-Canvas-Test-Pseudonym": str(s["p_reg"]), "Accept": "text/csv"}),
        ("bearer_refused", {"Authorization": f"Bearer {s['t_reg']}", "Accept": "text/csv"}),
        ("anon", {"Accept": "text/csv"}),
    ]:
        st, h, b = req(base, "GET", f"/users/{s['u_reg']}/page_views.csv", hd)
        rec(f"page_views: web csv ({who})", st, h, (h.get("content-type"), h.get("content-disposition"), b.splitlines()[:2]))

    qid = "550e8400-e29b-41d4-a716-446655440000"
    for meth, p in [
        ("POST", f"/api/v1/users/{s['u_reg']}/page_views/query"),
        ("GET", f"/api/v1/users/{s['u_reg']}/page_views/query/{qid}"),
        ("GET", f"/api/v1/users/{s['u_reg']}/page_views/query/{qid}/results"),
        ("POST", "/api/v1/users/page_views/query"),
        ("GET", f"/api/v1/users/page_views/query/{qid}"),
        ("GET", f"/api/v1/users/page_views/query/{qid}/results"),
    ]:
        for who, hd in [("reg", auth_reg), ("anon", {"Accept": "application/json"})]:
            st, h, b = req(base, meth, p, hd)
            rec(f"page_views pv5: {meth} {p} ({who})", st, h, norm_json(b))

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
    if not by_rust and not k.endswith(" db") and not k.endswith(" db row"):
        not_rust += 1
    if r_val == u_val:
        print(f"OK   [{('rust' if by_rust else 'PROXY')}] {k}")
    else:
        diffs += 1
        print(f"DIFF [{('rust' if by_rust else 'PROXY')}] {k}\n  rails: {r_val}\n  rust : {u_val}")

total = len(ra)
print(f"\nBatch 2 Gate 1: {total - diffs}/{total} identical ({total - not_rust}/{total} served by Rust)")
sys.exit(1 if diffs or not_rust else 0)
