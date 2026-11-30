#!/usr/bin/env python3
"""Gate 1 HTTP parity (w14): rce_config tool description, bouncing
channel notice, CSRF-exempt mock_lti/authorize_redirect POSTs."""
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
c = a.courses.create!(name: "W14 Course", workflow_state: "available")
mk = ->(n) { u = User.create!(name: n); p = u.pseudonyms.create!(unique_id: "#{n}@example.com", account: a); [u, p] }
t, tp = mk.("w14_teacher"); s, sp = mk.("w14_student")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
"""

def setup(desc, bouncing):
    return rails_runner(RESET + f"""
tool = c.context_external_tools.new(name: "bob", consumer_key: "test", shared_secret: "secret", url: "http://example.com", description: {json.dumps(desc) if desc else "nil"})
tool.editor_button = {{ url: "http://example.com", icon_url: "http://example.com", canvas_icon_class: "icon" }}
tool.save!
s.show_bouncing_channel_message! if {str(bouncing).lower()}
DeveloperKey.create!(name: "w14 key", redirect_uris: ["http://example.com"])
hint = Canvas::Security.create_jwt({{ canvas_domain: "127.0.0.1:3000", verifier: "v" }}, 5.minutes.from_now)
hint2 = Canvas::Security.create_jwt({{ canvas_domain: "other.example.com:8080" }}, 5.minutes.from_now)
puts JSON.generate({{ cid: c.id, tp: tp.id, sp: sp.id, hint: hint, hint2: hint2 }})
""")

def norm(b):
    b = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', b)
    b = re.sub(r'value="[^"]+" autocomplete', 'value="X" autocomplete', b) if 'redirect-form' in b else b
    return normalize_html(b)

diffs = total = 0
def check(label, r, u):
    global diffs, total
    total += 1
    ok = r[0] == u[0] and r[1] == u[1] and (norm(r[2]) == norm(u[2]) if r[2].lstrip().startswith("<") else r[2] == u[2])
    if r[2].lstrip().startswith("<") and ok:
        ok = parse_env(r[2]) == parse_env(u[2])
    print(f"{'OK  ' if ok else 'DIFF'} {label:44s} rails={r[0]} rust={u[0]} loc={r[1]}")
    if not ok:
        diffs += 1
        a, b = norm(r[2]), norm(u[2])
        i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
        print("  rails:", r[1], a[max(0,i-200):i+200]); print("  rust: ", u[1], b[max(0,i-200):i+200])

for desc, bouncing in [("description", True), ("Plain text, two. Sentences", False), ("a *markdown* desc", True), (None, False)]:
    S = setup(desc, bouncing)
    cid = S["cid"]
    for who in ("sp", "tp"):
        p = f"/api/v1/services/rce_config?course_id={cid}"
        check(f"rce_config {desc!r} {who}", req(RAILS, "GET", p, S[who], accept="application/json"), req(RUST, "GET", p, S[who], accept="application/json"))
    for path in ("/", f"/courses/{cid}", f"/courses/{cid}/assignments"):
        check(f"bouncing={bouncing} {path}", req(RAILS, "GET", path, S["sp"]), req(RUST, "GET", path, S["sp"]))
    q = urllib.parse.urlencode({"login_hint": "lh", "lti_message_hint": S["hint"]})
    check("mock_lti login POST", req(RAILS, "POST", "/test/mock_lti/login", None, q), req(RUST, "POST", "/test/mock_lti/login", None, q))
    check("mock_lti login POST forgery on", req(RAILS, "POST", "/test/mock_lti/login", None, q, forgery="1"), req(RUST, "POST", "/test/mock_lti/login", None, q, forgery="1"))
    check("mock_lti login POST as user", req(RAILS, "POST", "/test/mock_lti/login", S["sp"], q), req(RUST, "POST", "/test/mock_lti/login", S["sp"], q))
    for hint in ("hint", "hint2"):
        form = urllib.parse.urlencode({"scope": "openid", "response_type": "id_token", "client_id": "1", "redirect_uri": "http://x/ui", "login_hint": "lh", "lti_message_hint": S[hint], "state": "asdf", "response_mode": "form_post", "nonce": "jkl", "prompt": "none", "authenticity_token": "junk"})
        check(f"authorize_redirect POST {hint}", req(RAILS, "POST", "/api/lti/authorize_redirect", None, form), req(RUST, "POST", "/api/lti/authorize_redirect", None, form))
    check("authorize_redirect POST bad hint", req(RAILS, "POST", "/api/lti/authorize_redirect", None, "lti_message_hint=bad"), req(RUST, "POST", "/api/lti/authorize_redirect", None, "lti_message_hint=bad"))
print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
