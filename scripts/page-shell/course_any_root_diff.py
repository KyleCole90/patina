#!/usr/bin/env python3
"""Gate 1 HTTP parity for course pages under a non-default root account
(course state or root fallback via CourseShell::load_any_root).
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
def_acct = Account.default
other_root = Account.create!(name: "Other Root Account")
c = other_root.courses.create!(name: "Cross Root Course", workflow_state: "available")
t = User.create!(name: "Teacher")
tp = t.pseudonyms.create!(unique_id: "cr_t@example.com", account: def_acct)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Student")
sp = s.pseudonyms.create!(unique_id: "cr_s@example.com", account: def_acct)
c.enroll_student(s, enrollment_state: "active")
o = User.create!(name: "Outsider")
op = o.pseudonyms.create!(unique_id: "cr_o@example.com", account: def_acct)
q = c.quizzes.create!(title: "Cross Root Quiz", workflow_state: "available")
puts JSON.generate({ cid: c.id, qid: q.id, tp: tp.id, sp: sp.id, op: op.id, other_root_id: other_root.id })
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
    return body

# (name, path, pid, check_html, ignore_preexisting_env_keys)
cases = [
    ("migrations_teacher", f"/courses/{setup['cid']}/content_migrations", setup["tp"], False, ()),
    ("migrations_student_refused", f"/courses/{setup['cid']}/content_migrations", setup["sp"], True, ()),
    ("quizzes_index_teacher", f"/courses/{setup['cid']}/quizzes", setup["tp"], True, ()),
    ("quizzes_show_teacher", f"/courses/{setup['cid']}/quizzes/{setup['qid']}", setup["tp"], False, ()),
    ("quizzes_edit_teacher", f"/courses/{setup['cid']}/quizzes/{setup['qid']}/edit", setup["tp"], False, ("SUBMISSION_DOWNLOAD_DIALOG_TITLE", "FEATURES.new_math_equation_handling")),
    ("quizzes_show_outsider_refused", f"/courses/{setup['cid']}/quizzes/{setup['qid']}", setup["op"], True, ()),
    ("copy_course_teacher", f"/courses/{setup['cid']}/copy", setup["tp"], True, ()),
]

def strip_preexisting(env, keys):
    if env is None:
        return None
    out = json.loads(json.dumps(env))
    for k in keys:
        if "." in k:
            a, b = k.split(".", 1)
            if isinstance(out.get(a), dict):
                out[a].pop(b, None)
        else:
            out.pop(k, None)
    return out

diffs = 0
for name, path, pid, check_html, ignore_keys in cases:
    r_st, r_b = fetch(RAILS, path, pid)
    u_st, u_b = fetch(RUST, path, pid)
    r_env, u_env = strip_preexisting(parse_env(r_b), ignore_keys), strip_preexisting(parse_env(u_b), ignore_keys)
    html_ok = (not check_html) or (normalize_html(r_b) == normalize_html(u_b))
    ok = (r_st == u_st) and (r_env == u_env) and html_ok
    if r_st == 200 and r_env is not None:
        assert str(r_env.get("ACCOUNT_ID")) == str(setup["other_root_id"]), f"{name}: expected ACCOUNT_ID={setup['other_root_id']}, got {r_env.get('ACCOUNT_ID')}"
    print(f"{'OK  ' if ok else 'DIFF'} {name:34s} rails={r_st} rust={u_st}")
    if not ok:
        diffs += 1
        if r_env and u_env:
            for k in sorted(set(r_env) | set(u_env)):
                if r_env.get(k) != u_env.get(k):
                    print(f"  ENV[{k}]: rails={str(r_env.get(k))[:160]} rust={str(u_env.get(k))[:160]}")

print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
