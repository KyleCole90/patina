#!/usr/bin/env python3
"""Gate 1 HTTP parity: POST + X-HTTP-Method-Override: DELETE on files and
folders (Backbone emulateHTTP), and DELETE planner_notes with a JSON body.
Each case runs on fresh rows in both servers.
"""
import json, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 3
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"

def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()

RAILS, RUST = f"http://{ip(RAILS_C)}:3000", f"http://{ip(RUST_C)}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

setup = runner(r'''
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
a = Account.default
c = a.courses.create!(name: "MO Course", workflow_state: "available")
t = User.create!(name: "mo_teacher"); t.pseudonyms.create!(unique_id: "mot@example.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "mo_student"); s.pseudonyms.create!(unique_id: "mos@example.com", account: a)
c.enroll_student(s, enrollment_state: "active")
root = Folder.root_folders(c).first
ids = { folders: [], files: [], notes: [] }
4.times do |i|
  ids[:folders] << c.folders.create!(name: "f#{i}", parent_folder: root).id
  ids[:files] << c.attachments.create!(uploaded_data: StringIO.new("hi #{i}"), filename: "a#{i}.txt", folder: root).id
  ids[:notes] << t.planner_notes.create!(todo_date: Time.now, title: "n#{i}").id
end
tt = t.access_tokens.create!(purpose: "gate1", developer_key: DeveloperKey.default).full_token
st = s.access_tokens.create!(purpose: "gate1", developer_key: DeveloperKey.default).full_token
puts JSON.generate(ids.merge(tt: tt, st: st))
''')

def call(base, method, path, token, body, ctype, override=None):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": f"Bearer {token}", "Accept": "application/json", "Content-Type": ctype}
    if override:
        h["X-HTTP-Method-Override"] = override
    req = urllib.request.Request(base + path, data=body.encode(), headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    raw = r.read().decode()
    try:
        return r.status, json.loads(raw)
    except ValueError:
        return r.status, raw

def norm(v):
    if isinstance(v, dict):
        # each server deletes its own row, so row-specific fields differ
        return {k: norm(x) for k, x in v.items()
                if k not in ("updated_at", "modified_at", "created_at", "uuid", "position") and not k.endswith("url")}
    if isinstance(v, list):
        return [norm(x) for x in v]
    return v

F = "application/x-www-form-urlencoded"
cases = [  # (name, method, path template, id kind, index pair (rails, rust), token, body, ctype, override)
    ("folder_post_override_delete", "POST", "/api/v1/folders/{}", "folders", (0, 1), "tt", "force=true", F, "DELETE"),
    ("file_post_override_delete", "POST", "/api/v1/files/{}", "files", (0, 1), "tt", "force=true", F, "DELETE"),
    ("file_post_override_student", "POST", "/api/v1/files/{}", "files", (2, 2), "st", "force=true", F, "DELETE"),
    ("note_delete_json_body", "DELETE", "/api/v1/planner_notes/{}", "notes", (0, 1), "tt", "{}", "application/json", None),
    ("note_delete_json_student", "DELETE", "/api/v1/planner_notes/{}", "notes", (2, 2), "st", "{}", "application/json", None),
]
diffs = 0
for name, m, p, kind, (ri, ui), tok, body, ct, ov in cases:
    r = call(RAILS, m, p.format(setup[kind][ri]), setup[tok], body, ct, ov)
    u = call(RUST, m, p.format(setup[kind][ui]), setup[tok], body, ct, ov)
    rn, un = norm(r[1]), norm(u[1])
    if isinstance(rn, dict) and isinstance(un, dict):
        rn.pop("id", None); un.pop("id", None)
        for k in ("display_name", "filename", "name", "title", "full_name"):
            rn.pop(k, None); un.pop(k, None)
    ok = r[0] == u[0] and rn == un
    print(f"{'OK  ' if ok else 'DIFF'} {name:30s} rails={r[0]} rust={u[0]}")
    if not ok:
        diffs += 1
        print("  rails:", str(rn)[:300]); print("  rust: ", str(un)[:300])
print(f"\n{len(cases) - diffs}/{len(cases)} identical, {diffs} differ")
sys.exit(1 if diffs else 0)
