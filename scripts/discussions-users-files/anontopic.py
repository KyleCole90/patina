#!/usr/bin/env python3
"""Gate 1: discussion_topics#show with nobody logged in (public and private courses).
Compares status, Location, cache headers and which cookies are set; the redirect's
session (return_to) is checked by logging in afterwards and comparing where Rails sends
each side's session. Usage: anontopic.py SLOT"""
import json, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 8
ip = lambda n: subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
setup = json.loads(subprocess.check_output(["docker", "exec", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}", "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}",
  "canvas-lms-web-1", "bash", "-c", "cd /usr/src/app && bin/rails runner rust/scripts/discussions-users-files/anontopic_setup.rb"], stderr=subprocess.DEVNULL, text=True).strip().splitlines()[-1])
subprocess.run(["docker", "restart", f"canvas-test-server-{SLOT}"], stdout=subprocess.DEVNULL)
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
for _ in range(60):
    try: urllib.request.urlopen(RAILS + "/health_check", timeout=5); break
    except Exception: time.sleep(3)
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a): return None
OPENER = urllib.request.build_opener(NoRedirect)
def get(base, path, cookie=None):
    h = {"Host": "www.example.com", "Accept": "text/html"}
    if cookie: h["Cookie"] = cookie
    try: r = OPENER.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    sc = [c.split(";", 1)[0] for c in (r.headers.get_all("Set-Cookie") or [])]
    # pre-existing in the shared login redirect: Rust sets neither the random
    # _csrf_token nor the logging middleware's log_session_id cookie
    names = sorted(c.split("=", 1)[0] for c in sc if not c.startswith(("_csrf_token=", "log_session_id=")))
    return r.status, (r.headers.get("Location") or "").replace(base, ""), r.headers.get("Cache-Control"), names, "; ".join(sc), r.read()
def after_login(cookie):
    # Rails' login POST with this session: lands on session[:return_to]
    st, _, _, _, sc, body = get(RAILS, "/login/canvas", cookie)
    tok = re.search(rb'name="authenticity_token" value="([^"]+)"', body)
    jar = dict(c.split("=", 1) for c in (cookie + "; " + sc).split("; ") if "=" in c)
    data = urllib.parse.urlencode({"authenticity_token": tok.group(1).decode() if tok else "", "pseudonym_session[unique_id]": "anon_t@example.com", "pseudonym_session[password]": "asdfasdf"}).encode()
    h = {"Host": "www.example.com", "Accept": "text/html", "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items()), "Content-Type": "application/x-www-form-urlencoded"}
    try: r = OPENER.open(urllib.request.Request(RAILS + "/login/canvas", data=data, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return r.status, (r.headers.get("Location") or "").replace(RAILS, "")
s = setup
cases = [("public graded topic", f"/courses/{s['pub']}/discussion_topics/{s['graded']}"),
         ("public ungraded topic", f"/courses/{s['pub']}/discussion_topics/{s['plain']}"),
         ("public announcement", f"/courses/{s['pub']}/discussion_topics/{s['ann']}"),
         ("public group topic (fallback)", f"/courses/{s['pub']}/discussion_topics/{s['group']}"),
         ("public deleted topic (fallback)", f"/courses/{s['pub']}/discussion_topics/{s['deleted']}"),
         ("public missing topic (fallback)", f"/courses/{s['pub']}/discussion_topics/999999999"),
         ("private course topic", f"/courses/{s['priv']}/discussion_topics/{s['priv_topic']}"),
         ("with module_item_id", f"/courses/{s['pub']}/discussion_topics/{s['graded']}?module_item_id=1")]
ok = 0
for name, path in cases:
    a, b = get(RAILS, path), get(RUST, path)
    ka, kb = a[:4], b[:4]
    la = after_login(a[4]) if a[0] == 302 and a[4] else None
    lb = after_login(b[4]) if b[0] == 302 and b[4] else None
    same = ka == kb and la == lb and (a[0] == 302 or a[0] == b[0])
    ok += same
    print("SAME" if same else "DIFF", name, ka, la, "" if same else ("| rust", kb, lb))
print(f"{ok}/{len(cases)} identical")
