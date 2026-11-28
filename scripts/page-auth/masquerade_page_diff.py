#!/usr/bin/env python3
"""Gate 1 for `users#masquerade` GET: the act-as page in the bare layout,
and refusals (no become_user right, target without a login)."""
import json, re, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS = f"http://{ip(RC)}:3000"
RUST = f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
O = urllib.request.build_opener(NR)

s = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
a = Account.default
admin = User.create!(name: "Masq Admin"); ap = admin.pseudonyms.create!(unique_id: "mp_admin_#{SecureRandom.hex(3)}@e.com", account: a)
a.account_users.create!(user: admin)
t = User.create!(name: "Target Person", short_name: "Tgt", pronouns: nil); t.pseudonyms.create!(unique_id: "mp_t_#{SecureRandom.hex(3)}@e.com", account: a, sis_user_id: "sis#{SecureRandom.hex(2)}")
t.communication_channels.create!(path: "tgt_#{SecureRandom.hex(2)}@e.com", path_type: "email").confirm!
nobody = User.create!(name: "No Login")
s = User.create!(name: "Plain"); sp = s.pseudonyms.create!(unique_id: "mp_s_#{SecureRandom.hex(3)}@e.com", account: a)
puts JSON.generate({ ap: ap.id, t: t.id, nobody: nobody.id, sp: sp.id, admin: admin.id })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def fetch(base, path, pid):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(pid), "X-Canvas-Test-Reset": "1"}
    try:
        r = O.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")

def norm(b):
    b = b.replace("&#x2f;", "/")
    b = ENV_RE.sub("\nENV = <CHECKED>;\n", b)
    b = re.sub(r'\?token=eyJ[^&"\']+', "?token=JWT", b)
    b = re.sub(r"\s+", " ", b); b = re.sub(r"> <", "><", b)
    return b.strip()
def env(b):
    m = ENV_RE.search(b)
    if not m: return None
    e = json.loads(m.group(1)); e.pop("JWT", None); return e

cases = [
    ("admin act-as page", f"/users/{s['t']}/masquerade", s["ap"]),
    ("admin act-as self", f"/users/{s['admin']}/masquerade", s["ap"]),
    ("refused: plain user", f"/users/{s['t']}/masquerade", s["sp"]),
    ("refused: target without login", f"/users/{s['nobody']}/masquerade", s["ap"]),
]
diffs = 0
for name, path, pid in cases:
    r, u = fetch(RAILS, path, pid), fetch(RUST, path, pid)
    ok = r[0] == u[0] and r[1] == u[1] and norm(r[2]) == norm(u[2]) and list((env(r[2]) or {}).items()) == list((env(u[2]) or {}).items())
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name:32s} rails={r[0]} rust={u[0]}")
    if not ok:
        import difflib
        for l in difflib.unified_diff(norm(r[2]).split("><"), norm(u[2]).split("><"), lineterm="", n=0):
            if not l.startswith(("---", "+++", "@@")): print("   ", l[:250])
        re_, ue = env(r[2]) or {}, env(u[2]) or {}
        for k in sorted(set(re_) | set(ue)):
            if re_.get(k) != ue.get(k): print(f"  ENV[{k}]: rails={str(re_.get(k))[:200]} rust={str(ue.get(k))[:200]}")
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
