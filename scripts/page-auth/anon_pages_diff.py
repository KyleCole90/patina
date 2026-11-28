#!/usr/bin/env python3
"""Gate 1 for pages rendered for nobody logged in (Shell::load_anonymous):
the 404 page for an unknown /login/:id (rescue_action_in_public), and the
session it writes."""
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
s = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
a = Account.default
a.authentication_providers.active.where(auth_type: "canvas").first || a.authentication_providers.create!(auth_type: "canvas")
ps = (1..4).map do
  u = User.create!(name: "Anon Pages"); u.register!
  u.pseudonyms.create!(unique_id: "ap_#{SecureRandom.hex(3)}@e.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a)
end
a.settings[:enable_course_catalog] = true; a.save!
2.times { |i| a.courses.create!(name: "Catalog #{i}", workflow_state: "available", indexed: true, is_public: i.zero?) }
puts JSON.generate({ logins: ps.map(&:unique_id), p: ps[0].id })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def req(base, path, jar, method="GET", data=None, pid=None):
    img = path.endswith("#img"); path = path.removesuffix("#img")
    h = {"Host": "127.0.0.1:3000", "Accept": "image/avif,image/webp,image/apng,image/*,*/*;q=0.8" if img else "text/html", "X-Canvas-Test-Reset": "1",
         **({"Referer": "http://127.0.0.1:3000/login/canvas"} if "logo" in path else {}),
         "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode({**data, "authenticity_token": urllib.parse.unquote(jar.get("_csrf_token", ""))}).encode()
    try:
        r = O.open(urllib.request.Request(base + path, headers=h, method=method, data=data))
    except urllib.error.HTTPError as e:
        r = e
    sc = r.headers.get_all("Set-Cookie") or []
    for c in sc:
        k, v = c.split(";", 1)[0].split("=", 1); jar[k] = v
    return r.status, r.headers.get("Location"), any(c.startswith("_normandy_session=") for c in sc), r.read().decode("utf-8", "replace")
def norm(b):
    b = b.replace("&#x2f;", "/")
    b = ENV_RE.sub("\nENV = <CHECKED>;\n", b)
    b = re.sub(r'name="authenticity_token" value="[^"]+"', 'name="authenticity_token" value="CSRF"', b)
    b = re.sub(r"\s+", " ", b); b = re.sub(r"> <", "><", b)
    return b.strip()
def env(b):
    m = ENV_RE.search(b)
    return json.loads(m.group(1)) if m else None
def session_keys(base, path):
    path = path.removesuffix("#img")
    """The keys of the session the response writes, decoded by Ruby. Rails'
    layout also stores `browser_key`/`browser_supported` (flash_notices'
    browser check), which no Rust page writes yet: left out."""
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    try:
        r = O.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    c = next((x.split(";", 1)[0].split("=", 1)[1] for x in (r.headers.get_all("Set-Cookie") or []) if x.startswith("_normandy_session=")), None)
    if c is None:
        return None
    out = subprocess.run(["docker", "exec", "-i", RC, "ruby", "/tmp/decode_session.rb"], input=c + "\n", text=True, capture_output=True).stdout
    keys = sorted(set(re.findall(r'"([a-z_]+)" =>', out)) - {"browser_key", "browser_supported"})
    # a session holding only its id exists for the browser check alone
    return None if keys == ["session_id"] and "404" not in path_kind(path) else keys

def path_kind(path):
    return "404" if path.startswith("/login/") else "page"

subprocess.run(["docker", "cp", __file__.rsplit("/", 1)[0] + "/decode_session.rb", f"{RC}:/tmp/decode_session.rb"], check=True)
results = []
for name, path in [("unknown provider", "/login/bad"), ("asset-looking id", "/login/canvas-logo@2x.png"),
                   ("img request, image Accept", "/login/canvas-logo@2x.png#img"),
                   ("course catalog", "/search/all_courses"), ("course catalog, public only", "/search/all_courses?public_only=1")]:
    r, u = req(RAILS, path, {}), req(RUST, path, {})
    results.append((name, r, u, session_keys(RAILS, path), session_keys(RUST, path)))
diffs = 0
for name, r, u, ar, au in results:
    ok = r[:2] == u[:2] and (r[2] == u[2] or (ar is None and au is None)) and norm(r[3]) == norm(u[3]) and list((env(r[3]) or {}).items()) == list((env(u[3]) or {}).items()) and ar == au
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name:28s} rails={r[:3]} rust={u[:3]} next={ar} / {au}")
    if not ok:
        import difflib
        for l in difflib.unified_diff(norm(r[3]).split("><"), norm(u[3]).split("><"), lineterm="", n=0):
            if not l.startswith(("---", "+++", "@@")): print("   ", l[:220])
        re_, ue = env(r[3]) or {}, env(u[3]) or {}
        for k in sorted(set(re_) | set(ue)):
            if re_.get(k) != ue.get(k): print(f"  ENV[{k}]: rails={str(re_.get(k))[:160]} rust={str(ue.get(k))[:160]}")
subprocess.run(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner",
                "a = Account.default; a.settings.delete(:enable_course_catalog); a.save!"], capture_output=True)
print(f"\n{len(results) - diffs}/{len(results)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
