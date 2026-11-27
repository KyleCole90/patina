#!/usr/bin/env python3
"""Gate 1 HTTP parity for user time zone and pronouns in Shell
(page layout + ENV.TIMEZONE + ENV.CONTEXT_TIMEZONE + ENV.current_user.pronouns + calendar2).
"""
import json, re, subprocess, sys, urllib.error, urllib.request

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
c = a.courses.create!(name: "TZ Course", workflow_state: "available")
u_denver = User.create!(name: "Denver User", time_zone: "America/Denver")
p_denver = u_denver.pseudonyms.create!(unique_id: "tz_denver@example.com", account: a)
c.enroll_teacher(u_denver, enrollment_state: "active")

u_tokyo = User.create!(name: "Tokyo User", time_zone: "Asia/Tokyo")
p_tokyo = u_tokyo.pseudonyms.create!(unique_id: "tz_tokyo@example.com", account: a)
c.enroll_student(u_tokyo, enrollment_state: "active")

u_minsk = User.create!(name: "Minsk User", time_zone: "Minsk")
p_minsk = u_minsk.pseudonyms.create!(unique_id: "tz_minsk@example.com", account: a)
c.enroll_student(u_minsk, enrollment_state: "active")

u_pronouns = User.create!(name: "Pronouns User", pronouns: "they/them")
p_pronouns = u_pronouns.pseudonyms.create!(unique_id: "tz_pronouns@example.com", account: a)
c.enroll_student(u_pronouns, enrollment_state: "active")

u_out = User.create!(name: "Outsider Denver", time_zone: "America/Denver")
p_out = u_out.pseudonyms.create!(unique_id: "tz_out@example.com", account: a)

puts JSON.generate({ cid: c.id, p_denver: p_denver.id, p_tokyo: p_tokyo.id, p_minsk: p_minsk.id, p_pronouns: p_pronouns.id, p_out: p_out.id })
''')

def fetch(base, path, pid):
    headers = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(pid)}
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode("utf-8", errors="replace")

def parse_env(body):
    m = ENV_RE.search(body)
    return json.loads(m.group(1)) if m else None

def normalize_html(body):
    body = ENV_RE.sub("\nENV = <CHECKED>;\n", body)
    body = re.sub(r'<!--.*?-->', '', body, flags=re.S)
    body = body.replace("&#x2f;", "/").replace("\\u0026", "&amp;")
    body = body.replace('href="http://127.0.0.1:3000/', 'href="/')
    body = re.sub(r'name="csrf-token" content="[^"]+"', 'name="csrf-token" content="CSRF"', body)
    body = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', body)
    body = re.sub(r'"token":"eyJ[^"]+"', '"token":"JWT"', body)
    body = re.sub(r'\?token=eyJ[^&"\']+', '?token=JWT', body)
    body = re.sub(r'\s+>', '>', body)
    body = re.sub(r'>\s+', '>', body)
    body = re.sub(r'\s+<', '<', body)
    body = re.sub(r'\s+', ' ', body).strip()
    return body

cases = [
    ("calendar2_denver", "/calendar2", setup["p_denver"]),
    ("calendar2_tokyo", "/calendar2", setup["p_tokyo"]),
    ("calendar2_minsk", "/calendar2", setup["p_minsk"]),
    ("calendar2_pronouns_off", "/calendar2", setup["p_pronouns"]),
    ("dashboard_tokyo", "/", setup["p_tokyo"]),
    ("dashboard_minsk", "/", setup["p_minsk"]),
    ("dashboard_pronouns_off", "/", setup["p_pronouns"]),
    ("course_quizzes_pronouns_off", f"/courses/{setup['cid']}/quizzes", setup["p_pronouns"]),
    ("course_home_outsider_refused", f"/courses/{setup['cid']}", setup["p_out"]),
]

diffs = 0
def check_case(name, path, pid):
    global diffs
    r_st, r_b = fetch(RAILS, path, pid)
    u_st, u_b = fetch(RUST, path, pid)
    r_env, u_env = parse_env(r_b), parse_env(u_b)
    ok = (r_st == u_st) and (r_env == u_env) and (normalize_html(r_b) == normalize_html(u_b))
    print(f"{'OK  ' if ok else 'DIFF'} {name:30s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        if r_env and u_env:
            for k in sorted(set(r_env) | set(u_env)):
                if r_env.get(k) != u_env.get(k):
                    print(f"  ENV[{k}]: rails={r_env.get(k)!r} rust={u_env.get(k)!r}")

for name, path, pid in cases:
    check_case(name, path, pid)

# Now enable can_add_pronouns on Account.default and verify pronouns are emitted identically
rails_runner(r'''
require "json"
a = Account.default
a.settings[:can_add_pronouns] = true
a.save!
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Account.clear_special_account_cache!(force: true)
puts JSON.generate({ ok: true })
''')
for name, path, pid in [
    ("calendar2_pronouns_on", "/calendar2", setup["p_pronouns"]),
    ("dashboard_pronouns_on", "/", setup["p_pronouns"]),
    ("course_quizzes_pronouns_on", f"/courses/{setup['cid']}/quizzes", setup["p_pronouns"]),
]:
    check_case(name, path, pid)

total = len(cases) + 3
print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
