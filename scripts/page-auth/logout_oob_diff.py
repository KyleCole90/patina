#!/usr/bin/env python3
"""Gate 1 for login#logout_landing's logout_confirm page (logged in) and
oauth2_provider#auth's out-of-band failsafe page (code or error)."""
import json, re, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
FORGERY = sys.argv[2] if len(sys.argv) > 2 else "1"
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
u = User.create!(name: "Logout User"); p = u.pseudonyms.create!(unique_id: "lo_#{SecureRandom.hex(3)}@e.com", account: Account.default)
puts JSON.generate({ p: p.id })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def fetch(base, path, pid):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": FORGERY}
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        r = O.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
def norm(b):
    b = b.replace("&#x2f;", "/")
    b = ENV_RE.sub("\nENV = <CHECKED>;\n", b)
    b = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', b)
    b = re.sub(r'\?token=eyJ[^&"\']+', "?token=JWT", b)
    b = re.sub(r"\s+", " ", b); b = re.sub(r"> <", "><", b)
    return b.strip()
def env(b):
    m = ENV_RE.search(b)
    if not m: return None
    e = json.loads(m.group(1)); e.pop("JWT", None); return e
cases = [
    ("logout confirm, logged in", "/logout", s["p"]),
    ("logout, nobody logged in", "/logout", None),
    ("oauth2 oob code, logged in", "/login/oauth2/auth?code=abc", s["p"]),
    ("oauth2 oob error, logged in", "/login/oauth2/auth?error=access_denied", s["p"]),
    ("oauth2 oob, nobody logged in", "/login/oauth2/auth?code=abc", None),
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
