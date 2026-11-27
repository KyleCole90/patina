#!/usr/bin/env python3
"""Gate 1 HTTP parity for masquerading (acting-as-user + Student View bar)
and non-API masquerade permission checks.
"""
import json, re, subprocess, sys, urllib.error, urllib.request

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
admin = User.create!(name: "Site Admin")
admin_p = admin.pseudonyms.create!(unique_id: "masq_admin@example.com", account: a)
a.account_users.create!(user: admin)
c = a.courses.create!(name: "Masq Course", workflow_state: "available")
t = User.create!(name: "Teacher")
tp = t.pseudonyms.create!(unique_id: "masq_t@example.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Student")
sp = s.pseudonyms.create!(unique_id: "masq_s@example.com", account: a)
c.enroll_student(s, enrollment_state: "active")
fake = c.student_view_student
c.context_modules.create!(name: "Mod 1")
puts JSON.generate({ aid: a.id, cid: c.id, admin_id: admin.id, admin_p: admin_p.id, tp: tp.id, sid: s.id, sp: sp.id, fake_id: fake.id })
''')

def fetch(base, method, path, pid, cookie=None):
    headers = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(pid)}
    if cookie:
        headers["Cookie"] = cookie
    req = urllib.request.Request(base + path, headers=headers, method=method)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    sc = r.headers.get_all("Set-Cookie") or []
    return r.status, {k.lower(): v for k, v in r.headers.items()}, sc, r.read().decode("utf-8", errors="replace")

def session_cookie(sc):
    for c in sc:
        if c.startswith("_normandy_session="):
            return c.split(";", 1)[0]
    return None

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
    # pre-existing modules-page diff, also for a plain student: padding
    # spaces inside a hidden template's class attribute
    body = re.sub(r'class="\s*([^"]*?)\s*"', r'class="\1"', body)
    body = re.sub(r'\s+>', '>', body)
    body = re.sub(r'>\s+', '>', body)
    body = re.sub(r'\s+<', '<', body)
    body = re.sub(r'\s+', ' ', body).strip()
    return body

# Start masquerading as student via Rails POST /users/:sid/masquerade
_, _, sc_act, _ = fetch(RAILS, "POST", f"/users/{setup['sid']}/masquerade", setup["admin_p"])
act_cookie = session_cookie(sc_act)
# Start student view via Rails POST /courses/:cid/student_view
_, _, sc_sv, _ = fetch(RAILS, "POST", f"/courses/{setup['cid']}/student_view", setup["tp"])
sv_cookie = session_cookie(sc_sv)

cases = [
    ("teacher_student_view_dashboard", "GET", "/", setup["tp"], sv_cookie),
    ("teacher_student_view_course", "GET", f"/courses/{setup['cid']}", setup["tp"], sv_cookie),
    ("teacher_student_view_modules", "GET", f"/courses/{setup['cid']}/modules", setup["tp"], sv_cookie),
    ("teacher_student_view_settings", "GET", f"/courses/{setup['cid']}/settings", setup["tp"], sv_cookie),
    ("teacher_student_view_account", "GET", f"/accounts/{setup['aid']}", setup["tp"], sv_cookie),
    ("teacher_student_view_users", "GET", f"/courses/{setup['cid']}/users", setup["tp"], sv_cookie),
    ("admin_acting_as_users", "GET", f"/courses/{setup['cid']}/users", setup["admin_p"], act_cookie),
    ("student_modules_direct", "GET", f"/courses/{setup['cid']}/modules", setup["sp"], None),
    ("student_course_direct", "GET", f"/courses/{setup['cid']}", setup["sp"], None),
    ("student_forged_cookie_none", "GET", "/", setup["sp"], act_cookie),
    ("admin_acting_as_dashboard", "GET", "/", setup["admin_p"], act_cookie),
    ("admin_acting_as_course", "GET", f"/courses/{setup['cid']}", setup["admin_p"], act_cookie),
    ("admin_stop_masquerade", "POST", f"/users/{setup['admin_id']}/masquerade", setup["admin_p"], act_cookie),
    ("teacher_student_view_assignments", "GET", f"/courses/{setup['cid']}/assignments", setup["tp"], sv_cookie),
    ("student_cannot_masq_refused", "GET", f"/?as_user_id={setup['admin_id']}", setup["sp"], None),
]

diffs = 0
for name, method, path, pid, ck in cases:
    r_st, r_h, _, r_b = fetch(RAILS, method, path, pid, ck)
    u_st, u_h, _, u_b = fetch(RUST, method, path, pid, ck)
    r_env, u_env = parse_env(r_b), parse_env(u_b)
    ok = (r_st == u_st) and (r_h.get("location") == u_h.get("location")) and (r_st != 200 or r_h.get("x-canvas-real-user-id") == u_h.get("x-canvas-real-user-id")) and (r_env == u_env) and (normalize_html(r_b) == normalize_html(u_b))
    print(f"{'OK  ' if ok else 'DIFF'} {name:34s} rails={r_st} rust={u_st}")
    if not ok:
        for k in ("location", "x-canvas-real-user-id", "x-canvas-user-id"):
            if r_h.get(k) != u_h.get(k): print(f"  {k}: rails={r_h.get(k)} rust={u_h.get(k)}")
    if not ok and normalize_html(r_b) != normalize_html(u_b):
        a, b = normalize_html(r_b), normalize_html(u_b)
        i = next((k for k in range(min(len(a), len(b))) if a[k] != b[k]), min(len(a), len(b)))
        print("  html rails:", a[max(0, i-150):i+250]); print("  html rust: ", b[max(0, i-150):i+250])
    if not ok:
        diffs += 1
        r_m, u_m = ENV_RE.search(r_b), ENV_RE.search(u_b)
        if r_m and u_m:
            re_j, ue_j = json.loads(r_m.group(1)), json.loads(u_m.group(1))
            for k in sorted(set(re_j) | set(ue_j)):
                if re_j.get(k) != ue_j.get(k):
                    print(f"  ENV[{k}]: rails={str(re_j.get(k))[:160]} rust={str(ue_j.get(k))[:160]}")

print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
