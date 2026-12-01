#!/usr/bin/env python3
"""Gate 1 HTTP parity for custom help links YAML (account_help_links + /help_links).

Tests three Account.default.settings states against Rails and Rust on slot 3:
1. settings = nil (fresh account): GET /accounts/:id/settings (ENV.CUSTOM_HELP_LINKS +
   DEFAULT_HELP_LINKS), GET /help_links (admin, student, unenrolled, anonymous),
   and refused user (student GET /accounts/:id/settings).
2. settings with custom_help_links saved via Account#help_links_builder.process_links_before_save
   (HashWithIndifferentAccess) + new_custom_help_links: true.
3. settings with custom_help_links: [] + new_custom_help_links: true.
"""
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

def fetch(base, path, pseudonym=None, accept="application/json"):
    headers = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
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
Account.where(id: root.id).update_all(settings: nil)
admin = User.create!(name: "Admin")
admin.pseudonyms.create!(unique_id: "admin@example.com", account: root)
root.account_users.create!(user: admin)
student = User.create!(name: "Student")
student.pseudonyms.create!(unique_id: "student@example.com", account: root)
course = Course.create!(account: root, name: "C1", workflow_state: "available")
course.enroll_student(student, enrollment_state: "active")
unenrolled = User.create!(name: "Unenrolled")
unenrolled.pseudonyms.create!(unique_id: "unenrolled@example.com", account: root)
User.update_all(features_used: "cc_prefs")
puts JSON.generate(root: root.id, admin_p: admin.pseudonym.id, student_p: student.pseudonym.id, unenrolled_p: unenrolled.pseudonym.id)
''')

ok = fail = served = total = 0

def check_json(label, path, pseudonym=None, expect_rust=True):
    global ok, fail, served, total
    total += 1
    ra = fetch(RAILS, path, pseudonym=pseudonym, accept="application/json")
    rb = fetch(RUST, path, pseudonym=pseudonym, accept="application/json")
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected served by Rust, got fallback")
    try:
        ja, jb = json.loads(ra[2]), json.loads(rb[2])
        if ja != jb:
            errs.append(f"json differs:\n  rails={json.dumps(ja)[:300]}\n  rust ={json.dumps(jb)[:300]}")
    except Exception:
        if ra[2] != rb[2]:
            errs.append(f"body differs: rails={ra[2][:120]!r} rust={rb[2][:120]!r}")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'})")

def check_settings_env(label, pseudonym, expect_rust=True):
    global ok, fail, served, total
    total += 1
    path = f"/accounts/{setup['root']}/settings"
    fetch(RAILS, path, pseudonym=pseudonym, accept="text/html,application/xhtml+xml")
    ra = fetch(RAILS, path, pseudonym=pseudonym, accept="text/html,application/xhtml+xml")
    rb = fetch(RUST, path, pseudonym=pseudonym, accept="text/html,application/xhtml+xml")
    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected served by Rust, got fallback")
    if ra[0] == 200 and rb[0] == 200:
        ma, mb = ENV_RE.search(ra[2]), ENV_RE.search(rb[2])
        ea, eb = json.loads(ma.group(1)), json.loads(mb.group(1))
        for k in ("CUSTOM_HELP_LINKS", "DEFAULT_HELP_LINKS", "help_link_name", "help_link_icon"):
            if ea.get(k) != eb.get(k):
                errs.append(f"ENV.{k} differs:\n  rails={json.dumps(ea.get(k))[:250]}\n  rust ={json.dumps(eb.get(k))[:250]}")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'})")

# Phase 1: settings = nil
check_settings_env("nil settings: admin /accounts/:id/settings", setup["admin_p"], expect_rust=True)
check_settings_env("nil settings: student refused /accounts/:id/settings", setup["student_p"], expect_rust=False)
check_json("nil settings: admin /help_links", "/help_links", setup["admin_p"])
check_json("nil settings: student /help_links", "/help_links", setup["student_p"])
check_json("nil settings: anonymous /help_links", "/help_links", None)

# Phase 2: custom_help_links saved via process_links_before_save (HashWithIndifferentAccess)
rails_runner(r'''
require "json"
root = Account.default
Setting.set("show_feedback_link", "true")
root.settings[:custom_help_links] = root.help_links_builder.process_links_before_save([
  {"text"=>"FEATURED LINK", "subtext"=>"FEATURED subtext", "url"=>"https://featuredurl.example.com", "available_to"=>["user","student","teacher","admin","observer","unenrolled"], "type"=>"custom", "id"=>"", "is_featured"=>"true", "is_new"=>"false", "feature_headline"=>""}.with_indifferent_access,
  {"text"=>"Admin Only", "subtext"=>"Admins", "url"=>"https://admin.example.com", "available_to"=>["admin"], "type"=>"custom", "id"=>"", "is_featured"=>"false", "is_new"=>"true", "feature_headline"=>""}.with_indifferent_access,
  {"text"=>"Unenrolled Only", "subtext"=>"Join", "url"=>"https://join.example.com", "available_to"=>["unenrolled"], "type"=>"custom", "id"=>"", "is_featured"=>"false", "is_new"=>"false", "feature_headline"=>""}.with_indifferent_access,
  {"text"=>"Search the Canvas Guides", "subtext"=>"Find answers to common questions.", "url"=>"https://community.instructure.com/en/all-guides", "available_to"=>["user","student","teacher","admin","observer","unenrolled"], "type"=>"default", "id"=>"search_the_canvas_guides", "is_featured"=>"false", "is_new"=>"false", "feature_headline"=>"Little lost? Try here first!"}.with_indifferent_access,
  {"text"=>"Ask Your Instructor a Question", "subtext"=>"Questions are submitted to your instructor.", "url"=>"#teacher_feedback", "available_to"=>["student"], "type"=>"default", "id"=>"instructor_question", "is_featured"=>"false", "is_new"=>"false", "feature_headline"=>""}.with_indifferent_access,
])
root.settings[:new_custom_help_links] = true
root.save!
puts JSON.generate(ok: true)
''')

check_settings_env("custom links: admin /accounts/:id/settings", setup["admin_p"], expect_rust=True)
check_settings_env("custom links: student refused /accounts/:id/settings", setup["student_p"], expect_rust=False)
check_json("custom links: admin /help_links", "/help_links", setup["admin_p"])
check_json("custom links: student /help_links", "/help_links", setup["student_p"])
check_json("custom links: unenrolled /help_links", "/help_links", setup["unenrolled_p"])
check_json("custom links: anonymous /help_links", "/help_links", None)

# Phase 3: empty custom_help_links with new_custom_help_links: true
rails_runner(r'''
require "json"
root = Account.default
root.settings[:custom_help_links] = []
root.settings[:new_custom_help_links] = true
root.save!
puts JSON.generate(ok: true)
''')

check_settings_env("empty custom links: admin /accounts/:id/settings", setup["admin_p"], expect_rust=True)
check_json("empty custom links: admin /help_links", "/help_links", setup["admin_p"])

print(f"{ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
