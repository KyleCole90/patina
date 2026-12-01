#!/usr/bin/env python3
"""Gate 1 HTTP parity (w15): pages with a non-UTC user time zone."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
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



def req(base, method, path, pid=None, data=None, accept="text/html,application/xhtml+xml", forgery=None):
    headers = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if forgery:
        headers["X-Canvas-Test-Forgery"] = forgery
    if pid:
        headers["X-Canvas-Test-Pseudonym"] = str(pid)
    body = None
    if data is not None:
        body = data.encode()
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    r0 = urllib.request.Request(base + path, data=body, headers=headers, method=method)
    try:
        r = OPENER.open(r0)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read().decode("utf-8", errors="replace")

RESET = r"""
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c = a.courses.create!(name: "W15 Course", workflow_state: "available")
mk = ->(n, tz) { u = User.create!(name: n, time_zone: tz); p = u.pseudonyms.create!(unique_id: "#{n}@example.com", account: a); [u, p] }
"""

S = rails_runner(RESET + r"""
t, tp = mk.("w15_teacher", "America/New_York")
ids = {}
[["tokyo", "Asia/Tokyo"], ["minsk", "Minsk"], ["alaska", "Alaska"], ["utc", nil], ["samoa", "Pacific/Apia"], ["hawaii", "Hawaii"]].each do |n, tz|
  u, p = mk.("w15_#{n}", tz); c.enroll_student(u, enrollment_state: "active"); ids[n] = p.id
  if n == "minsk" || n == "hawaii"
    u.set_preference(:dashboard_view, "planner") rescue u.preferences[:dashboard_view] = "planner"; u.save!
  end
