#!/usr/bin/env python3
"""Gate 1 for oauth2_provider#confirm's special_confirm_message: the Canvas
Commons developer key's data residency notice (US and regional)."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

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
def runner(code):
    return json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])
s = runner(r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
a = Account.default
a.authentication_providers.active.where(auth_type: "canvas").first || a.authentication_providers.create!(auth_type: "canvas")
keys = %w[http://www.example.com http://commons-sin-prod.instructure.com http://commons.eu-central.canvaslms.com].map do |uri|
  k = DeveloperKey.create!(redirect_uri: uri, name: "Commons", scopes: ["url:GET|/api/v1/accounts"], require_scopes: true)
  k.developer_key_account_bindings.find_or_create_by!(account: Account.site_admin).update!(workflow_state: "on")
  k
end
logins = (1..6).map do
  u = User.create!(name: "OAuth User"); u.register!
  u.pseudonyms.create!(unique_id: "oc_#{SecureRandom.hex(3)}@e.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a).unique_id
end
puts JSON.generate({ keys: keys.map { |k| [k.global_id, k.id, k.redirect_uri] }, logins: logins })
''')
def req(base, path, jar, method="GET", data=None):
    # the specs turn forgery protection on
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "1",
         "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode({**data, "authenticity_token": urllib.parse.unquote(jar.get("_csrf_token", ""))}).encode()
    try:
        r = O.open(urllib.request.Request(base + path, headers=h, method=method, data=data))
    except urllib.error.HTTPError as e:
        r = e
    for c in r.headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1); jar[k] = v
    return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
def norm(b):
    b = b.replace("&#x2f;", "/")
    b = ENV_RE.sub("\nENV = <CHECKED>;\n", b)
    b = re.sub(r'name="(authenticity_token|custom_csrf_token)" (id="custom_csrf_token" )?value="[^"]+"', r'name="\1" \2value="X"', b)
    b = re.sub(r'value="[0-9a-f]{48}"', 'value="X"', b)
    b = re.sub(r'href="http://127.0.0.1:3000/about/\d+">[^<]+<', 'href="ABOUT">NAME<', b)
    b = re.sub(r"\s+", " ", b); b = re.sub(r"> <", "><", b)
    return b.strip()
def confirm(base, login, key_id, uri):
    jar = {}
    req(base, "/login/canvas", jar)
    req(base, "/login/canvas", jar, "POST", {"pseudonym_session[unique_id]": login, "pseudonym_session[password]": "asdfasdf"})
    q = urllib.parse.urlencode({"response_type": "code", "client_id": key_id, "redirect_uri": uri, "scopes": "url:GET|/api/v1/accounts"})
    st, loc, _ = req(base, f"/login/oauth2/auth?{q}", jar)
    return (st, loc), req(base, "/login/oauth2/confirm", jar)
diffs = n = 0
for setting in ("commons", "other key"):
    for i, (gid, kid, uri) in enumerate(s["keys"]):
        cid = gid if setting == "commons" else gid + 1
        runner(f'Setting.set("commons_developer_key_id", "{cid}"); puts 1')
        login_r, login_u = s["logins"][2 * i], s["logins"][2 * i + 1]
        (ar, r), (au, u) = confirm(RAILS, login_r, gid, uri), confirm(RUST, login_u, gid, uri)
        ok = ar == au and r[0] == u[0] and norm(r[2]) == norm(u[2])
        n += 1; diffs += not ok
        print(f"{'OK  ' if ok else 'DIFF'} {setting:9s} {uri:42s} rails={r[0]} rust={u[0]} residency={'which is' in r[2]}")
        if not ok:
            import difflib
            for l in difflib.unified_diff(norm(r[2]).split("><"), norm(u[2]).split("><"), lineterm="", n=0):
                if not l.startswith(("---", "+++", "@@")): print("   ", l[:300])
        if setting == "other key":
            break
runner('Setting.set("commons_developer_key_id", nil); puts 1')
print(f"\n{n - diffs}/{n} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
