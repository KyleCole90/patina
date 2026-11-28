#!/usr/bin/env python3
"""Gate 1 for flash across redirects: Canvas's `redirect_to` runs
`flash.keep`, so a redirect keeps the flash the request loaded. Each chain
runs on Rails and on Rust with its own cookie jar; statuses, locations and
the final page's ENV.notices must match."""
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

s = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", r'''
require "json"
a = Account.default
c = a.courses.create!(name: "Flash", workflow_state: "available")
u = User.create!(name: "S"); p = u.pseudonyms.create!(unique_id: "fk_#{SecureRandom.hex(3)}@e.com", account: a)
c.enroll_student(u, enrollment_state: "active")
pg = c.wiki_pages.create!(title: "delete_deux"); pg.workflow_state = "deleted"; pg.save!
c2 = a.courses.create!(name: "Flash Pages", workflow_state: "available"); c2.enroll_student(u, enrollment_state: "active")
c2.wiki_pages.create!(title: "Front", body: "hi").tap { |w| w.set_as_front_page! }
puts JSON.generate({ c: c.id, c2: c2.id, p: p.id })
'''], text=True, stderr=subprocess.DEVNULL).strip().splitlines()[-1])

def run_chain(base, chain, pid):
    jar, out = {}, []
    for path in chain:
        h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Pseudonym": str(pid) if pid else "",
             "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
        if not pid:
            h.pop("X-Canvas-Test-Pseudonym")
        try:
            r = O.open(urllib.request.Request(base + path, headers=h))
        except urllib.error.HTTPError as e:
            r = e
        for c in r.headers.get_all("Set-Cookie") or []:
            k, v = c.split(";", 1)[0].split("=", 1); jar[k] = v
        b = r.read().decode("utf-8", "replace")
        m = re.search(r'"notices":(\[[^\]]*\])', b)
        out.append((path, r.status, r.headers.get("Location"), m.group(1) if m else None))
    return out

c, c2, p = s["c"], s["c2"], s["p"]
chains = [
    ("deleted page -> disabled tab -> home", [f"/courses/{c}/pages/delete_deux", f"/courses/{c}/pages", f"/courses/{c}"], p),
    ("missing page -> disabled tab -> home", [f"/courses/{c}/pages/non-existant", f"/courses/{c}/pages", f"/courses/{c}"], p),
    ("missing page -> pages index", [f"/courses/{c2}/pages/nope", f"/courses/{c2}/pages"], p),
    ("deleted page -> login redirect kept", [f"/courses/{c}/pages/delete_deux", "/grades", "/login"], None),
]
diffs = 0
for name, chain, pid in chains:
    r, u = run_chain(RAILS, chain, pid), run_chain(RUST, chain, pid)
    ok = r == u
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {name}")
    for a, b in zip(r, u):
        print(f"     rails={a[1:]}\n     rust ={b[1:]}" if a != b else f"     {a}")
print(f"\n{len(chains) - diffs}/{len(chains)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
