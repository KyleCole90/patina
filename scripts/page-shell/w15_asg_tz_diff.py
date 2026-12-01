#!/usr/bin/env python3
"""Gate 1 HTTP parity (w15): assignment pages with user and course time zones."""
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
ids = {}
zc = a.courses.create!(name: "Zoned", workflow_state: "available", time_zone: "America/Los_Angeles", start_at: 30.days.ago, conclude_at: 60.days.from_now)
dc = a.courses.create!(name: "Dated sections", workflow_state: "available", time_zone: "America/Los_Angeles")
dc.course_sections.create!(name: "S2", start_at: 10.days.ago, end_at: 20.days.from_now, restrict_enrollments_to_section_dates: true)
dc.group_categories.create!(name: "GC")
[["tny", "America/New_York", :t], ["tutc", nil, :t], ["sto", "Asia/Tokyo", :s], ["sutc", nil, :s]].each do |n, tz, role|
  u, p = mk.("w15a_#{n}", tz); ids[n] = p.id
  role == :t ? zc.enroll_teacher(u, enrollment_state: "active") : zc.enroll_student(u, enrollment_state: "active")
end
t = zc.teachers.first
due = Time.zone.parse("2026-12-15 23:59:00 UTC")
a1 = zc.assignments.create!(title: "Dated", due_at: due, unlock_at: due - 10.days, lock_at: due + 2.days, points_possible: 10, submission_types: "online_text_entry", peer_reviews: true, automatic_peer_reviews: true, peer_reviews_assign_at: due + 1.day, workflow_state: "published")
a2 = zc.assignments.create!(title: "Plain", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
a3 = zc.assignments.create!(title: "Late", due_at: 3.days.ago, points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
dc.enroll_teacher(User.find(Pseudonym.find(ids["tny"]).user_id), enrollment_state: "active")
dc.enroll_teacher(User.find(Pseudonym.find(ids["tutc"]).user_id), enrollment_state: "active")
d1 = dc.assignments.create!(title: "Overridden", due_at: due, points_possible: 1, submission_types: "online_text_entry", workflow_state: "published")
o = d1.assignment_overrides.create!(set: dc.course_sections.last, due_at: due + 3.days, due_at_overridden: true, lock_at: due + 4.days, lock_at_overridden: true)
puts JSON.generate({ dc: dc.id, d1: d1.id, zc: zc.id, a1: a1.id, a2: a2.id, a3: a3.id, **ids })
""")
zc = S["zc"]
def _env(b):
    e = parse_env(b)
    if e and isinstance(e.get("ASSIGNMENT"), dict) and "secure_params" in e["ASSIGNMENT"]:
        e["ASSIGNMENT"]["secure_params"] = "JWT"
    return e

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
        ok = _env(r[2]) == _env(u[2])
        if not ok:
            er, eu = _env(r[2]) or {}, _env(u[2]) or {}
            for k in [k for k in set(er) | set(eu) if er.get(k) != eu.get(k)]: print("  env", k, "\n   rails:", json.dumps(er.get(k))[:600], "\n   rust: ", json.dumps(eu.get(k))[:600])
    print(f"{'OK  ' if ok else 'DIFF'} {label:44s} rails={r[0]} rust={u[0]} loc={r[1]}")
    if not ok:
        diffs += 1
        a, b = normalize_html(r[2]), normalize_html(u[2])
        i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
        print("  rails:", r[1], a[max(0,i-200):i+200]); print("  rust: ", u[1], b[max(0,i-200):i+200])

CASES = []
for who in ("tny", "tutc"):
    CASES += [(who, f"/courses/{zc}/assignments/new")]
    for a in ("a1", "a2", "a3"):
        CASES += [(who, f"/courses/{zc}/assignments/{S[a]}/edit"), (who, f"/courses/{zc}/assignments/{S[a]}")]
for who in ("tny", "tutc"):
    CASES += [(who, f"/courses/{S['dc']}/assignments/new"), (who, f"/courses/{S['dc']}/assignments/{S['d1']}/edit")]
for who in ("sto", "sutc"):
    for a in ("a1", "a2", "a3"):
        CASES += [(who, f"/courses/{zc}/assignments/{S[a]}")]
for who, path in CASES:
    check(f"{who} {path}", req(RAILS, "GET", path, S[who]), req(RUST, "GET", path, S[who]))
print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