end
c.enroll_teacher(t, enrollment_state: "active")
pg = c.wiki_pages.create!(title: "todo", body: "hi", todo_date: 2.days.from_now)
lk = c.wiki_pages.create!(title: "locked", body: "x")
m = c.context_modules.create!(name: "M1", unlock_at: 3.days.from_now)
m.add_item(type: "wiki_page", id: lk.id)
asg = c.assignments.create!(title: "A1", due_at: 1.day.from_now, points_possible: 5)
ga = c.assignments.create!(title: "PA", submission_types: "wiki_page"); ga.wiki_page.update!(title: "graded") rescue c.wiki_pages.create!(title: "graded", assignment: ga)
lv = Account.create!(name: "Other Root"); oc = lv.courses.create!(name: "Other", workflow_state: "available"); oc.enroll_teacher(t, enrollment_state: "active")
sub = lv.sub_accounts.create!(name: "subadubdub"); sc = sub.courses.create!(name: "Sub", workflow_state: "available")
adm, admp = mk.("w15_admin", nil); sub.account_users.create!(user: adm); ids["adm"] = admp.id
ut, utp = mk.("w15_tutc", nil); c.enroll_teacher(ut, enrollment_state: "active"); oc.enroll_teacher(ut, enrollment_state: "active"); ids["tutc"] = utp.id
zc = a.courses.create!(name: "Zoned", workflow_state: "available", time_zone: "America/Los_Angeles"); zc.enroll_teacher(ut, enrollment_state: "active"); zc.enroll_student(User.find(Pseudonym.find(ids["utc"]).user_id), enrollment_state: "active")
zc2 = a.courses.create!(name: "Zoned2", workflow_state: "available", time_zone: "Central Time (US & Canada)"); zc2.enroll_teacher(ut, enrollment_state: "active")
ids["zc"] = zc.id; ids["zc2"] = zc2.id; ids["sc"] = sc.id
c.account.enable_feature!(:student_planner) rescue nil
puts JSON.generate({ ocid: oc.id, cid: c.id, tp: tp.id, asg: asg.id, **ids })
""")
cid = S["cid"]

diffs = total = 0
# allowed difference: the order of attributes inside one tag (the course
# settings form's hidden inputs and options differ from Rails in order only)
_ATTR = re.compile(r"""\s+([^\s=>/"']+)(?:\s*=\s*("[^"]*"|'[^']*'|[^\s>"']+))?""")
def _sort_attrs(m):
    name, rest, close = m.group(1), m.group(2), m.group(3)
    attrs = sorted(a.group(1) + ("" if a.group(2) is None else "=" + (a.group(2) if a.group(2).startswith('"') else '"' + a.group(2).strip("'") + '"')) for a in _ATTR.finditer(rest))
    return "<" + name + "".join(" " + a for a in attrs) + close
_nh0 = normalize_html
def normalize_html(b):
    return re.sub(r"""<([a-zA-Z][a-zA-Z0-9]*)((?:\s+[^\s=>/"']+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>"']+))?)*)\s*(/?>)""", _sort_attrs, _nh0(b))
def check(label, r, u):
    global diffs, total
    total += 1
    html = r[2].lstrip().startswith("<")
    ok = r[0] == u[0] and r[1] == u[1] and (normalize_html(r[2]) == normalize_html(u[2]) if html else r[2] == u[2])
    if html and ok:
        ok = parse_env(r[2]) == parse_env(u[2])
        if not ok:
            er, eu = parse_env(r[2]) or {}, parse_env(u[2]) or {}
            for k in [k for k in set(er) | set(eu) if er.get(k) != eu.get(k)]: print("  env", k, "\n   rails:", json.dumps(er.get(k))[:600], "\n   rust: ", json.dumps(eu.get(k))[:600])
    print(f"{'OK  ' if ok else 'DIFF'} {label:44s} rails={r[0]} rust={u[0]} loc={r[1]}")
    if not ok:
        diffs += 1
        a, b = normalize_html(r[2]), normalize_html(u[2])
        i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
        print("  rails:", r[1], a[max(0,i-200):i+200]); print("  rust: ", u[1], b[max(0,i-200):i+200])

CASES = [(n, "/") for n in ("tokyo", "minsk", "alaska", "utc", "samoa", "hawaii")]
CASES += [(n, f"/courses/{cid}/pages/todo") for n in ("alaska", "tokyo", "utc", "tp")]
CASES += [(n, f"/courses/{cid}/pages/locked") for n in ("alaska", "utc")]
CASES += [(n, f"/courses/{cid}/pages/graded") for n in ("alaska", "utc")]
CASES += [("tp", "/"), ("tp", f"/courses/{cid}/link_validator"), ("tp", f"/courses/{S['ocid']}/link_validator"), ("utc", f"/courses/{S['ocid']}/link_validator")]
CASES += [("tutc", f"/courses/{S['zc']}/calendar_events/new"), ("tutc", f"/courses/{S['zc']}/settings"), ("tutc", f"/courses/{S['zc2']}/settings"), ("tp", f"/courses/{S['zc']}/settings")]
CASES += [("utc", f"/courses/{S['zc']}/calendar_events/new"), ("utc", f"/courses/{S['zc']}/settings"), ("utc", f"/courses/{S['zc']}/assignments")]
CASES += [("adm", f"/courses/{S['sc']}/settings"), ("adm", f"/courses/{S['sc']}/users"), ("tutc", f"/courses/{S['ocid']}/settings"), ("tutc", f"/courses/{S['ocid']}/users"), ("utc", f"/courses/{S['ocid']}/users"), ("adm", f"/courses/{cid}/users"), ("adm", f"/courses/{cid}/link_validator"), ("utc", f"/courses/{S['ocid']}/settings")]
CASES += [("tutc", f"/courses/{S['ocid']}/link_validator"), ("tutc", f"/courses/{S['ocid']}/external_content/success/external_tool_dialog?return_type=lti_launch_url&url=http%3A%2F%2Fx.com&title=T&text=X"), ("tutc", f"/courses/{cid}/external_content/success/external_tool_dialog?return_type=lti_launch_url&url=http%3A%2F%2Fx.com&title=T&text=X")]
CASES += [("tp", f"/courses/{cid}/assignments/syllabus"), ("tokyo", f"/courses/{cid}/assignments/syllabus"), ("samoa", f"/courses/{cid}/assignments/syllabus"), ("tutc", f"/courses/{S['zc']}/assignments/syllabus"), ("utc", f"/courses/{S['zc']}/assignments/syllabus")]
CASES += [(n, p) for n, p in EXTRA_CASES] if "EXTRA_CASES" in globals() else []
for who, path in CASES:
    check(f"{who} {path}", req(RAILS, "GET", path, S[who]), req(RUST, "GET", path, S[who]))
# global announcements: none, then current and past ones (6 current, so two pages)
check("utc /account_notifications none", req(RAILS, "GET", "/account_notifications", S["utc"]), req(RUST, "GET", "/account_notifications", S["utc"]))
rails_runner(r"""
a = Account.default; u = User.find_by(name: "w15_teacher")
6.times { |i| AccountNotification.create!(account: a, user: u, subject: "current #{i}", message: "hi <b>there</b> {{ACCOUNT_DOMAIN}}", start_at: 2.days.ago, end_at: (5 + i).days.from_now) }
AccountNotification.create!(account: a, user: u, subject: "past one", message: "from the past", start_at: 6.days.ago, end_at: 5.days.ago, icon: "information")
AccountNotification.create!(account: a, user: u, subject: "long ago", message: "old", start_at: 300.days.ago, end_at: 200.days.ago)
AccountNotification.create!(account: Account.site_admin, user: u, subject: "sa", message: "site admin", start_at: 1.day.ago, end_at: 1.day.from_now, icon: "error")
puts "{}"
""")
for who in ("utc", "tokyo", "tp"):
    check(f"{who} /account_notifications", req(RAILS, "GET", "/account_notifications", S[who]), req(RUST, "GET", "/account_notifications", S[who]))
check("utc / with announcements", req(RAILS, "GET", "/", S["utc"]), req(RUST, "GET", "/", S["utc"]))

def plain(r):
    return (r[0], r[1], r[2])
for label, body, who in [("foo", "SAMLResponse=foo", None), ("request foo", "SAMLRequest=foo&RelayState=x", None), ("junk chars", "SAMLResponse=%21%21Zm9v%3D%3D", None), ("xml", "SAMLResponse=PHNhbWw%2B", None), ("missing", "x=1", None), ("logged in", "SAMLResponse=foo", "utc")]:
    pid = S[who] if who else None
    check(f"POST /login/saml {label}", req(RAILS, "POST", "/login/saml", pid, body), req(RUST, "POST", "/login/saml", pid, body))
print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
