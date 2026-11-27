#!/usr/bin/env python3
"""Gate 1 HTTP parity for unauthorized HTML page with incoming session flash
and session-writing handlers carrying an incoming flash (`FlashSwept`).
"""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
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

setup = rails_runner(r'''
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c1 = a.courses.create!(name: "Flash Tab Course", workflow_state: "available")
c2 = a.courses.create!(name: "Flash Unauth Course", workflow_state: "available")
s = User.create!(name: "Student")
s.register!
sp = s.pseudonyms.create!(unique_id: "fu_s@example.com", password: "password123", password_confirmation: "password123", account: a)
c1.enroll_student(s, enrollment_state: "active")
c1.tab_configuration = [{ "id" => Course::TAB_HOME }, { "id" => Course::TAB_ANNOUNCEMENTS, "hidden" => true }]
c1.save!
puts JSON.generate({ c1: c1.id, c2: c2.id, sp: sp.id })
''')

def fetch(base, path, method="GET", data=None, cookie=None, headers=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml"}
    if headers:
        h.update(headers)
    if cookie:
        h["Cookie"] = cookie
    req = urllib.request.Request(base + path, data=data, method=method, headers=h)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    set_cookies = r.headers.get_all("Set-Cookie") or []
    return r.status, hdrs, set_cookies, r.read().decode("utf-8", errors="replace")

def merge_cookies(jar, set_cookies):
    out = dict(jar)
    for c in set_cookies:
        kv = c.split(";", 1)[0]
        if "=" in kv:
            k, v = kv.split("=", 1)
            out[k.strip()] = v.strip()
    return out

def cookie_header(jar):
    return "; ".join(f"{k}={v}" for k, v in jar.items())

def has_session_cookie(set_cookies):
    return any(c.startswith("_normandy_session=") for c in set_cookies)

ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

def parse_env(body):
    m = ENV_RE.search(body)
    return json.loads(m.group(1)) if m else None

# 1. Log in as student via Rails to get a real authenticated session cookie
st_g, _, sc_g, _ = fetch(RAILS, "/login/canvas", headers={"X-Canvas-Test-Reset": "1"})
assert st_g == 200, f"GET /login/canvas failed: {st_g}"
jar = merge_cookies({}, sc_g)
csrf_tok = urllib.parse.unquote(jar["_csrf_token"])
form = urllib.parse.urlencode({
    "authenticity_token": csrf_tok,
    "pseudonym_session[unique_id]": "fu_s@example.com",
    "pseudonym_session[password]": "password123",
}).encode()
st_p, _, sc_p, _ = fetch(
    RAILS, "/login/canvas", method="POST", data=form, cookie=cookie_header(jar),
    headers={"Content-Type": "application/x-www-form-urlencoded"},
)
assert st_p == 302, f"login failed: {st_p}"
jar = merge_cookies(jar, sc_p)

# 2. Hit disabled announcements tab on c1 to mint a real session cookie with flash[:notice]
st_f, hdr_f, sc_f, _ = fetch(RAILS, f"/courses/{setup['c1']}/announcements", cookie=cookie_header(jar))
assert st_f == 302 and has_session_cookie(sc_f), f"expected 302+session from tab-disabled, got {st_f} {sc_f}"
flash_jar = merge_cookies(jar, sc_f)
flash_cookie = cookie_header(flash_jar)
plain_cookie = cookie_header(jar)

cases = [
    ("outsider_401_with_flash", f"/courses/{setup['c2']}/discussion_topics", flash_cookie, True),
    ("outsider_401_no_flash", f"/courses/{setup['c2']}/discussion_topics", plain_cookie, True),
    ("tab_disabled_302_no_flash", f"/courses/{setup['c1']}/announcements", plain_cookie, True),
    ("tab_disabled_302_same_flash", f"/courses/{setup['c1']}/announcements", flash_cookie, False),
    ("dashboard_200_with_flash", "/", flash_cookie, True),
]

diffs = 0
for name, path, ck, check_sc in cases:
    r_st, r_h, r_sc, r_b = fetch(RAILS, path, cookie=ck)
    u_st, u_h, u_sc, u_b = fetch(RUST, path, cookie=ck)
    r_has_sc = has_session_cookie(r_sc)
    u_has_sc = has_session_cookie(u_sc)
    r_loc = r_h.get("location")
    u_loc = u_h.get("location")
    r_env, u_env = parse_env(r_b), parse_env(u_b)
    ok = (r_st == u_st) and ((not check_sc) or (r_has_sc == u_has_sc)) and (r_loc == u_loc) and (r_env == u_env)
    # For same-flash 302, Rails omits redundant Set-Cookie when session is unchanged;
    # verify both jars produce identical ENV.notices on the next request.
    if ok and not check_sc:
        rj = merge_cookies(flash_jar, r_sc)
        uj = merge_cookies(flash_jar, u_sc)
        _, _, _, rb2 = fetch(RAILS, "/", cookie=cookie_header(rj))
        _, _, _, ub2 = fetch(RUST, "/", cookie=cookie_header(uj))
        if parse_env(rb2).get("notices") != parse_env(ub2).get("notices"):
            ok = False
            print(f"  next notices differ: rails={parse_env(rb2).get('notices')!r} rust={parse_env(ub2).get('notices')!r}")
    print(f"{'OK  ' if ok else 'DIFF'} {name:30s} rails={r_st}(sc={r_has_sc}) rust={u_st}(sc={u_has_sc})")
    if not ok:
        diffs += 1
        if r_loc != u_loc:
            print(f"  location: rails={r_loc!r} rust={u_loc!r}")
        if r_env != u_env and r_env and u_env:
            for k in sorted(set(r_env) | set(u_env)):
                if r_env.get(k) != u_env.get(k):
                    print(f"  ENV[{k}]: rails={r_env.get(k)!r} rust={u_env.get(k)!r}")

print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
