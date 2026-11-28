#!/usr/bin/env python3
"""Gate 1 HTTP parity: page actions requested with an axios JSON Accept (w12 non-HTML format).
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
c = a.courses.create!(name: "Files Tools Course", workflow_state: "available")
mk = lambda do |n, role|
  u = User.create!(name: n); p = u.pseudonyms.create!(unique_id: "#{n}@example.com", account: a)
  role == :t ? c.enroll_teacher(u, enrollment_state: "active") : c.enroll_student(u, enrollment_state: "active"); [u, p]
end
t, tp = mk.("ft_teacher", :t); t.set_preference(:files_ui_version, "v1")
t2, tp2 = mk.("ft_teacher2", :t)
s, sp = mk.("ft_student", :s); s.set_preference(:files_ui_version, "v1")
tool = a.context_external_tools.new(name: "a", domain: "google.com", consumer_key: "12345", shared_secret: "secret")
tool.file_index_menu = { url: "http://www.example.com", text: "Import Stuff" }
tool.file_menu = { url: "http://www.example.com", text: "Menu Stuff", accept_media_types: "image/*" }
tool.save!
t2tool = c.context_external_tools.new(name: "B tool", domain: "example.com", consumer_key: "k", shared_secret: "s")
t2tool.file_menu = { url: "http://www.example.com/x", visibility: "admins" }
t2tool.save!
asg = c.assignments.create!(title: "Essay", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
asg.grade_student(s, grade: 7, grader: t)
o = User.create!(name: "outsider"); op = o.pseudonyms.create!(unique_id: "out@example.com", account: a)
puts JSON.generate({ cid: c.id, tp: tp.id, tp2: tp2.id, sp: sp.id, op: op.id })
''')

ACCEPT = "application/json+canvas-string-ids, application/json+canvas-string-ids, application/json, text/plain, */*"
def fetch(base, path, pid, accept=ACCEPT, xhr=True):
    headers = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(pid)}
    if xhr:
        headers["X-Requested-With"] = "XMLHttpRequest"
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, (r.headers.get("Content-Type") or "").split(";")[0] + "\n" + r.read().decode("utf-8", errors="replace")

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

cid = setup["cid"]
ACC = "application/json+canvas-string-ids, application/json+canvas-string-ids, application/json, text/plain, */*"
cases = [  # (name, path, pid, accept, xhr)
    ("modules_json_xhr_teacher", f"/courses/{cid}/modules", setup["tp"], ACC, True),
    ("grades_json_xhr_student", f"/courses/{cid}/grades", setup["sp"], ACC, True),
    ("grades_html_student", f"/courses/{cid}/grades", setup["sp"], "text/html,application/xhtml+xml", False),
    ("dashboard_json_xhr_teacher", "/", setup["tp"], ACC, True),
    ("modules_json_xhr_outsider", f"/courses/{cid}/modules", setup["op"], ACC, True),
    ("files_json_xhr_falls_back", f"/courses/{cid}/files", setup["tp"], ACC, True),
    ("home_json_no_xhr_is_html", f"/courses/{cid}", setup["tp"], ACC, False),
    ("modules_plain_json_falls_back", f"/courses/{cid}/modules", setup["tp"], "application/json", True),
]
diffs = 0
for name, path, pid, acc, xhr in cases:
    r_st, r_b = fetch(RAILS, path, pid, acc, xhr)
    u_st, u_b = fetch(RUST, path, pid, acc, xhr)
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
