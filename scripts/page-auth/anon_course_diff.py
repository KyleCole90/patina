#!/usr/bin/env python3
"""Gate 1 for anonymous course pages behind a read check
(`render_unauthorized_action`: store_location, 302 /login, no flash):
discussion_topics#show and quizzes#show on a private course, and a public
course, which stays with Rails."""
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

s = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", r'''
require "json"
Account.clear_special_account_cache!(force: true); Account.site_admin
a = Account.default
a.authentication_providers.active.where(auth_type: "canvas").first || a.authentication_providers.create!(auth_type: "canvas")
c = a.courses.create!(name: "Private", workflow_state: "available")
t = c.discussion_topics.create!(title: "T", message: "m")
q = c.quizzes.create!(title: "Q"); q.publish!
dq = c.quizzes.create!(title: "D"); dq.destroy
pc = a.courses.create!(name: "Public", workflow_state: "available", is_public: true)
pt = pc.discussion_topics.create!(title: "PT", message: "m")
u = User.create!(name: "L"); u.register!
p = u.pseudonyms.create!(unique_id: "an_#{SecureRandom.hex(3)}@e.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a)
c.enroll_student(u, enrollment_state: "active")
puts JSON.generate({ c: c.id, t: t.id, q: q.id, dq: dq.id, pc: pc.id, pt: pt.id, login: p.unique_id })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def chain(base, paths):
    jar, out = {}, []
    for path, method, data in paths:
        h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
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
        r.read()
        out.append((path, r.status, r.headers.get("Location")))
    return out

login = [("/login/canvas", "GET", None),
         ("/login/canvas", "POST", {"pseudonym_session[unique_id]": s["login"], "pseudonym_session[password]": "asdfasdf"})]
cases = [
    ("topic on a private course, then login returns", [(f"/courses/{s['c']}/discussion_topics/{s['t']}", "GET", None)] + login),
    ("missing topic on a private course", [(f"/courses/{s['c']}/discussion_topics/999999", "GET", None)]),
    ("quiz on a private course, then login returns", [(f"/courses/{s['c']}/quizzes/{s['q']}", "GET", None)] + login),
    ("missing quiz", [(f"/courses/{s['c']}/quizzes/999999", "GET", None)]),
    ("deleted quiz", [(f"/courses/{s['c']}/quizzes/{s['dq']}", "GET", None)]),
    ("public course topic (Rails)", [(f"/courses/{s['pc']}/discussion_topics/{s['pt']}", "GET", None)]),
    ("missing course", [("/courses/999999/quizzes/1", "GET", None)]),
]
diffs = 0
for name, paths in cases:
    # the whole chain on each server: the login must return to the page
    r, u = chain(RAILS, paths), chain(RUST, paths)
    ok = r == u
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name}")
    for a, b in zip(r, u):
        print(f"     {a[1:]}" if a == b else f"     rails={a[1:]}\n     rust ={b[1:]}")
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
