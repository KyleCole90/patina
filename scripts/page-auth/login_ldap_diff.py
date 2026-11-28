#!/usr/bin/env python3
"""Gate 1 for GET /login/ldap (`Login::LdapController = CanvasController`):
404 without an active ldap provider, the new login page with one."""
import json, re, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
RC = f"canvas-test-server-{SLOT}"
def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()
RAILS = f"http://{ip(RC)}:3000"
RUST = f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    return subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1]

def fetch(base, path):
    # "#xhr": a jQuery-style Accept, which Rails reads as HTML (BROWSER_LIKE_ACCEPTS)
    accept = "application/json, text/javascript, */*; q=0.01" if path.endswith("#xhr") else "text/html"
    path = path.removesuffix("#xhr")
    req = urllib.request.Request(base + path, headers={"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode("utf-8", "replace")

def norm(b):
    b = b.replace("&#x2f;", "/")
    b = re.sub(r'name="csrf-token" content="[^"]+"', "CSRF", b)
    b = re.sub(r'"token":"eyJ[^"]+"', "JWT", b)
    b = re.sub(r'\?token=eyJ[^&"\']+', "?token=JWT", b)
    b = re.sub(r'"(AUTHENTICITY_TOKEN|authenticity_token)":"[^"]+"', r'"\1":"CSRF"', b)
    b = re.sub(r'name="authenticity_token" value="[^"]+"', "CSRF", b)
    b = re.sub(r"\s+", " ", b)
    b = re.sub(r"> <", "><", b)
    return b.strip()

def show(a, b):
    import difflib
    for l in difflib.unified_diff(a.split("><"), b.split("><"), lineterm="", n=0):
        if not l.startswith(("---", "+++", "@@")):
            print("   ", l[:300])

# the specs run the new login UI; the classic page stays with Rails
runner('Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default.enable_feature!(:login_registration_ui_identity); Account.default.authentication_providers.where(auth_type: "ldap").destroy_all; Account.default.authentication_providers.active.where(auth_type: "canvas").first || Account.default.authentication_providers.create!(auth_type: "canvas"); puts 1')
cases = [("no ldap provider", "/login/ldap")]
results = []
for name, path in cases:
    results.append((name, fetch(RAILS, path), fetch(RUST, path)))
runner('Account.default.authentication_providers.create!(auth_type: "ldap", auth_host: "ldap.example.com", auth_port: 389, auth_base: "dc=example,dc=com", auth_filter: "(uid={{login}})", identifier_format: "uid"); puts 1')
for name, path in [("active ldap provider", "/login/ldap"), ("active ldap, canvas page", "/login/canvas"),
                   ("canvas page, browser-like Accept", "/login/canvas#xhr")]:
    results.append((name, fetch(RAILS, path), fetch(RUST, path)))
runner('Account.default.authentication_providers.where(auth_type: "ldap").destroy_all; Account.default.disable_feature!(:login_registration_ui_identity); puts 1')
diffs = 0
for name, r, u in results:
    ok = r[0] == u[0] and norm(r[1]) == norm(u[1])
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name:28s} rails={r[0]} rust={u[0]}")
    if not ok:
        a, b = norm(r[1]), norm(u[1])
        i = next((k for k in range(min(len(a), len(b))) if a[k] != b[k]), min(len(a), len(b)))
        show(a, b)
print(f"\n{len(results) - diffs}/{len(results)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
