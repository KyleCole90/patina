#!/usr/bin/env python3
"""Gate 1 for `require_reacceptance_of_terms`: a session that logged in
while the account requires new terms gets shared/terms_required (401)."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
# the specs turn forgery protection on; form_tag then emits a token
FORGERY = sys.argv[2] if len(sys.argv) > 2 else "1"
RC = f"canvas-test-server-{SLOT}"
def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()
RAILS = f"http://{ip(RC)}:3000"
RUST = f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
OPENER = urllib.request.build_opener(NoRedirect)

def runner(code):
    return subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1]

setup = json.loads(runner(r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
a = Account.default
a.authentication_providers.active.where(auth_type: "canvas").first || a.authentication_providers.create!(auth_type: "canvas")
tos = TermsOfService.ensure_terms_for_account(a); tos.update!(passive: false, terms_type: "default")
u = User.create!(name: "Terms User"); u.register!
p = u.pseudonyms.create!(unique_id: "terms_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a)
c = a.courses.create!(name: "Terms Course", workflow_state: "available"); c.enroll_student(u, enrollment_state: "active")
puts JSON.generate({ login: p.unique_id, c: c.id })
'''))

def fetch(base, path, jar, method="GET", data=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": FORGERY,
         "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, headers=h, method=method, data=data)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    sc = r.headers.get_all("Set-Cookie") or []
    return r.status, r.headers.get("Location"), sc, r.read().decode("utf-8", "replace")

jar = {}
_, _, sc, _ = fetch(RAILS, "/login/canvas", jar)
for c in sc:
    k, v = c.split(";", 1)[0].split("=", 1); jar[k] = v
data = urllib.parse.urlencode({"authenticity_token": urllib.parse.unquote(jar["_csrf_token"]),
    "pseudonym_session[unique_id]": setup["login"], "pseudonym_session[password]": "asdfasdf"}).encode()
st, loc, sc, _ = fetch(RAILS, "/login/canvas", jar, "POST", data)
assert st == 302, st
for c in sc:
    k, v = c.split(";", 1)[0].split("=", 1); jar[k] = v

def norm(b):
    b = b.replace("&#x2f;", "/")
    b = ENV_RE.sub("\nENV = <CHECKED>;\n", b)
    b = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', b)
    b = re.sub(r'\?token=eyJ[^&"\']+', "?token=JWT", b)
    b = re.sub(r"\s+", " ", b)
    b = re.sub(r"> <", "><", b)
    return b.strip()

def env(b):
    m = ENV_RE.search(b)
    if not m: return None
    e = json.loads(m.group(1)); e.pop("JWT", None)
    return e

paths = ["/", "/grades", f"/courses/{setup['c']}", "/profile/settings", "/courses"]
diffs = 0
for p in paths:
    r, u = fetch(RAILS, p, jar), fetch(RUST, p, jar)
    ok = r[0] == u[0] and r[1] == u[1] and norm(r[3]) == norm(u[3]) and list((env(r[3]) or {}).items()) == list((env(u[3]) or {}).items())
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {p:30s} rails={r[0]} rust={u[0]}")
    if not ok:
        import difflib
        for l in difflib.unified_diff(norm(r[3]).split("><"), norm(u[3]).split("><"), lineterm="", n=0):
            if not l.startswith(("---", "+++", "@@")): print("   ", l[:250])
        re_, ue = env(r[3]) or {}, env(u[3]) or {}
        for k in sorted(set(re_) | set(ue)):
            if re_.get(k) != ue.get(k): print(f"  ENV[{k}]: rails={str(re_.get(k))[:150]} rust={str(ue.get(k))[:150]}")
runner('TermsOfService.ensure_terms_for_account(Account.default).update!(passive: true); puts 1')
print(f"\n{len(paths) - diffs}/{len(paths)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
