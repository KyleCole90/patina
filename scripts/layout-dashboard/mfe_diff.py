#!/usr/bin/env python3
"""Gate 1 HTTP parity for / with microfrontend release tag overrides allowed.

Sets overrides through Rails' own endpoint (a real session cookie), then renders
/ on Rails and Rust with that cookie and compares the indicator."""
import http.cookiejar, re, subprocess, sys, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return out.strip().splitlines()[-1]

pid = runner('''Account.site_admin
root = Account.default
u = User.create!(name: "MFE Teacher"); p = u.pseudonyms.create!(unique_id: "mfe#{rand(1_000_000)}@example.com", account: root, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
c = Course.create!(account: root, name: "MFE 101", workflow_state: "available"); c.enroll_teacher(u, enrollment_state: "active")
Setting.set("allow_microfrontend_release_tag_override", "true")
puts p.unique_id''')

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None

def opener():
    return urllib.request.build_opener(NoRedirect)

def send(cookies, url, data=None, reset=False):
    h = {"Host": "www.example.com"}
    if reset:
        h["X-Canvas-Test-Reset"] = "1"
    if cookies:
        h["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    try:
        r = opener().open(urllib.request.Request(url, data=data, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    for c in r.headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1)
        cookies[k] = v
    return r

def session(overrides):
    # a real login, so the session (and the overrides) live in the cookie both servers read
    cookies = {}
    send(cookies, f"{RAILS}/login/canvas", reset=True)
    token = urllib.parse.unquote(cookies["_csrf_token"])
    body = urllib.parse.urlencode({"authenticity_token": token, "pseudonym_session[unique_id]": pid,
                                   "pseudonym_session[password]": "asdfasdf1234"}).encode()
    r = send(cookies, f"{RAILS}/login/canvas", body)
    assert r.status == 302 and "/login" not in (r.headers.get("Location") or ""), ("login failed", r.status)
    if overrides:
        q = "&".join(f"override%5B{a}%5D={u}" for a, u in overrides)
        r = send(cookies, f"{RAILS}/api/v1/microfrontends/release_tag_override?{q}")
        assert r.status == 302, (r.status, r.read()[:200])
    return cookies

def indicator(cookies, base):
    r = send(dict(cookies), base + "/")
    if r.status != 200:
        return None, f"{r.status} -> {r.headers.get('Location')}"
    html = r.read().decode()
    by_rust = rust_served(r.headers)
    m = re.search(r'<div id="microfrontend-override-indicator".*?</script>', html, re.S)
    seg = m.group(0) if m else ""
    return by_rust, re.sub(r">\s*<", "><", re.sub(r"\s+", " ", seg)).strip()

ok = total = 0
for label, ovs in [("one override", [("canvas_career_learner", "https://assets.instructure.com/test")]),
                   ("two overrides", [("canvas_career_learner", "https://assets.instructure.com/t1"),
                                      ("canvas_career_learning_provider", "https://assets.instructure.com/t2?a=1%26b=2")]),
                   ("no overrides", [])]:
    total += 1
    op = session(ovs)
    (_, a), (rust, b) = indicator(op, RAILS), indicator(op, RUST)
    # with overrides active the session holds page state Rust leaves to Rails
    same = a == b and (rust != bool(ovs))
    ok += same
    print(f"{'same' if same else 'DIFF'} {label} ({'rust' if rust else 'fallback'}, indicator {'shown' if b else 'absent'})" + ("" if same else f"\n  rails={a[:300]}\n  rust ={b[:300]}"))
runner('Setting.set("allow_microfrontend_release_tag_override", "false"); puts 1')
print(f"\nSUMMARY: {ok}/{total} same")
sys.exit(0 if ok == total else 1)
