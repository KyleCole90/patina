#!/usr/bin/env python3
"""Gate 1 HTTP parity: RCS services JWT on group pages (rce_js_env with a Group context).

The JWT is decrypted on the Rails side and compared claim by claim; iat, nbf, exp
and jti are per-request and dropped.
"""
import json, re, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"

def container_ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()

RAILS = f"http://{container_ip(RAILS_C)}:3000"
RUST = f"http://{container_ip(RUST_C)}:3000"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def rails_runner(code, stdin=None):
    r = subprocess.run(
        ["docker", "exec", "-i", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        capture_output=True, text=True, input=stdin)
    if r.returncode:
        sys.exit("rails runner failed:\n" + r.stderr[-1500:])
    out = r.stdout
    return json.loads(out.strip().splitlines()[-1])

setup = rails_runner(r'''
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c = a.courses.create!(name: "RCS Course", workflow_state: "available")
c2 = a.courses.create!(name: "RCS Usage", workflow_state: "available")
c2.usage_rights_required = true; c2.save!
mk = ->(n) { u = User.create!(name: n); p = u.pseudonyms.create!(unique_id: "#{n}@example.com", account: a); [u, p] }
t, tp = mk.("rcs_teacher"); s, sp = mk.("rcs_student"); o, op = mk.("rcs_other"); ad, adp = mk.("rcs_admin")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active"); c.enroll_student(o, enrollment_state: "active")
c2.enroll_teacher(t, enrollment_state: "active"); c2.enroll_student(s, enrollment_state: "active")
a.account_users.create!(user: ad)
g = c.groups.create!(name: "G1"); g.add_user(s)
g2 = c2.groups.create!(name: "G2"); g2.add_user(s)
g3 = c.groups.create!(name: "G3 nowiki"); g3.add_user(s)
ga = a.groups.create!(name: "Acct G"); ga.add_user(ad)
[g, g2, ga].each { |x| x.wiki; x.reload.wiki_pages.create!(title: "Test Page") }
puts JSON.generate({ g: g.id, g2: g2.id, g3: g3.id, ga: ga.id, tp: tp.id, sp: sp.id, op: op.id, adp: adp.id })
''')

def fetch(base, path, pid):
    headers = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1",
               "X-Canvas-Test-Pseudonym": str(pid), "X-Canvas-Test-Rcs-Host": "rcs.example.com"}
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode("utf-8", errors="replace")

def parse_env(body):
    m = ENV_RE.search(body)
    return json.loads(m.group(1)) if m else None

S = setup
g, g2, g3, ga = S["g"], S["g2"], S["g3"], S["ga"]
cases = [
    ("member discussion new", f"/groups/{g}/discussion_topics/new", S["sp"]),
    ("member announcement new", f"/groups/{g}/discussion_topics/new?is_announcement=true", S["sp"]),
    ("member pages index", f"/groups/{g}/pages", S["sp"]),
    ("member page edit", f"/groups/{g}/pages/test-page/edit", S["sp"]),
    ("teacher discussion new", f"/groups/{g}/discussion_topics/new", S["tp"]),
    ("teacher pages index", f"/groups/{g}/pages", S["tp"]),
    ("usage rights course group", f"/groups/{g2}/discussion_topics/new", S["sp"]),
    ("group without wiki", f"/groups/{g3}/discussion_topics/new", S["sp"]),
    ("account group admin", f"/groups/{ga}/discussion_topics/new", S["adp"]),
    ("account group pages", f"/groups/{ga}/pages", S["adp"]),
    ("non-member refused", f"/groups/{g}/discussion_topics/new", S["op"]),
]
results = []
for name, path, pid in cases:
    results.append((name, fetch(RAILS, path, pid), fetch(RUST, path, pid)))

jwts = []
for _, (_, rb), (_, ub) in results:
    for b in (rb, ub):
        e = parse_env(b) or {}
        jwts.append(e.get("JWT"))
decoded = rails_runner(r'''
require "json"
toks = JSON.parse($stdin.read)
key = "astringthatisactually32byteslong"
puts JSON.generate(toks.map { |t|
  next nil unless t.is_a?(String) && t.length > 20
  jwe = JSON::JWT.decode(Base64.urlsafe_decode64(t), key)
  inner = JSON::JWT.decode(jwe.plain_text, key)
  inner.to_h.except("iat", "nbf", "exp", "jti")
})
''', stdin=json.dumps(jwts))

diffs = 0
for i, (name, (r_st, r_b), (u_st, u_b)) in enumerate(results):
    r_env, u_env = parse_env(r_b) or {}, parse_env(u_b) or {}
    r_jwt, u_jwt = decoded[2 * i], decoded[2 * i + 1]
    keys = ["RICH_CONTENT_APP_HOST", "RICH_CONTENT_CAN_UPLOAD_FILES", "RICH_CONTENT_CAN_EDIT_FILES", "context_asset_string"]
    env_ok = all(r_env.get(k) == u_env.get(k) for k in keys) and ("JWT" in r_env) == ("JWT" in u_env)
    ok = r_st == u_st and env_ok and r_jwt == u_jwt
    print(f"{'OK  ' if ok else 'DIFF'} {name:28s} rails={r_st} rust={u_st} jwt={json.dumps(r_jwt and r_jwt.get('workflow_state'))} ctx={r_jwt and r_jwt.get('context_type')}")
    if not ok:
        diffs += 1
        print("   rails jwt:", r_jwt); print("   rust  jwt:", u_jwt)
        for k in keys:
            if r_env.get(k) != u_env.get(k):
                print(f"   ENV[{k}] rails={r_env.get(k)} rust={u_env.get(k)}")
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
