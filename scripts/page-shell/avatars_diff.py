#!/usr/bin/env python3
"""Gate 1 HTTP parity for root allowed_services +avatars and root_settings[:avatars].

Tests:
1. allowed_services = "+avatars", settings[:avatars] = "enabled", user with no avatar (avatar_is_fallback=true)
   and user with custom avatar_image_url (avatar_is_fallback=false).
2. settings[:avatars] = "enabled_pending" with avatar_state="submitted" (fallback URL) vs "approved" (custom URL).
3. settings[:avatars] = "disabled" (fallback URL).
4. Admin GET /accounts/:id/avatars (served by Rust!) and refused student GET /accounts/:id/avatars (falls back -> redirect/401).
"""
import html, json, re, subprocess, sys, urllib.error, urllib.request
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
root.enable_service(:avatars)
root.settings[:avatars] = "enabled"
root.save!
admin = User.create!(name: "Admin")
admin.pseudonyms.create!(unique_id: "admin@example.com", account: root)
root.account_users.create!(user: admin)
u_pic = User.create!(name: "PicUser")
u_pic.pseudonyms.create!(unique_id: "pic@example.com", account: root)
User.where(id: u_pic.id).update_all(
  avatar_image_url: "https://example.com/pic.png",
  avatar_image_source: "external",
  avatar_state: "submitted"
)
u_app = User.create!(name: "ApprovedUser")
u_app.pseudonyms.create!(unique_id: "approved@example.com", account: root)
User.where(id: u_app.id).update_all(
  avatar_image_url: "https://example.com/approved.png",
  avatar_image_source: "external",
  avatar_state: "approved"
)
User.update_all(features_used: "cc_prefs")
puts JSON.generate(root: root.id, admin_p: admin.pseudonym.id, pic_p: u_pic.pseudonym.id, app_p: u_app.pseudonym.id)
''')

ok = fail = served = total = 0

def check_page(label, path, pseudonym, expect_rust=True):
    global ok, fail, served, total
    total += 1
    fetch(RAILS, path, pseudonym=pseudonym)
    ra = fetch(RAILS, path, pseudonym=pseudonym)
    rb = fetch(RUST, path, pseudonym=pseudonym)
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
            if ea.get("current_user") != eb.get("current_user"):
                errs.append(f"current_user differs:\n  rails={ea.get('current_user')}\n  rust ={eb.get('current_user')}")
        img_a = re.search(r'class="fs-exclude ic-avatar[^"]*"[^>]*>\s*<img src="([^"]*)"', ra[2])
        img_b = re.search(r'class="fs-exclude ic-avatar[^"]*"[^>]*>\s*<img src="([^"]*)"', rb[2])
        sa = html.unescape(img_a.group(1)) if img_a else None
        sb = html.unescape(img_b.group(1)) if img_b else None
        if sa != sb:
            errs.append(f"nav avatar differs rails={sa} rust={sb}")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'})")

check_page("enabled + no avatar -> /accounts/:id/avatars", f"/accounts/{setup['root']}/avatars", setup["admin_p"], True)
check_page("enabled + custom avatar -> /", "/", setup["pic_p"], True)
check_page("refused student -> /accounts/:id/avatars", f"/accounts/{setup['root']}/avatars", setup["pic_p"], False)

rails_runner(r'''
require "json"
root = Account.default; root.settings[:avatars] = "enabled_pending"; root.save!
Rails.cache.clear; LocalCache.reset; MultiCache.reset; puts "true"
''')
check_page("enabled_pending + submitted -> /", "/", setup["pic_p"], True)
check_page("enabled_pending + approved -> /", "/", setup["app_p"], True)

rails_runner(r'''
require "json"
root = Account.default; root.settings[:avatars] = "disabled"; root.save!
Rails.cache.clear; LocalCache.reset; MultiCache.reset; puts "true"
''')
check_page("disabled + custom avatar -> /", "/", setup["app_p"], True)

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
