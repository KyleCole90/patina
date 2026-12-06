#!/usr/bin/env python3
"""Gate 1 HTTP parity: root account global_navigation tools with
`required_permissions`, checked on the page's context (the root account
on root pages; other contexts fall back). Usage: SLOT"""
import json, re, subprocess, sys, urllib.error, urllib.request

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


RESET = r"""
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c = a.courses.create!(name: "GN Course", workflow_state: "available")
mk = ->(n) { u = User.create!(name: n); p = u.pseudonyms.create!(unique_id: "#{n}@example.com", account: a); [u, p] }
t, tp = mk.("gn_teacher"); s, sp = mk.("gn_student"); ad, adp = mk.("gn_admin")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
a.account_users.create!(user: ad)
"""

SCENARIOS = {
    "manage_calendar perms": '{url: "http://example.com/x", text: "Perm Tool", required_permissions: "manage_assignments_add,manage_calendar"}',
    "admin-only perm": '{url: "http://example.com/x", text: "Admin Perm", required_permissions: "manage_account_settings"}',
    "perm and admins": '{url: "http://example.com/x", text: "Both", visibility: "admins", required_permissions: "read_reports"}',
}

def setup(placement):
    return rails_runner(RESET + f"""
tool = a.context_external_tools.new(name: "Commons Tool", domain: "canvaslms.com", consumer_key: "12345", shared_secret: "secret")
tool.set_extension_setting(:global_navigation, {placement})
tool.save!
puts JSON.generate({{ cid: c.id, aid: a.id, tp: tp.id, sp: sp.id, adp: adp.id, tool: tool.id }})
""")

cases = []
diffs = 0
total = 0
for scen, placement in SCENARIOS.items():
    S = setup(placement)
    cid = S["cid"]
    for name, path, pid in [
        ("courses admin", "/courses", S["adp"]),
        ("courses teacher", "/courses", S["tp"]),
        ("courses student", "/courses", S["sp"]),
        ("dashboard admin", "/", S["adp"]),
        ("dashboard teacher", "/", S["tp"]),
        ("account admin", f"/accounts/{S['aid']}", S["adp"]),
        ("course home teacher", f"/courses/{cid}", S["tp"]),
        ("profile student", "/profile", S["sp"]),
    ]:
        total += 1
        r_st, r_b = fetch(RAILS, path, pid)
        u_st, u_b = fetch(RUST, path, pid)
        r_env, u_env = parse_env(r_b), parse_env(u_b)
        a, b = normalize_html(r_b), normalize_html(u_b)
        ok = r_st == u_st and r_env == u_env and a == b
        shown = "globalNavExternalTool" in r_b
        print(f"{'OK  ' if ok else 'DIFF'} {scen:20s} {name:22s} rails={r_st} rust={u_st} tool_in_nav={shown}")
        if not ok:
            diffs += 1
            if r_env and u_env:
                for k in sorted(set(r_env) | set(u_env)):
                    if r_env.get(k) != u_env.get(k):
                        rv, uv = r_env.get(k), u_env.get(k)
                        if isinstance(rv, dict) and isinstance(uv, dict):
                            for kk in sorted(set(rv) | set(uv)):
                                if rv.get(kk) != uv.get(kk):
                                    print(f"  ENV[{k}][{kk}]: rails={str(rv.get(kk))[:160]} rust={str(uv.get(kk))[:160]}")
                        else:
                            print(f"  ENV[{k}]: rails={str(rv)[:160]} rust={str(uv)[:160]}")
            if a != b:
                i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
                print("  rails:", a[max(0,i-200):i+200]); print("  rust: ", b[max(0,i-200):i+200])
print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
