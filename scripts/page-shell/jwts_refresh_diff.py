#!/usr/bin/env python3
"""Gate 1 HTTP parity for POST /api/v1/jwts/refresh."""
import base64, json, subprocess, sys, urllib.error, urllib.request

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

def rails_runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

ids = rails_runner(r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
Account.ensure_dummy_root_account
a = Account.default
u = User.create!(name: "JWT Parity User")
p = u.pseudonyms.create!(unique_id: "jwt_parity@example.com", account: a)
puts JSON.generate({ pid: p.id })
''')

def post(base, path, body, ct, pid):
    hdrs = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if ct:
        hdrs["Content-Type"] = ct
    if pid is not None:
        hdrs["X-Canvas-Test-Pseudonym"] = str(pid)
    data = body.encode() if isinstance(body, str) else body
    req = urllib.request.Request(base + path, data=data, headers=hdrs, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    h = {k.lower(): v for k, v in r.headers.items()}
    return r.status, h.get("content-type", ""), r.read().decode("utf-8", errors="replace")

five_part = base64.b64encode(b"a.b.c.d.e").decode()
cases = [
    ("unauthenticated", "/api/v1/jwts/refresh", '{"jwt":"InvalidJwtKey"}', "application/json", None),
    ("missing_json", "/api/v1/jwts/refresh", "{}", "application/json", ids["pid"]),
    ("null_json", "/api/v1/jwts/refresh", '{"jwt":null}', "application/json", ids["pid"]),
    ("empty_body", "/api/v1/jwts/refresh", b"", None, ids["pid"]),
    ("empty_jwt", "/api/v1/jwts/refresh", '{"jwt":""}', "application/json", ids["pid"]),
    ("invalid_jwt_key_json", "/api/v1/jwts/refresh", '{"jwt":"InvalidJwtKey"}', "application/json", ids["pid"]),
    ("invalid_jwt_key_form", "/api/v1/jwts/refresh", "jwt=InvalidJwtKey", "application/x-www-form-urlencoded", ids["pid"]),
    ("dot_json_path", "/api/v1/jwts/refresh.json", '{"jwt":"InvalidJwtKey"}', "application/json", ids["pid"]),
    ("five_part_fallback", "/api/v1/jwts/refresh", json.dumps({"jwt": five_part}), "application/json", ids["pid"]),
]

diffs = 0
for name, path, body, ct, pid in cases:
    r_st, r_ct, r_body = post(RAILS, path, body, ct, pid)
    u_st, u_ct, u_body = post(RUST, path, body, ct, pid)
    ok = (r_st == u_st) and (r_ct == u_ct) and (r_body == u_body)
    print(f"{'OK  ' if ok else 'DIFF'} {name:24s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        print(f"  rails: ct={r_ct!r} body={r_body!r}")
        print(f"  rust:  ct={u_ct!r} body={u_body!r}")

print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
