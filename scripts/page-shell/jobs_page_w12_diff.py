#!/usr/bin/env python3
"""Gate 1 HTTP parity: jobs#index HTML (site admin Jobs CP page).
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
sa = Account.site_admin
mk = lambda do |n|
  u = User.create!(name: n); p = u.pseudonyms.create!(unique_id: "#{n}@example.com", account: a); [u, p]
end
admin, ap = mk.("jobs_admin"); sa.account_users.create!(user: admin)
viewer, vp = mk.("jobs_viewer")
role = custom_account_role("jobs viewer", account: sa) rescue (Role.create!(name: "jobs viewer", base_role_type: "AccountMembership", account: sa))
sa.role_overrides.create!(role: role, permission: "view_jobs", enabled: true)
sa.account_users.create!(user: viewer, role: role)
plain, pp = mk.("jobs_plain")
3.times { |i| Delayed::Job.enqueue(Delayed::PerformableMethod.new(Kernel, :sleep, args: [0]), run_at: 1.hour.from_now) }
puts JSON.generate({ ap: ap.id, vp: vp.id, pp: pp.id })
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

cases = [
    ("jobs_site_admin", "/jobs_v1", setup["ap"]),
    ("jobs_site_admin_flavor_q", "/jobs_v1?flavor=failed&q=%3Cb%3Efoo%22", setup["ap"]),
    ("jobs_viewer_only", "/jobs_v1", setup["vp"]),
    ("jobs_plain_refused", "/jobs_v1", setup["pp"]),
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
