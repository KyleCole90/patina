#!/usr/bin/env python3
"""Gate 1 HTTP parity for LTI tool placements (module_index_menu, module_group_menu, migration_selection)."""
import json, re, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 3
RAILS_C = f"canvas-test-server-{SLOT}"
RUST_C = f"canvas-rust-test-server-{SLOT}"

def container_ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name],
        text=True,
    ).strip()

RAILS = f"http://{container_ip(RAILS_C)}:3000"
RUST = f"http://{container_ip(RUST_C)}:3000"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, path, pseudonym=None):
    headers = {"Host": "127.0.0.1:3000", "Accept": "text/html,application/xhtml+xml", "X-Canvas-Test-Reset": "1"}
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    return r.status, hdrs, r.read().decode("utf-8", errors="replace")

def rails_runner(code):
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", code],
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

setup = rails_runner(r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
root = Account.default
course = Course.create!(account: root, name: "LTI Course", workflow_state: "available")
course.context_modules.create!(name: "Mod 1")
t = User.create!(name: "Teacher")
t.pseudonyms.create!(unique_id: "t@example.com", account: root)
course.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Student")
s.pseudonyms.create!(unique_id: "s@example.com", account: root)
course.enroll_student(s, enrollment_state: "active")
outsider = User.create!(name: "Outsider")
outsider.pseudonyms.create!(unique_id: "o@example.com", account: root)
tool = root.context_external_tools.new(name: "ModTool", domain: "example.com", consumer_key: "k", shared_secret: "s")
tool.module_index_menu = { url: "http://example.com/idx", text: "Import Stuff" }
tool.module_group_menu = { url: "http://example.com/grp", text: "Import Here" }
tool.save!
mig_tool = course.context_external_tools.new(name: "MigTool", domain: "mig.example.com", consumer_key: "k", shared_secret: "s")
mig_tool.migration_selection = { url: "http://mig.example.com/mig", text: "Migrate From Tool" }
mig_tool.save!
User.update_all(features_used: "cc_prefs")
puts JSON.generate(course: course.id, tp: t.pseudonym.id, sp: s.pseudonym.id, op: outsider.pseudonym.id)
''')

ok = fail = served = total = 0

def check(label, path, pseudonym, expect_rust):
    global ok, fail, served, total
    total += 1
    fetch(RAILS, path, pseudonym)
    ra = fetch(RAILS, path, pseudonym)
    rb = fetch(RUST, path, pseudonym)
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected rust, got fallback")
    if not expect_rust and by_rust:
        errs.append("expected fallback, got rust")
    if ra[0] == 200 and by_rust:
        ma, mb = ENV_RE.search(ra[2]), ENV_RE.search(rb[2])
        if not ma or not mb:
            errs.append("missing ENV")
        else:
            ea, eb = json.loads(ma.group(1)), json.loads(mb.group(1))
            for k in sorted(set(ea) | set(eb)):
                if ea.get(k) != eb.get(k):
                    errs.append(f"ENV.{k} differs")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs[:6]))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'})")

cid = setup["course"]
check("teacher /courses/:id/modules with module menu tools", f"/courses/{cid}/modules", setup["tp"], True)
check("student /courses/:id/modules with module menu tools", f"/courses/{cid}/modules", setup["sp"], True)
check("teacher /courses/:id with module+migration tools", f"/courses/{cid}", setup["tp"], True)
check("refused outsider /courses/:id/modules", f"/courses/{cid}/modules", setup["op"], False)
check("teacher /courses/:id/content_migrations with migration_selection", f"/courses/{cid}/content_migrations", setup["tp"], True)

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
