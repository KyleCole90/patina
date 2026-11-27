#!/usr/bin/env python3
"""Gate 1 HTTP parity for Account.default and DeveloperKey.default creation."""
import json, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 3
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"

def container_ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name],
        text=True,
    ).strip()

RAILS = f"http://{container_ip(RAILS_C)}:3000"
RUST = f"http://{container_ip(RUST_C)}:3000"

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def rails_runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

def wipe_db():
    rails_runner(r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
puts JSON.generate({ ok: true })
''')

def req_http(base, method, path, body=None, ct=None, pid=None, accept="application/json"):
    hdrs = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if ct:
        hdrs["Content-Type"] = ct
    if pid is not None:
        hdrs["X-Canvas-Test-Pseudonym"] = str(pid)
    data = body.encode() if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, headers=hdrs, method=method)
    try:
        resp = OPENER.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read().decode("utf-8", errors="replace")

diffs = 0
total = 0

# 1. Account.default creation on empty DB: GET /login (302) & GET /api/v1/users/self/upcoming_events (401)
for label, path, accept in [
    ("empty_db_login_redirect", "/login", "text/html"),
    ("empty_db_api_unauth", "/api/v1/users/self/upcoming_events", "application/json"),
]:
    total += 1
    wipe_db()
    r_st, r_h, r_b = req_http(RAILS, "GET", path, accept=accept)
    wipe_db()
    u_st, u_h, u_b = req_http(RUST, "GET", path, accept=accept)
    ok = (r_st == u_st) and (r_h.get("location") == u_h.get("location")) and (r_b == u_b)
    print(f"{'OK  ' if ok else 'DIFF'} {label:32s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        print(f"  rails: loc={r_h.get('location')!r} body={r_b[:200]!r}")
        print(f"  rust:  loc={u_h.get('location')!r} body={u_b[:200]!r}")

# 2. DeveloperKey.default creation when Account.default exists but no User-Generated DeveloperKey exists
def setup_user_no_devkey():
    return rails_runner(r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
u = User.create!(name: "Token User")
u.register!
p = u.pseudonyms.create!(unique_id: "tok_dk@example.com", account: a)
o = User.create!(name: "Other User")
o.register!
op = o.pseudonyms.create!(unique_id: "tok_other@example.com", account: a)
puts JSON.generate({ uid: u.id, pid: p.id, opid: op.id })
''')

for label, fn in [
    ("list_tokens_creates_devkey", lambda base, ids: req_http(base, "GET", f"/api/v1/users/{ids['uid']}/user_generated_tokens", pid=ids["pid"])),
    ("list_tokens_refused_other", lambda base, ids: req_http(base, "GET", f"/api/v1/users/{ids['uid']}/user_generated_tokens", pid=ids["opid"])),
    ("create_token_creates_devkey", lambda base, ids: req_http(base, "POST", "/api/v1/users/self/tokens", body="token[purpose]=ParityTest", ct="application/x-www-form-urlencoded", pid=ids["pid"])),
]:
    total += 1
    ids_r = setup_user_no_devkey()
    r_st, _, r_b = fn(RAILS, ids_r)
    ids_u = setup_user_no_devkey()
    u_st, _, u_b = fn(RUST, ids_u)
    def norm(b):
        try:
            obj = json.loads(b)
            if isinstance(obj, dict):
                for k in ("id", "user_id", "created_at", "updated_at", "real_token", "visible_token", "token_hint", "hint"):
                    if k in obj:
                        obj[k] = "<NORM>"
            return obj
        except Exception:
            return b
    ok = (r_st == u_st) and (norm(r_b) == norm(u_b))
    print(f"{'OK  ' if ok else 'DIFF'} {label:32s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        print(f"  rails: {norm(r_b)}")
        print(f"  rust:  {norm(u_b)}")

print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
