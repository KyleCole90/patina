#!/usr/bin/env python3
"""Gate 1 HTTP parity for page views (`enable_page_views = "db"`).

Checks:
1. XHR GETs to chrome & dashboard API endpoints return identical JSON and write 0 page_views rows.
2. Non-XHR GETs to /api/v1/users/self/history and /api/v1/users/:id/history return identical JSON
   AND each writes 1 matching page_views row (interaction_seconds=5.0, user_request=true,
   http_method=get, account_id, user_id, filtered URL).
3. HTML GET / renders #global_nav_history_link, #page_view_id, ENV.page_view_update_url
   (HS256 PageViewJwt decodable by Rails CanvasSecurity::PageViewJwt.decode), and inserts 1 row.
4. Refused users (other student GET /api/v1/users/:id/history -> 401/403; anonymous -> 401 and 0 rows).
5. Unsupported enable_page_views="pv4" falls back cleanly to Rails.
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

def fetch(base, path, pseudonym=None, accept="application/json", xhr=False):
    headers = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    if xhr:
        headers["X-Requested-With"] = "XMLHttpRequest"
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
Setting.set("enable_page_views", "db")
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
root = Account.default
u1 = User.create!(name: "Alice")
u1.pseudonyms.create!(unique_id: "alice@example.com", account: root)
u2 = User.create!(name: "Bob")
u2.pseudonyms.create!(unique_id: "bob@example.com", account: root)
course = Course.create!(account: root, name: "History Course", workflow_state: "available")
course.enroll_student(u1, enrollment_state: "active")
aua = AssetUserAccess.create!(
  user: u1, context: course, asset_code: "course_#{course.id}",
  asset_group_code: "courses", asset_category: "courses",
  display_name: course.name, last_access: Time.now.utc, membership_type: "StudentEnrollment"
)
PageView.create!(
  request_id: "seed-pv-1", user: u1, account: root, context: course,
  url: "http://127.0.0.1:3000/courses/#{course.id}",
  asset_user_access: aua, interaction_seconds: 12, user_request: true, http_method: "get"
)
User.update_all(features_used: "cc_prefs")
puts JSON.generate(root: root.id, course: course.id, u1: u1.id, p1: u1.pseudonym.id, u2: u2.id, p2: u2.pseudonym.id)
''')

def psql(sql):
    return subprocess.check_output(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-tAc", sql],
        text=True,
    ).strip()

def pv_count():
    return int(psql("SELECT COUNT(*) FROM public.page_views"))

def clear_non_seed_pvs():
    psql("DELETE FROM public.page_views WHERE request_id <> 'seed-pv-1'")

def last_pv():
    raw = psql(
        "SELECT COALESCE(row_to_json(t)::text, 'null') FROM ("
        "SELECT user_id, account_id, url, http_method, user_request, interaction_seconds::float8 AS interaction_seconds "
        "FROM public.page_views WHERE request_id <> 'seed-pv-1' ORDER BY created_at DESC LIMIT 1) t"
    )
    return json.loads(raw) if raw else None

ok = fail = served = total = 0

def check_api(label, path, pseudonym=None, xhr=False, expect_rust=True, expect_pv_delta=0, accept="application/json"):
    global ok, fail, served, total
    total += 1
    clear_non_seed_pvs()
    before_ra = pv_count()
    ra = fetch(RAILS, path, pseudonym=pseudonym, accept=accept, xhr=xhr)
    delta_ra = pv_count() - before_ra
    pv_ra = last_pv()

    clear_non_seed_pvs()
    before_rb = pv_count()
    rb = fetch(RUST, path, pseudonym=pseudonym, accept=accept, xhr=xhr)
    delta_rb = pv_count() - before_rb
    pv_rb = last_pv()

    by_rust = rust_served(rb[1])
    served += int(by_rust)
    errs = []
    if ra[0] != rb[0]:
        errs.append(f"status rails={ra[0]} rust={rb[0]}")
    if expect_rust and not by_rust:
        errs.append("expected rust, got fallback")
    if not expect_rust and by_rust:
        errs.append("expected fallback, got rust")
    if delta_ra != delta_rb or delta_rb != expect_pv_delta:
        errs.append(f"pv_delta rails={delta_ra} rust={delta_rb} expected={expect_pv_delta}")
    if delta_rb > 0 and pv_ra != pv_rb:
        errs.append(f"pv row differs rails={pv_ra} rust={pv_rb}")
    if accept == "application/json":
        try:
            ja, jb = json.loads(ra[2]), json.loads(rb[2])
            if isinstance(ja, dict) and isinstance(jb, dict) and "error_report_id" in ja and "error_report_id" in jb:
                ja = {k: v for k, v in ja.items() if k != "error_report_id"}
                jb = {k: v for k, v in jb.items() if k != "error_report_id"}
            if ja != jb:
                errs.append(f"json differs rails={json.dumps(ja)[:200]} rust={json.dumps(jb)[:200]}")
        except Exception:
            if ra[2] != rb[2]:
                errs.append(f"body differs")
    if errs:
        fail += 1
        print(f"DIFF {label} ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
    else:
        ok += 1
        print(f"same {label} ({'rust' if by_rust else 'fallback'}, pv+={delta_rb})")

# 1. XHR GETs: 0 page_views written
check_api("xhr release_notes/unread_count", "/api/v1/release_notes/unread_count", setup["p1"], xhr=True, expect_pv_delta=0)
check_api("xhr content_shares/unread_count", "/api/v1/users/self/content_shares/unread_count", setup["p1"], xhr=True, expect_pv_delta=0)
check_api("xhr conversations/unread_count", "/api/v1/conversations/unread_count", setup["p1"], xhr=True, expect_pv_delta=0)
check_api("xhr dashboard_cards", "/api/v1/dashboard/dashboard_cards", setup["p1"], xhr=True, expect_pv_delta=0)
check_api("xhr activity_stream/summary", f"/api/v1/courses/{setup['course']}/activity_stream/summary", setup["p1"], xhr=True, expect_pv_delta=0)
check_api("xhr dashboard-sidebar", "/dashboard-sidebar", setup["p1"], xhr=True, expect_pv_delta=0, accept="text/html")

# 2. Non-XHR GETs: 1 page_view written, matching Rails row + URL filtering
check_api("non-xhr users/self/history", "/api/v1/users/self/history", setup["p1"], xhr=False, expect_pv_delta=1)
check_api("non-xhr users/:id/history", f"/api/v1/users/{setup['u1']}/history", setup["p1"], xhr=False, expect_pv_delta=1)
check_api("non-xhr filtered password param", "/api/v1/users/self/history?password=secret", setup["p1"], xhr=False, expect_pv_delta=1)

# 3. Refused & anonymous users
check_api("refused other user history (401)", f"/api/v1/users/{setup['u1']}/history", setup["p2"], xhr=False, expect_pv_delta=1)
check_api("anonymous history (401, 0 pvs)", "/api/v1/users/self/history", None, xhr=False, expect_pv_delta=0)

# 4. HTML GET / with enable_page_views=db
total += 1
clear_non_seed_pvs()
fetch(RAILS, "/", pseudonym=setup["p1"], accept="text/html,application/xhtml+xml")
clear_non_seed_pvs()
ra = fetch(RAILS, "/", pseudonym=setup["p1"], accept="text/html,application/xhtml+xml")
delta_ra = pv_count() - 1
clear_non_seed_pvs()
rb = fetch(RUST, "/", pseudonym=setup["p1"], accept="text/html,application/xhtml+xml")
delta_rb = pv_count() - 1
by_rust = rust_served(rb[1])
served += int(by_rust)
errs = []
if ra[0] != rb[0]:
    errs.append(f"status rails={ra[0]} rust={rb[0]}")
if not by_rust:
    errs.append("expected rust on GET /")
if delta_ra != 1 or delta_rb != 1:
    errs.append(f"pv_delta rails={delta_ra} rust={delta_rb}")
if 'id="global_nav_history_link"' not in rb[2]:
    errs.append("missing #global_nav_history_link")
m_pvid = re.search(r'<div id="page_view_id">([^<]+)</div>', rb[2])
if not m_pvid:
    errs.append("missing #page_view_id")
ma, mb = ENV_RE.search(ra[2]), ENV_RE.search(rb[2])
if not ma or not mb:
    errs.append("missing ENV")
else:
    ea, eb = json.loads(ma.group(1)), json.loads(mb.group(1))
    upd = eb.get("page_view_update_url", "")
    if not upd.startswith("/page_views/") or "page_view_token=" not in upd:
        errs.append(f"bad page_view_update_url={upd!r}")
    else:
        tok = upd.split("page_view_token=", 1)[1]
        decoded = rails_runner(f"require 'json'; puts JSON.generate(CanvasSecurity::PageViewJwt.decode({tok!r}))")
        if not decoded or decoded.get("request_id") != (m_pvid.group(1) if m_pvid else None):
            errs.append(f"JWT decode mismatch: {decoded}")
if errs:
    fail += 1
    print(f"DIFF html GET / ({'rust' if by_rust else 'fallback'}): " + "; ".join(errs))
else:
    ok += 1
    print(f"same html GET / ({'rust' if by_rust else 'fallback'}, pv+={delta_rb}, JWT verified)")

# 5. Unsupported enable_page_views=pv4 falls back
rails_runner("require 'json'; Setting.set('enable_page_views', 'pv4'); Setting.reset_cache!; puts 'true'")
check_api("pv4 fallback", "/api/v1/users/self/history", setup["p1"], xhr=False, expect_rust=False, expect_pv_delta=0)

print(f"\nSUMMARY: {ok}/{total} same, {fail} differ, {served}/{total} served by Rust")
sys.exit(1 if fail else 0)
