#!/usr/bin/env python3
"""Gate 1 HTTP parity for POST /login/canvas HTML error page & GET /login/canvas incoming session flash."""
import http.cookiejar, json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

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
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def req_raw(base, method, path, headers=None, data=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1"}
    if headers:
        h.update(headers)
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    set_cookies = r.headers.get_all("Set-Cookie") or []
    return r.status, hdrs, set_cookies, r.read().decode("utf-8", errors="replace")

def rails_runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

setup = rails_runner(r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
root = Account.default
u = User.create!(name: "LoginUser")
p = u.pseudonyms.create!(unique_id: "login@example.com", password: "correct-password-123", password_confirmation: "correct-password-123", account: root)
puts JSON.generate(root: root.id, uid: p.unique_id)
''')

def extract_csrf(set_cookies, body):
    m = re.search(r'name="authenticity_token" value="([^"]+)"', body)
    tok = m.group(1) if m else ""
    cookies = "; ".join(c.split(";", 1)[0] for c in set_cookies)
    return tok, cookies

ok = fail = served = total = 0

def check_post_login_error(label, uid, pw):
    global ok, fail, served, total
    total += 1
    # Get fresh CSRF token from GET /login/canvas on each server
    _, _, sc_a, body_a = req_raw(RAILS, "GET", "/login/canvas")
    tok_a, ck_a = extract_csrf(sc_a, body_a)
    _, _, sc_b, body_b = req_raw(RUST, "GET", "/login/canvas")
    tok_b, ck_b = extract_csrf(sc_b, body_b)

    form_a = urllib.parse.urlencode({"authenticity_token": tok_a, "pseudonym_session[unique_id]": uid, "pseudonym_session[password]": pw}).encode()
    form_b = urllib.parse.urlencode({"authenticity_token": tok_b, "pseudonym_session[unique_id]": uid, "pseudonym_session[password]": pw}).encode()

    ra = req_raw(RAILS, "POST", "/login/canvas", {"Content-Type": "application/x-www-form-urlencoded", "Cookie": ck_a}, form_a)
    rb = req_raw(RUST, "POST", "/login/canvas", {"Content-Type": "application/x-www-form-urlencoded", "Cookie": ck_b}, form_b)
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if not by_rust:
        errs.append("expected rust, got fallback")
    ma, mb = ENV_RE.search(ra[3]), ENV_RE.search(rb[3])
    if not ma or not mb:
        errs.append("missing ENV")
    else:
        ea, eb = json.loads(ma.group(1)), json.loads(mb.group(1))
        if ea.get("notices") != eb.get("notices"):
            errs.append(f"notices differ rails={ea.get('notices')} rust={eb.get('notices')}")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, status={rb[0]})")

# Wrong password & unknown user & blank password (refused login attempts)
check_post_login_error("wrong password HTML 400", setup["uid"], "wrong-pw")
check_post_login_error("unknown user HTML 400", "nobody@example.com", "wrong-pw")
check_post_login_error("blank password HTML 400", setup["uid"], "")

# Incoming session flash on GET /login/canvas (e.g. redirect from protected page!)
total += 1
_, _, sc_redir, _ = req_raw(RAILS, "GET", "/profile/settings")
ck_flash = "; ".join(c.split(";", 1)[0] for c in sc_redir if "_normandy_session=" in c)
ra = req_raw(RAILS, "GET", "/login/canvas", {"Cookie": ck_flash})
rb = req_raw(RUST, "GET", "/login/canvas", {"Cookie": ck_flash})
by_rust = rust_served(rb[1])
served += int(by_rust)
errs = []
if ra[0] != rb[0]:
    errs.append(f"status rails={ra[0]} rust={rb[0]}")
if not by_rust:
    errs.append("expected rust, got fallback")
ma, mb = ENV_RE.search(ra[3]), ENV_RE.search(rb[3])
if not ma or not mb:
    errs.append("missing ENV")
else:
    ea, eb = json.loads(ma.group(1)), json.loads(mb.group(1))
    if ea.get("notices") != eb.get("notices"):
        errs.append(f"notices differ rails={ea.get('notices')} rust={eb.get('notices')}")
if errs:
    fail += 1
    print(f"DIFF incoming flash GET /login/canvas ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
else:
    ok += 1
    print(f"same incoming flash GET /login/canvas ({'rust' if by_rust else 'fallback'})")

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
