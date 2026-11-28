#!/usr/bin/env python3
"""Gate 1 HTTP parity: assignment pages with LTI 1.3 submission_type_selection tools
(context controls available or not).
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
asg = c.assignments.create!(title: "A1", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
asg2 = c2.assignments.create!(title: "A2", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
cfg = { submission_type_selection: { placement: "submission_type_selection", message_type: "LtiResourceLinkRequest", target_link_uri: "http://lti13testtool.docker/launch?placement=submission_type_selection", text: "Sub Type 1.3" },
        assignment_selection: { placement: "assignment_selection", message_type: "LtiResourceLinkRequest", target_link_uri: "http://lti13testtool.docker/launch?placement=assignment_selection", text: "Asg Sel 1.3" } }
reg = lti_registration_with_tool(account: a, configuration_params: { placements: cfg.values })
dep = reg.new_external_tool(c); dep.update!(name: "Sel Tool")
dep.primary_context_control.update!(available: true)
reg2 = lti_registration_with_tool(account: a, configuration_params: { placements: cfg.values })
dep2 = reg2.new_external_tool(c2); dep2.update!(name: "Sel Tool Off")
dep2.primary_context_control.update!(available: false)
sub = a.sub_accounts.create!(name: "sel sub")
c3 = sub.courses.create!(name: "Sub Sel Course", workflow_state: "available"); c3.enroll_teacher(admin, enrollment_state: "active")
asg3 = c3.assignments.create!(title: "A3", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
reg3 = lti_registration_with_tool(account: a, configuration_params: { placements: cfg.values })
dep3 = reg3.new_external_tool(c3); dep3.update!(name: "Sub Sel Tool")
dep3.primary_context_control.update!(available: true)
puts JSON.generate({ c: c.id, c2: c2.id, c3: c3.id, a3: asg3.id, a1: asg.id, a2: asg2.id, aid: a.id, ap: ap.id, sp: sp.id, placements: ContextExternalTool.all.map { |t| [t.id, t.lti_version, t.context_external_tool_placements.pluck(:placement_type)] } })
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
    ("asg_edit_available", f"/courses/{setup['c']}/assignments/{setup['a1']}/edit", setup["ap"]),
    ("asg_new_available", f"/courses/{setup['c']}/assignments/new", setup["ap"]),
    ("asg_show_available", f"/courses/{setup['c']}/assignments/{setup['a1']}", setup["ap"]),
    ("asg_index_available", f"/courses/{setup['c']}/assignments", setup["ap"]),
    ("asg_edit_unavailable_falls_back", f"/courses/{setup['c2']}/assignments/{setup['a2']}/edit", setup["ap"]),
    ("sub_account_asg_edit_available", f"/courses/{setup['c3']}/assignments/{setup['a3']}/edit", setup["ap"]),
    ("course_home_available", f"/courses/{setup['c']}", setup["ap"]),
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
