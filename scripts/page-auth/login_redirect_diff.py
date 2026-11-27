#!/usr/bin/env python3
"""Gate 1 for `require_user`'s redirect_to_login on GET /, /grades, /courses.
Each redirect's session is replayed against Rails' /login so the stored
flash and return_to are compared by behavior, not by ciphertext."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 16
def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()
RAILS = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000"
RUST = f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, path, cookie=None, method="GET", data=None, pid=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml"}
    if cookie: h["Cookie"] = cookie
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(base + path, headers=h, method=method, data=data)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    sc = r.headers.get_all("Set-Cookie") or []
    sess = next((c.split(";", 1)[0] for c in sc if c.startswith("_normandy_session=")), None)
    return r.status, r.headers.get("Location"), sess, r.read().decode("utf-8", "replace")

setup = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", r'''
require "json"
Account.default
ps = (1..40).map do
  u = User.create!(name: "Logged In")
  u.pseudonyms.create!(unique_id: "lr_#{SecureRandom.hex(4)}@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: Account.default)
end
puts JSON.generate({ pid: ps[0].id, logins: ps.map(&:unique_id) })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def jar_fetch(jar, path, method="GET", data=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml",
         "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(RAILS + path, headers=h, method=method, data=data)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    for c in r.headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1)
        jar[k] = v
    return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")

def flash_and_return(cookie):
    """What Rails does with the session: the login page's flash, then where
    a password login sends the user (session[:return_to])."""
    jar = {"_normandy_session": cookie.split("=", 1)[1]}
    st, loc, body = jar_fetch(jar, "/login")
    flashes = re.findall(r"You must be logged in to access this page", body)
    if st == 302:
        st, loc, body = jar_fetch(jar, "/login/canvas")
        flashes += re.findall(r"You must be logged in to access this page", body)
    tok = urllib.parse.unquote(jar["_csrf_token"])
    data = urllib.parse.urlencode({"authenticity_token": tok,
        "pseudonym_session[unique_id]": setup["logins"].pop(), "pseudonym_session[password]": "asdfasdf"}).encode()
    _, after, _ = jar_fetch(jar, "/login/canvas", "POST", data)
    return len(flashes), after

# an anonymous session Rails already started (a GET /login cookie)
_, _, anon_cookie, _ = fetch(RAILS, "/login/canvas")
cases = []
for path in ["/", "/grades", "/courses", "/grades?x=1"]:
    cases.append((f"anon_nocookie {path}", path, None, None))
    cases.append((f"anon_session {path}", path, anon_cookie, None))
cases.append(("logged_in /grades not redirected", "/grades", None, setup["pid"]))

diffs = 0
for name, path, ck, pid in cases:
    r = fetch(RAILS, path, ck, pid=pid)
    u = fetch(RUST, path, ck, pid=pid)
    ok = r[0] == u[0] and r[1] == u[1]
    if pid:  # logged in: only "not redirected" matters
        print(f"{'OK  ' if ok else 'DIFF'} {name:40s} rails={r[0]} rust={u[0]}")
        diffs += 0 if ok else 1
        continue
    ok = ok and (r[2] is None) == (u[2] is None)
    if ok and r[2]:
        fr, fu = flash_and_return(r[2]), flash_and_return(u[2])
        print(f"     session: rails flash/return_to={fr} rust={fu}")
        ok = fr == fu
    if ok and r[0] == 302:
        ok = r[3] == u[3]
    print(f"{'OK  ' if ok else 'DIFF'} {name:40s} rails={r[0]} {r[1]} rust={u[0]} {u[1]}")
    if not ok:
        diffs += 1
        print("  rails body:", r[3][:200]); print("  rust body: ", u[3][:200])
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
