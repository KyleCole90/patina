#!/usr/bin/env python3
"""Gate 1: load_user become_user_id on collaborations#show and unread_count.json, same DB for
both servers. Usage: collab_masq.py SLOT. Minting the session follows
page-auth/masquerade_diff.py (Rails' POST /users/:id/masquerade)."""
import json, re, subprocess, sys, urllib.error, urllib.request
SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 8
ip = lambda n: subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a): return None
OPENER = urllib.request.build_opener(NoRedirect)
setup = json.loads(subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", r'''
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
PluginSetting.create!(name: "google_drive", settings: {})
admin = User.create!(name: "Admin")
admin_p = admin.pseudonyms.create!(unique_id: "cm_admin@example.com", account: a)
a.account_users.create!(user: admin)
c = a.courses.create!(name: "Collab Course", workflow_state: "available")
t = User.create!(name: "Teacher")
tp = t.pseudonyms.create!(unique_id: "cm_t@example.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
# the spec stubs Google Drive to save one; insert the row without its callbacks
now = Time.now.utc
col = Collaboration.find(Collaboration.insert!({ type: "GoogleDocsCollaboration", collaboration_type: "Google Docs", context_type: "Course", context_id: c.id,
  context_code: "course_#{c.id}", user_id: t.id, title: "Created By Teacher", workflow_state: "active", url: "https://docs.google.com/x",
  root_account_id: a.id, created_at: now, updated_at: now }, returning: :id).first["id"])
puts JSON.generate({ cid: c.id, col: col.id, tid: t.id, aid: admin.id, admin_p: admin_p.id, tp: tp.id })
'''], stderr=subprocess.DEVNULL, text=True).strip().splitlines()[-1])
subprocess.run(["docker", "restart", f"canvas-test-server-{SLOT}"], stdout=subprocess.DEVNULL)
RAILS = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000"
import time
for _ in range(60):
    try: urllib.request.urlopen(RAILS + "/health_check", timeout=5); break
    except Exception: time.sleep(3)
def fetch(base, method, path, pid, cookie=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Pseudonym": str(pid)}
    if cookie: h["Cookie"] = cookie
    try: r = OPENER.open(urllib.request.Request(base + path, headers=h, method=method))
    except urllib.error.HTTPError as e: r = e
    sc = [c.split(";", 1)[0] for c in (r.headers.get_all("Set-Cookie") or []) if c.startswith("_normandy_session=")]
    return r.status, r.headers.get("Location"), (sc[0] if sc else None), r.read().decode("utf-8", "replace")

cid, col, tid, aid = setup["cid"], setup["col"], setup["tid"], setup["aid"]
def landing(cookie, target):
    # where Rails' act-as POST sends the session back: masquerade_return_to
    st, loc, _, _ = fetch(RAILS, "POST", f"/users/{target}/masquerade", setup["admin_p"], cookie)
    return st, loc
cases = [
    ("admin becomes teacher", setup["admin_p"], f"/courses/{cid}/collaborations/{col}?become_user_id={tid}", tid),
    ("teacher can't become admin", setup["tp"], f"/courses/{cid}/collaborations/{col}?become_user_id={aid}", None),
    ("no such user", setup["admin_p"], f"/courses/{cid}/collaborations/{col}?become_user_id=999999999", None),
    ("extra param (fallback)", setup["admin_p"], f"/courses/{cid}/collaborations/{col}?x=1&become_user_id={tid}", tid),
]
ok = 0
for name, pid, path, target in cases:
    r = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        st, loc, sc, body = fetch(base, "GET", path, pid)
        land = landing(sc, target) if (target and st == 302 and sc and "/masquerade" in (loc or "")) else None
        r[side] = (st, (loc or "").replace(base, "").replace("http://127.0.0.1:3000", ""), land and (land[0], (land[1] or "").replace("http://127.0.0.1:3000", "")))
    same = r["rails"] == r["rust"]; ok += same
    print("SAME" if same else "DIFF", name, r["rails"], "" if same else r["rust"])
def uc(base, pid):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    try: x = OPENER.open(urllib.request.Request(base + "/api/v1/conversations/unread_count.json", headers=h))
    except urllib.error.HTTPError as e: x = e
    return x.status, x.headers.get("Content-Type"), x.read().decode()
for name, pid in (("unread_count.json teacher", setup["tp"]), ("unread_count.json logged out", 0)):
    a, b = uc(RAILS, pid), uc(RUST, pid)
    same = a == b; ok += same
    print("SAME" if same else "DIFF", name, a, "" if same else b)
print(f"{ok}/{len(cases) + 2} identical")
