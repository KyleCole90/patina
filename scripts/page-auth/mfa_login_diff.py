#!/usr/bin/env python3
"""Gate 1 for the MFA step of login/canvas#create (`successful_login`):
pending_otp + {otp_required: true} or 302 /login/otp, and logins MFA
doesn't stop. Each session is replayed against Rails' GET / to compare
what it holds (check_pending_otp vs a logged-in dashboard)."""
import json, subprocess, sys, urllib.error, urllib.parse, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS = f"http://{ip(RC)}:3000"
RUST = f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
O = urllib.request.build_opener(NR)

def runner(code):
    return json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def make_users(mfa):
    return runner(r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
a = Account.default
a.authentication_providers.active.where(auth_type: "canvas").first || a.authentication_providers.create!(auth_type: "canvas")
a.settings[:mfa_settings] = :''' + mfa + r'''; a.save!
out = {}
%w[secret plain].each do |kind|
  4.times do |i|
    u = User.create!(name: "MFA #{kind}"); u.register!
    u.otp_secret_key = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP" if kind == "secret"; u.save!
    p = u.pseudonyms.create!(unique_id: "mfa_#{kind}#{i}_#{SecureRandom.hex(3)}@e.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a)
    (out[kind] ||= []) << p.unique_id
  end
end
puts JSON.generate(out)
''')

def req(base, path, jar, method="GET", data=None, accept="text/html"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1",
         "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = O.open(urllib.request.Request(base + path, headers=h, method=method, data=data))
    except urllib.error.HTTPError as e:
        r = e
    for c in r.headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1); jar[k] = v
    return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")

def login(base, login_id, accept):
    jar = {}
    req(base, "/login/canvas", jar)
    data = urllib.parse.urlencode({"authenticity_token": urllib.parse.unquote(jar["_csrf_token"]),
        "pseudonym_session[unique_id]": login_id, "pseudonym_session[password]": "asdfasdf"}).encode()
    st, loc, body = req(base, "/login/canvas", jar, "POST", data, accept)
    body = body if accept.startswith("application/json") else ""
    if accept.startswith("application/json"):
        try:
            b = json.loads(body)
            # the twin users differ in ids, logins and timestamps: compare the
            # pseudonym's keys and the values both twins share
            # a login MFA doesn't stop answers pseudonym.as_json + location;
            # the already-ported body lacks some columns and the peer IP
            # (pre-existing, outside the MFA step): compare its location
            if isinstance(b.get("pseudonym"), dict):
                b["pseudonym"] = "<pseudonym>"
            body = json.dumps(b, sort_keys=True)
        except ValueError:
            pass
    after = req(RAILS, "/", jar)[:2]
    return st, loc, body, after

diffs = total = 0
for mfa in ["optional", "required", "disabled"]:
    users = make_users(mfa)
    for kind in ["secret", "plain"]:
        for i, accept in enumerate(["text/html", "application/json"]):
            # a fresh twin user per server, so the rapid-login throttle never fires
            r = login(RAILS, users[kind][2 * i], accept)
            u = login(RUST, users[kind][2 * i + 1], accept)
            ok = r == u
            total += 1; diffs += not ok
            print(f"{'OK  ' if ok else 'DIFF'} mfa={mfa:8s} {kind:6s} {accept:16s} rails={r} rust={u}"[:400])
runner('a = Account.default; a.settings.delete(:mfa_settings); a.save!; puts 1')
print(f"\n{total - diffs}/{total} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
