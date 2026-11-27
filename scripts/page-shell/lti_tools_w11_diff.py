#!/usr/bin/env python3
"""Gate 1 HTTP parity for Wave 11 LTI tool placements:
module_menu, module_menu_modal, module_index_menu_modal, submission_type_selection.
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

def fetch(base, path, pseudonym=None):
    headers = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1"}
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", errors="replace")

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

def parse_env(body):
    m = ENV_RE.search(body)
    if not m:
        return None
    env = json.loads(m.group(1))
    if isinstance(env.get("ASSIGNMENT"), dict) and "secure_params" in env["ASSIGNMENT"]:
        env["ASSIGNMENT"]["secure_params"] = "JWT"
    return env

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
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c = a.courses.create!(name: "LTI W11 Course", workflow_state: "available")
t = User.create!(name: "Teacher")
tp = t.pseudonyms.create!(unique_id: "lti_w11_t@example.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Student")
sp = s.pseudonyms.create!(unique_id: "lti_w11_s@example.com", account: a)
c.enroll_student(s, enrollment_state: "active")
o = User.create!(name: "Outsider")
op = o.pseudonyms.create!(unique_id: "lti_w11_o@example.com", account: a)
m = c.context_modules.create!(name: "Module One")
asg = c.assignments.create!(title: "Ext Asg", workflow_state: "published")

# 1. module_menu tool
t_mod = c.context_external_tools.create!(
  name: "Mod Menu Tool", domain: "example.com", consumer_key: "k1", shared_secret: "s1",
  url: "http://example.com/mod",
  settings: { "module_menu" => { "text" => "Launch Mod Menu", "url" => "http://example.com/mod" } }
)
# 2. submission_type_selection tool with description & require_resource_selection
t_sub = c.context_external_tools.create!(
  name: "Sub Type Tool", domain: "example.org", consumer_key: "k2", shared_secret: "s2",
  url: "http://example.org/sub",
  settings: {
    "submission_type_selection" => {
      "text" => "Link Sub Tool",
      "description" => "Pick a resource",
      "require_resource_selection" => true
    }
  }
)
puts JSON.generate({ cid: c.id, aid: asg.id, tp: tp.id, sp: sp.id, op: op.id })
''')

cases = [
    ("modules_teacher", f"/courses/{setup['cid']}/modules", setup["tp"], ["Launch Mod Menu"]),
    ("modules_student", f"/courses/{setup['cid']}/modules", setup["sp"], ["Launch Mod Menu"]),
    ("modules_outsider_refused", f"/courses/{setup['cid']}/modules", setup["op"], []),
    ("assignments_new_teacher", f"/courses/{setup['cid']}/assignments/new", setup["tp"], ["Link Sub Tool", "Pick a resource"]),
    ("assignments_edit_teacher", f"/courses/{setup['cid']}/assignments/{setup['aid']}/edit", setup["tp"], ["Link Sub Tool", "Pick a resource"]),
    ("assignments_new_student_refused", f"/courses/{setup['cid']}/assignments/new", setup["sp"], []),
    ("course_home_teacher", f"/courses/{setup['cid']}", setup["tp"], ["Launch Mod Menu"]),
]

diffs = 0
for name, path, pid, markers in cases:
    r_st, _, r_b = fetch(RAILS, path, pid)
    u_st, _, u_b = fetch(RUST, path, pid)
    r_env, u_env = parse_env(r_b), parse_env(u_b)
    markers_ok = all((m in r_b) == (m in u_b) and (m in u_b) for m in markers)
    ok = (r_st == u_st) and (r_env == u_env) and markers_ok
    print(f"{'OK  ' if ok else 'DIFF'} {name:34s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        if r_env != u_env and isinstance(r_env, dict) and isinstance(u_env, dict):
            for k in sorted(set(r_env) | set(u_env)):
                if r_env.get(k) != u_env.get(k):
                    print(f"  ENV[{k}] differs:\n    rails={str(r_env.get(k))[:200]}\n    rust ={str(u_env.get(k))[:200]}")
        if not markers_ok:
            print(f"  markers mismatch: {[(m, m in r_b, m in u_b) for m in markers]}")

print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
