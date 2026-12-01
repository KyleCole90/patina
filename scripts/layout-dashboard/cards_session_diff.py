#!/usr/bin/env python3
"""Gate 1 parity for GET /api/v1/dashboard/dashboard_cards from a session that holds
page state (microfrontend overrides): the JSON doesn't depend on it."""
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


import json
ok = total = 0
for label, ov in [("plain session", []), ("session with overrides", [("canvas_career_learner", "https://assets.instructure.com/test")])]:
    total += 1
    cookies = session(ov)
    a = send(dict(cookies), f"{RAILS}/api/v1/dashboard/dashboard_cards")
    ba = a.read().decode()
    b = send(dict(cookies), f"{RUST}/api/v1/dashboard/dashboard_cards")
    bb = b.read().decode()
    rust = rust_served(b.headers)
    same = a.status == b.status and json.loads(ba) == json.loads(bb) and rust
    ok += same
    print(("same " if same else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {b.status}, {len(json.loads(bb))} cards)" + ("" if same else f"\n  rails={ba[:600]}\n  rust ={bb[:600]}"))
print(f"{ok}/{total} same")
