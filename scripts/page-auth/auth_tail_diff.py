#!/usr/bin/env python3
"""Gate 1 for small auth refusals: require_registered_user's JSON 401 on the
tokens API for a user who hasn't registered, and as_user_id naming a deleted
user (Invalid as_user_id, or ignored for a session masquerade)."""
import json, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS = f"http://{ip(RC)}:3000"
RUST = f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
s = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
a = Account.default
pre = User.create!(name: "Pre Registered"); pre.update!(workflow_state: "pre_registered")
pp = pre.pseudonyms.create!(unique_id: "pre_#{SecureRandom.hex(3)}@e.com", account: a)
admin = User.create!(name: "Admin"); admin.register!; adp = admin.pseudonyms.create!(unique_id: "adm_#{SecureRandom.hex(3)}@e.com", account: a)
a.account_users.create!(user: admin)
gone = User.create!(name: "Gone"); gone.pseudonyms.create!(unique_id: "gone_#{SecureRandom.hex(3)}@e.com", account: a); gone.destroy
merged = User.create!(name: "Merged"); merged.update_columns(workflow_state: "deleted", merged_into_user_id: admin.id)
tok = admin.access_tokens.create!(purpose: "test").full_token
puts JSON.generate({ pp: pp.id, pre: pre.id, adp: adp.id, gone: gone.id, merged: merged.id, tok: tok })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])
def get(base, path, pid=None, tok=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    if tok: h["Authorization"] = f"Bearer {tok}"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
cases = [
    ("tokens API, user not registered", f"/api/v1/users/{s['pre']}/user_generated_tokens", s["pp"], None),
    ("as_user_id of a deleted user", f"/api/v1/users/self/profile?as_user_id={s['gone']}", None, s["tok"]),
    ("as_user_id of a merged user (Rails)", f"/api/v1/users/self/profile?as_user_id={s['merged']}", None, s["tok"]),
]
diffs = 0
for name, path, pid, tok in cases:
    r, u = get(RAILS, path, pid, tok), get(RUST, path, pid, tok)
    ok = r == u; diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name:38s} rails={r[0]} {r[1][:120]} rust={u[0]} {u[1][:120]}")
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
