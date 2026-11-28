#!/usr/bin/env python3
"""Gate 1 HTTP parity: nav tabs for LTI 1.3 navigation tools and the admin analytics tool.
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
Dir["/usr/src/app/spec/factories/*.rb"].sort.each { |f| require f rescue nil }
include Factories
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c = a.courses.create!(name: "Nav Course", workflow_state: "available")
c2 = a.courses.create!(name: "Analytics Course", workflow_state: "available")
admin = User.create!(name: "nav_admin"); ap = admin.pseudonyms.create!(unique_id: "nava@example.com", account: a)
a.account_users.create!(user: admin)
c.enroll_teacher(admin, enrollment_state: "active"); c2.enroll_teacher(admin, enrollment_state: "active")
st = User.create!(name: "nav_student"); sp = st.pseudonyms.create!(unique_id: "navs@example.com", account: a)
c.enroll_student(st, enrollment_state: "active")
dk = DeveloperKey.create!(account: a, name: "k", redirect_uris: ["http://x.example.com"], public_jwk: nil) rescue DeveloperKey.create!(name: "k")
tool = c.context_external_tools.create!(name: "LTI13 Nav", consumer_key: "key", shared_secret: "secret", use_1_3: true,
  developer_key: dk, url: "http://lti13.example.com/launch",
  settings: { course_navigation: { text: "LTI13 Course Nav", url: "http://lti13.example.com/cn" },
              account_navigation: { text: "LTI13 Acct Nav", url: "http://lti13.example.com/an" } })
atool = a.context_external_tools.create!(name: "Acct LTI13", consumer_key: "key", shared_secret: "secret", use_1_3: true,
  developer_key: dk, url: "http://lti13.example.com/launch",
  settings: { account_navigation: { text: "Acct 1.3 Nav", url: "http://lti13.example.com/an2" },
              course_navigation: { text: "Acct 1.3 Course Nav", visibility: "admins", url: "http://lti13.example.com/cn2" } })
aa = a.context_external_tools.create!(name: "Admin Analytics", shared_secret: "1", consumer_key: "1", url: "http://admin_analytics.example.com/",
  tool_id: ContextExternalTool::ADMIN_ANALYTICS,
  settings: { account_navigation: { canvas_icon_class: "icon-analytics" }, course_navigation: { canvas_icon_class: "icon-analytics" }, student_context_card: { canvas_icon_class: "icon-analytics" } })
c2.enable_feature!(:analytics_2)
reg = lti_registration_with_tool(account: a)
dep = reg.new_external_tool(c); dep.update!(name: "Reg Tool On")
dep.primary_context_control.update!(available: true)
reg2 = lti_registration_with_tool(account: a)
dep2 = reg2.new_external_tool(c); dep2.update!(name: "Reg Tool Off")
dep2.primary_context_control.update!(available: false)
puts JSON.generate({ c: c.id, c2: c2.id, aid: a.id, ap: ap.id, sp: sp.id, placements: ContextExternalTool.all.map { |t| [t.id, t.lti_version, t.context_external_tool_placements.pluck(:placement_type)] } })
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
    body = re.sub(r'"secure_params":"eyJ[^"]+"', '"secure_params":"JWT"', body)
    body = re.sub(r'\?token=eyJ[^&"\']+', '?token=JWT', body)
    body = re.sub(r'\s+>', '>', body)
    body = re.sub(r'>\s+', '>', body)
    body = re.sub(r'\s+<', '<', body)
    body = re.sub(r'\s+', ' ', body).strip()
    # class attribute whitespace is not significant
    body = re.sub(r'class="([^"]*)"', lambda m: 'class="' + ' '.join(m.group(1).split()) + '"', body)
    return body

print("tools:", setup["placements"])
cases = [
    ("course_home_admin", f"/courses/{setup['c']}", setup["ap"]),
    ("course_home_student", f"/courses/{setup['c']}", setup["sp"]),
    ("course_users_admin", f"/courses/{setup['c']}/users", setup["ap"]),
    ("analytics_course_on", f"/courses/{setup['c2']}", setup["ap"]),
    ("analytics_course_users", f"/courses/{setup['c2']}/users", setup["ap"]),
    ("analytics_off_gradebook", f"/courses/{setup['c']}/gradebook", setup["ap"]),
    ("analytics_on_gradebook", f"/courses/{setup['c2']}/gradebook", setup["ap"]),
    ("account_settings_admin", f"/accounts/{setup['aid']}/settings", setup["ap"]),
    ("account_courses_admin", f"/accounts/{setup['aid']}", setup["ap"]),
    ("dashboard_student", "/", setup["sp"]),
]
diffs = 0
for name, path, pid in cases:
    r_st, r_b = fetch(RAILS, path, pid)
    u_st, u_b = fetch(RUST, path, pid)
    r_env, u_env = parse_env(r_b), parse_env(u_b)
    ok = r_st == u_st and r_env == u_env and normalize_html(r_b) == normalize_html(u_b)
    print(f"{'OK  ' if ok else 'DIFF'} {name:28s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        if r_env and u_env:
            for k in sorted(set(r_env) | set(u_env)):
                if r_env.get(k) != u_env.get(k):
                    print(f"  ENV[{k}]: rails={str(r_env.get(k))[:160]} rust={str(u_env.get(k))[:160]}")
        if normalize_html(r_b) != normalize_html(u_b):
            a, b = normalize_html(r_b), normalize_html(u_b)
            i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
            print("  rails:", a[max(0,i-150):i+150]); print("  rust: ", b[max(0,i-150):i+150])
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
