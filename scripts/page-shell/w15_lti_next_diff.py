#!/usr/bin/env python3
"""Gate 1 HTTP parity (w15): assignment edit with an LTI 1.3 submission_type_selection tool."""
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
t, tp = mk.("w15l_t", nil); s, sp = mk.("w15l_s", nil)
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
key = DeveloperKey.new(account: c.account); key.generate_rsa_keypair!; key.save!
key.developer_key_account_bindings.first.update!(workflow_state: "on")
tool = c.context_external_tools.create!(context: c.account, consumer_key: "key", shared_secret: "secret", name: "test tool", domain: "https://www.tool.com", url: "https://www.tool.com/launch?deep_link_location=xyz", lti_version: "1.3", workflow_state: "public", developer_key: key)
tool.submission_type_selection = { enabled: true, placement: "submission_type_selection", message_type: "LtiDeepLinkingRequest", target_link_uri: "http://www.tool.com/launch?placement=submission_type_selection" }
tool.assignment_selection = { enabled: true, placement: "assignment_selection", message_type: "LtiDeepLinkingRequest", target_link_uri: "http://www.tool.com/launch?placement=assignment_selection" }
tool.save!
a1 = c.assignments.create!(submission_types: "external_tool", external_tool_tag_attributes: { content: tool, url: tool.url }, points_possible: "10")
a2 = c.assignments.create!(title: "plain", points_possible: 1)
ctl = Lti::ContextControl.where(deployment_id: tool.id).count rescue -1
puts JSON.generate({ cid: c.id, tp: tp.id, sp: sp.id, a1: a1.id, a2: a2.id, controls: ctl })
""")
print("context controls:", S["controls"])
cid = S["cid"]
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

CASES = [("tp", f"/courses/{cid}/assignments/{S['a1']}/edit"), ("tp", f"/courses/{cid}/assignments/{S['a2']}/edit"), ("tp", f"/courses/{cid}/assignments/new")]
for who, path in CASES:
    check(f"{who} {path}", req(RAILS, "GET", path, S[who]), req(RUST, "GET", path, S[who]))
# and with the tool's context controls removed
rails_runner(r"""
Lti::ContextControl.delete_all rescue nil
puts "{}"
""")
for who, path in CASES:
    check(f"no controls {who} {path}", req(RAILS, "GET", path, S[who]), req(RUST, "GET", path, S[who]))
# and with lti_registrations_next off for the root
print(rails_runner(r"""
Account.default.disable_feature!(:lti_registrations_next)
puts JSON.generate({ on: Account.default.feature_enabled?(:lti_registrations_next) })
"""))
for who, path in CASES:
    check(f"flag off {who} {path}", req(RAILS, "GET", path, S[who]), req(RUST, "GET", path, S[who]))
print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
