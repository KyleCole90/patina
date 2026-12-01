#!/usr/bin/env python3
"""Gate 1 (w14): the classic GET /login/canvas page, whole HTML and ENV,
for logged-out visitors across account settings, params and an incoming flash."""
import http.cookiejar, json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 4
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


TMP = False
RESET = r"""
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
root = Account.default
u = User.create!(name: "LoginUser")
p = u.pseudonyms.create!(unique_id: "login@example.com", password: "correct-password-123", password_confirmation: "correct-password-123", account: root)
"""
SCENARIOS = {
    "default": "",
    "settings": 'root.settings[:login_handle_name] = "Username"; root.settings[:enable_course_catalog] = true; root.settings[:change_password_url] = "http://example.com/pw?a=1&b=2"; root.settings[:help_link_name] = "Halp <me>"; root.save!',
    "self registration": 'ap = root.canvas_authentication_provider; ap.update!(self_registration: "all")',
    "opensource": 'Setting.set("show_opensource_linkback", "true")',
    "sessions plugin": 'PluginSetting.create!(name: "sessions", settings: { session_timeout: 60 })',
    "support url": 'root.settings[:support_url] = "http://help.example.com/?a=1&b=2"; root.save!',
    "one sso": 'AuthenticationProvider::Google.create!(account: root, client_id: "x", client_secret: "y")',
    "two sso": 'AuthenticationProvider::Google.create!(account: root, client_id: "x", client_secret: "y"); AuthenticationProvider::Facebook.create!(account: root, app_id: "x", app_secret: "y")',
}

def norm(b):
    b = ENV_RE.sub("\nENV = <ENV>;\n", b)
    b = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', b)
    b = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', b)
    b = re.sub(r"<script type=\"text/javascript\">\s*window.CANVAS_COOKIE_CONSENT_STATE = null;\s*</script>", "", b) if TMP else b
    b = re.sub(r'<!--.*?-->', '', b, flags=re.S)
    b = re.sub(r'>\s+', '>', b)
    b = re.sub(r'\s+<', '<', b)
    b = re.sub(r'\s+', ' ', b)
    return b.strip()

def env(b):
    m = ENV_RE.search(b)
    return json.loads(m.group(1)) if m else None

ok = total = 0
def check(label, path, cookie_from=None, forgery=None):
    global ok, total
    total += 1
    h = {} if forgery is None else {"X-Canvas-Test-Forgery": forgery}
    if cookie_from:
        _, _, sc, _ = req_raw(RAILS, "GET", cookie_from, dict(h))
        h["Cookie"] = "; ".join(c.split(";", 1)[0] for c in sc if "_normandy_session=" in c)
    ra = req_raw(RAILS, "GET", path, h)
    rb = req_raw(RUST, "GET", path, h)
    by_rust = rust_served(rb[1])
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status {ra[0]} vs {rb[0]}")
    for k in ("content-type", "location", "cache-control", "pragma", "x-frame-options"):
        if ra[1].get(k) != rb[1].get(k):
            errs.append(f"{k}: {ra[1].get(k)!r} vs {rb[1].get(k)!r}")
    # allowed: Rails writes an anonymous session (`_normandy_session`,
    # `log_session_id`); the Rust page layer writes none for a visitor
    # with no session, here as on every anonymous page it serves
    anon = {"_normandy_session", "log_session_id"}
    ca = sorted(c.split("=", 1)[0] for c in ra[2]); cb = sorted(c.split("=", 1)[0] for c in rb[2])
    if not cookie_from:
        ca = [c for c in ca if c not in anon]
    else:
        ca = [c for c in ca if c != "log_session_id"]
    if ca != cb:
        errs.append(f"set-cookie names {ca} vs {cb}")
    ea, eb = env(ra[3]), env(rb[3])
    if ea != eb:
        for k in sorted(set(ea or {}) | set(eb or {})):
            if (ea or {}).get(k) != (eb or {}).get(k):
                errs.append(f"ENV.{k}: {str((ea or {}).get(k))[:150]} vs {str((eb or {}).get(k))[:150]}")
    a, b = norm(ra[3]), norm(rb[3])
    if a != b:
        i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
        errs.append(f"html\n    rails: {a[max(0,i-150):i+250]}\n    rust:  {b[max(0,i-150):i+250]}")
    if not by_rust:
        errs.append("served by Rails (fallback)")
    if errs:
        print(f"DIFF {label}\n  " + "\n  ".join(errs))
    else:
        ok += 1
        print(f"OK   {label} {ra[0]}")

for name, code in SCENARIOS.items():
    rails_runner(RESET + code + '\nputs JSON.generate({})')
    check(f"{name}: /login/canvas", "/login/canvas")
    check(f"{name}: /login/canvas forgery on", "/login/canvas", forgery="1")
    if name == "default":
        check("default: login_hint", "/login/canvas?login_hint=a%40b.com%22%3E")
        check("default: previewing", "/login/canvas?previewing_from_themeeditor=true")
        check("default: canvas_login=1", "/login/canvas?canvas_login=1")
        check("default: incoming flash", "/login/canvas", cookie_from="/profile/settings")
        check("default: incoming flash forgery on", "/login/canvas", cookie_from="/profile/settings", forgery="1")
print(f"\n{ok}/{total} identical")
sys.exit(0 if ok == total else 1)
