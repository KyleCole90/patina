#!/usr/bin/env python3
"""Gate 1 for initiate_session_from_token on a page: a valid session_token
logs its pseudonym in and redirects without the param; bad or expired
tokens are ignored. Each new session is decoded (decode_session.rb)."""
import json, re, subprocess, sys, urllib.error, urllib.request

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
subprocess.run(["docker", "cp", __file__.rsplit("/", 1)[0] + "/decode_session.rb", f"{RC}:/tmp/decode_session.rb"], check=True)
def runner(code):
    return json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])
setup = runner(r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
u = User.create!(name: "Token User"); u.register!
p = u.pseudonyms.create!(unique_id: "st_#{SecureRandom.hex(3)}@e.com", account: Account.default)
puts JSON.generate({ p: p.id })
''')
def tokens(kind):
    # a fresh token per server: each is valid for 30 seconds
    return runner(r'''
require "json"
p = Pseudonym.find(''' + str(setup["p"]) + r''')
t = case "''' + kind + r'''"
    when "valid" then SessionToken.new(p.id).to_s
    when "remember" then SessionToken.new(p.id, used_remember_me_token: true).to_s
    when "expired" then (tok = SessionToken.new(p.id); tok.created_at = 2.minutes.ago; tok.signature = nil; tok.to_s)
    when "forged" then SessionToken.new(p.id).to_s.sub(/.{4}$/, "AAAA")
    end
puts JSON.generate([t])
''')[0]
def session_keys(set_cookies):
    c = next((x.split(";", 1)[0].split("=", 1)[1] for x in set_cookies if x.startswith("_normandy_session=")), None)
    if c is None:
        return None
    out = subprocess.run(["docker", "exec", "-i", RC, "ruby", "/tmp/decode_session.rb"], input=c + "\n", text=True, capture_output=True).stdout
    return sorted(set(re.findall(r'"([a-z_]+)" =>', out)) - {"browser_key", "browser_supported", "session_id"})
def get(base, path):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    try:
        r = O.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), session_keys(r.headers.get_all("Set-Cookie") or [])
diffs = 0
cases = [("valid token on /", "/", "valid"), ("valid token on /grades", "/grades", "valid"),
         ("token among other params", "/grades?b=2&a=x%20y", "valid"),
         ("remember-me token", "/", "remember"), ("expired token", "/", "expired"), ("forged signature", "/", "forged")]
for name, path, kind in cases:
    sep = "&" if "?" in path else "?"
    r = get(RAILS, f"{path}{sep}session_token={tokens(kind)}")
    u = get(RUST, f"{path}{sep}session_token={tokens(kind)}")
    ok = r == u; diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name:24s} rails={r} rust={u}")
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
