#!/usr/bin/env python3
"""Wave 16 i18n-tail2 gate 1: fresh DB per case, compares Rails vs Rust
(status, location, cookies, normalized body, DB rows). Rails runs twice
to flag non-determinism.
Usage: diff.py <slot> [--rails-only|--base|--offline] [case-prefix ...]
"""
import difflib, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

args = sys.argv[1:]
SLOT = int(args.pop(0)) if args and args[0].isdigit() else 5
RAILS_ONLY = "--rails-only" in args
VS_BASE = "--base" in args
ONLY = [a for a in args if not a.startswith("--")]
RAILS_C, RUST_C = f"canvas-test-server-{SLOT}", f"canvas-rust-test-server-{SLOT}"
OUT = "/scratch/wave16-leftovers/i18n-tail2/out"
os.makedirs(OUT, exist_ok=True)

def ip(name):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name],
        text=True,
    ).strip()

BASE = {"rails": f"http://{ip(RUST_C + 'b' if VS_BASE else RAILS_C)}:3000"}
if not RAILS_ONLY:
    BASE["rust"] = f"http://{ip(RUST_C)}:3000"

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

RESET = r'''
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
%w[accounts users course_paces notifications eportfolios eportfolio_categories eportfolio_entries appointment_groups collaborations groups].each { |tbl| conn.execute("SELECT setval('public.#{tbl}_id_seq', 800000, false)") }
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
'''

def runner(code):
    subprocess.run(
        ["docker", "exec", "-i", RAILS_C, "sh", "-c", "cat > /tmp/w16_tail2_setup.rb"],
        input=RESET + code, text=True, check=True,
    )
    out = subprocess.check_output(
        ["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", "/tmp/w16_tail2_setup.rb"],
        stderr=subprocess.DEVNULL, text=True,
    )
    return json.loads(out.strip().splitlines()[-1])

def psql(sql):
    if not sql:
        return ""
    return subprocess.check_output(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", f"canvas_test_{SLOT}", "-AtXc", sql],
        text=True,
    )

def send(side, method, path, headers, body):
    h = {
        "Host": "127.0.0.1:3000",
        "X-Canvas-Test-Reset": "1",
        "User-Agent": "Mozilla/5.0 w16-tail2",
        "Accept": "text/html,application/xhtml+xml,*/*;q=0.8",
    }
    h.update(headers)
    req = urllib.request.Request(BASE[side] + path, data=body.encode() if body is not None else None, headers=h, method=method)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hd = {k.lower(): v for k, v in r.headers.items()}
    hd["set-cookie"] = [c for h_val in (r.headers.get_all("Set-Cookie") or []) for c in h_val.split("\n") if c]
    return r.status, hd, r.read().decode("utf-8", "replace")

def cookie_shape(c):
    name, _, rest = c.partition("=")
    attrs = [a.strip().lower() for a in rest.split(";")[1:]]
    attrs = ["expires=X" if a.startswith("expires=") else a for a in attrs]
    attrs = [a for a in attrs if a != "samesite=lax"]
    return name + "; " + "; ".join(sorted(attrs))

def norm_body(b):
    try:
        b = json.dumps(json.loads(b), sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    except ValueError:
        pass
    def _sort_env(m):
        try:
            return m.group(1) + json.dumps(json.loads(m.group(2)), sort_keys=True, separators=(",", ":"), ensure_ascii=False) + m.group(3)
        except ValueError:
            return m.group(0)
    b = re.sub(r"(ENV = )(\{.*?\})(;\s*\n)", _sort_env, b)
    b = re.sub(r'"(current_user_uuid|DOMAIN_ROOT_ACCOUNT_UUID|current_user_usage_metrics_id|user_cache_key|discussion_cache_key|JWT|jwt|session_id|request_id|anonymous_id|lti_id|uuid|conversation_cache_key|ASSIGNMENT_SECURE_PARAMS|rootAccountUuid)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'(name="authenticity_token" value=|csrf_token" content=|"AUTHENTICITY_TOKEN":)"[^"]*"', r'\1"X"', b)
    b = re.sub(r'nonce="[^"]*"', 'nonce="X"', b)
    b = re.sub(r"(course|user|enrollment|group_membership|group)_[A-Za-z0-9]{40}", r"\1_UUID", b)
    b = re.sub(r'"(secure_params|lti_context_id|lti_id|uuid|anonymous_id)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)", "T", b)
    b = re.sub(r'(data-secure-id=")[0-9a-f]+(")', r"\1X\2", b)
    b = re.sub(r"(notifications\+)[0-9a-f]+-", r"\1X-", b)
    # Mask DB IDs (3+ digits) without touching 4-digit years (2020..2029)
    b = re.sub(r"(?<!\d)(?!202\d(?:\D|$))\d{3,}", "N", b)
    b = re.sub(r"(/api/v1/users/self/tokens/)[A-Za-z0-9]+", r"\1X", b)
    b = re.sub(r"(token=)[A-Za-z0-9._-]{20,}", r"\1X", b)
    b = re.sub(r"(verifier=)[A-Za-z0-9]{20,}", r"\1X", b)
    if b.lstrip().startswith("<!DOCTYPE"):
        b = re.sub(r"(<style[^>]*>)(.*?)(</style>)", lambda m: m.group(1) + re.sub(r"\s*([{};:])\s*", r"\1", re.sub(r"\s+", " ", m.group(2))).strip() + m.group(3), b, flags=re.S)
        b = re.sub(r"<[^>]*>", lambda m: re.sub(r'class="([^"]*)"', lambda cm: 'class="' + " ".join(cm.group(1).split()) + '"', re.sub(r"\s+(/?>)$", r"\1", re.sub(r"\s+", " ", m.group(0)))), b)
        b = re.sub(r">([^<]*)<", lambda m: ">" + re.sub(r"\s+", " ", m.group(1)) + "<", b)
        b = re.sub(r"\s*(<[^>]*>)\s*", r"\n\1\n", b)
        b = "\n".join(re.sub(r"\s+", " ", l).strip() for l in b.splitlines() if l.strip())
    return b

CASES = {}
def case(name, setup, reqs, sql=""):
    CASES[name] = (setup, reqs, sql)

def pseud(key="tp"):
    return lambda s: {"X-Canvas-Test-Pseudonym": str(s[key])}

# --- Group 2a: Section dates in locales (and RTL) ---
SEC_DATES = r'''
a = Account.default
a.update!(default_locale: %s)
c = a.courses.create!(name: "Course D", workflow_state: "available")
t = User.create!(name: "Teach"); tp = t.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s1 = c.course_sections.create!(name: "Both", start_at: Time.utc(Time.now.utc.year, 5, 3, 9, 5, 0), end_at: Time.utc(Time.now.utc.year + 1, 11, 20, 15, 0, 0), restrict_enrollments_to_section_dates: true)
s2 = c.course_sections.create!(name: "StartOnly", start_at: Time.utc(Time.now.utc.year, 1, 15, 0, 0, 0))
s3 = c.course_sections.create!(name: "EndOnly", end_at: Time.utc(2024, 8, 9, 12, 30, 0))
puts JSON.generate({cid: c.id, s1: s1.id, s2: s2.id, s3: s3.id, tp: tp.id})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar", "he", "ja", "ko"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"section_dates_{loc}", SEC_DATES % l, [
        lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['s1']}", pseud()(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['s2']}", pseud()(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['s3']}", pseud()(s), None),
    ])

# --- Group 2b: Profile settings access tokens in locales (and RTL) ---
PROF_TOKENS = r'''
a = Account.default
a.update!(default_locale: %s)
u = User.create!(name: "Pat Tok")
tp = u.pseudonyms.create!(unique_id: "pat@x.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a)
u.communication_channels.create!(path: "pat@x.com", path_type: "email").confirm!
u.register!
dk = DeveloperKey.default
dk2 = DeveloperKey.create!(name: "Custom App", account: a)
dk3 = DeveloperKey.create!(name: nil, account: a)
u.access_tokens.create!(developer_key: dk2, purpose: "Active", permanent_expires_at: Time.utc(Time.now.utc.year + 1, 7, 4, 15, 0, 0), last_used_at: Time.utc(Time.now.utc.year, 3, 12, 9, 5, 0))
t2 = u.access_tokens.create!(developer_key: dk3, purpose: "NoExpiry", permanent_expires_at: nil, last_used_at: nil)
t2.update_columns(purpose: nil)
u.access_tokens.create!(developer_key: dk, purpose: "Expired", permanent_expires_at: Time.utc(2020, 1, 2, 0, 0, 0), last_used_at: Time.utc(2020, 1, 1, 13, 30, 0))
puts JSON.generate({tp: tp.id, uid: u.id})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar", "he"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"profile_tokens_{loc}", PROF_TOKENS % l, [
        lambda s: ("GET", "/profile/settings", pseud()(s), None),
    ])

# --- Group 2c: RTL on /login/canvas and high_contrast/dyslexic ---
RTL_LOGIN = r'''
a = Account.default
a.update!(default_locale: %s)
puts JSON.generate({aid: a.id})
'''
for loc in ["ar", "he"]:
    case(f"rtl_login_{loc}", RTL_LOGIN % f'"{loc}"', [
        lambda s: ("GET", "/login/canvas", {}, None),
    ])

RTL_HC = r'''
a = Account.default
u = User.create!(name: "Rtl Hc", locale: "ar")
u.enable_feature!(:high_contrast)
u.enable_feature!(:use_dyslexic_font)
tp = u.pseudonyms.create!(unique_id: "rtl@x.com", account: a)
u.communication_channels.create!(path: "rtl@x.com", path_type: "email").confirm!
u.register!
puts JSON.generate({tp: tp.id})
'''
case("rtl_hc_dyslexic", RTL_HC, [
    lambda s: ("GET", "/profile/settings", pseud()(s), None),
])

# --- Group 3a: Fresh course home page ("course files" folder) ---
FRESH_HOME = r'''
a = Account.default
c = a.courses.create!(name: "Fresh Course", workflow_state: "available")
t = User.create!(name: "Teach"); tp = t.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
puts JSON.generate({cid: c.id, tp: tp.id})
'''
case("course_home_fresh", FRESH_HOME, [
    lambda s: ("GET", f"/courses/{s['cid']}", pseud()(s), None),
], "SELECT context_type, name, full_name, workflow_state FROM folders ORDER BY id")

# --- Group 3b: Profile / User API & pages pronouns ---
PRON_API = r'''
a = Account.default
a.settings[:can_add_pronouns] = %s
a.save!
ad = User.create!(name: "Ad Pron", locale: %s)
adp = ad.pseudonyms.create!(unique_id: "adp@x.com", account: a)
ad.communication_channels.create!(path: "adp@x.com", path_type: "email").confirm!
ad.register!
a.account_users.create!(user: ad)
ad.update_columns(pronouns: "she_her")
u = User.create!(name: "Pron Target", locale: %s)
tp = u.pseudonyms.create!(unique_id: "p@x.com", account: a)
u.communication_channels.create!(path: "p@x.com", path_type: "email").confirm!
u.register!
u.update_columns(pronouns: "he_him")
loc = %s || "en"
pron_they = I18n.with_locale(loc) { Pronouns.default_pronouns.last }
puts JSON.generate({adp: adp.id, adid: ad.id, tp: tp.id, uid: u.id, pron_they: pron_they})
'''
for can_add in ["true", "false"]:
    for loc in ["en", "es", "en-GB", "ca", "de", "ar"]:
        l = "nil" if loc == "en" else f'"{loc}"'
        case(f"profile_pronouns_{can_add}_{loc}", PRON_API % (can_add, l, l, l), [
            lambda s: ("GET", "/api/v1/users/self/profile", {**pseud("tp")(s), "Accept": "application/json"}, None),
            lambda s: ("GET", f"/api/v1/users/{s['uid']}/profile", {**pseud("tp")(s), "Accept": "application/json"}, None),
            lambda s: ("GET", "/api/v1/users/self", {**pseud("tp")(s), "Accept": "application/json"}, None),
            lambda s: ("GET", f"/api/v1/users/{s['uid']}", {**pseud("adp")(s), "Accept": "application/json"}, None),
            lambda s: ("GET", "/profile/settings", pseud("tp")(s), None),
            lambda s: ("GET", f"/users/{s['uid']}/masquerade", pseud("adp")(s), None),
            lambda s: ("PUT", "/api/v1/users/self", {**pseud("tp")(s), "Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json"}, urllib.parse.urlencode({"user[pronouns]": s["pron_they"]})),
            lambda s: ("PUT", "/profile", {**pseud("adp")(s), "Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}, urllib.parse.urlencode({"user[pronouns]": s["pron_they"]})),
        ], "SELECT name, pronouns, locale FROM users ORDER BY id")

AVATAR_PRON = r'''
a = Account.default
a.settings[:can_add_pronouns] = %s
a.save!
ad = User.create!(name: "Ad Min", locale: %s)
adp = ad.pseudonyms.create!(unique_id: "ad@x.com", account: a)
a.account_users.create!(user: ad)
u = User.create!(name: "Pron Target")
u.pseudonyms.create!(unique_id: "pt@x.com", account: a)
u.update_columns(pronouns: "he_him", avatar_state: "submitted")
puts JSON.generate({tp: adp.id, uid: u.id})
'''
for can_add in ["true", "false"]:
    for loc in ["en", "es", "de", "ar"]:
        l = "nil" if loc == "en" else f'"{loc}"'
        case(f"avatar_pronouns_{can_add}_{loc}", AVATAR_PRON % (can_add, l), [
            lambda s: ("PUT", f"/images/users/{s['uid']}", {**pseud()(s), "Content-Type": "application/x-www-form-urlencoded", "Accept": "application/json"}, "avatar%5Bstate%5D=approved"),
        ])

# --- Group 4a: 18 page handlers across locales (incl. RTL ar) ---
B4A_SETUP = r'''
a = Account.default
a.update!(default_locale: %s)
a.settings[:enable_course_catalog] = true
a.settings[:open_registration] = true
a.save!
sa = Account.site_admin
sa.enable_feature!(:a11y_checker_account_statistics)
sa.enable_feature!(:a11y_checker_ga2_features)
a.enable_feature!(:a11y_checker)
a.allow_feature!(:epub_export)
a.allow_self_enrollment!
Notification.create!(name: "Grading Notification", category: "Grading")
ad = User.create!(name: "Ad Min")
adp = ad.pseudonyms.create!(unique_id: "ad@x.com", account: a)
ad.communication_channels.create!(path: "ad@x.com", path_type: "email").confirm!
ad.register!
a.account_users.create!(user: ad)
c = a.courses.create!(name: "Course FourA", workflow_state: "available", is_public: true, indexed: true, open_enrollment: true, self_enrollment: true, self_enrollment_code: "ABC123", enable_course_paces: true, start_at: Time.utc(2026, 5, 3, 9, 5, 0), conclude_at: Time.utc(2027, 11, 20, 15, 0, 0))
c.enroll_teacher(ad, enrollment_state: "active")
c.course_paces.create!(workflow_state: "active", root_account: a)
t = c.discussion_topics.create!(title: "Disc A", message: "hi", user: ad)
gc = c.group_categories.create!(name: "GC")
g = c.groups.create!(name: "Grp A", group_category: gc)
g.add_user(ad)
gt = g.discussion_topics.create!(title: "GDisc A", message: "ghi", user: ad)
puts JSON.generate({aid: a.id, cid: c.id, tid: t.id, gid: g.id, gtid: gt.id, adp: adp.id})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"b4a_pages_{loc}", B4A_SETUP % l, [
        lambda s: ("GET", "/", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/assignments", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/quizzes", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/discussion_topics/new", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/discussion_topics/{s['tid']}/edit", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/discussion_topics/new", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/discussion_topics/{s['gtid']}", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/discussion_topics/{s['gtid']}/edit", pseud("adp")(s), None),
        lambda s: ("GET", "/conversations", pseud("adp")(s), None),
        lambda s: ("GET", "/search/all_courses", pseud("adp")(s), None),
        lambda s: ("GET", "/search/all_courses?search=nomatch", pseud("adp")(s), None),
        lambda s: ("GET", "/profile/communication", pseud("adp")(s), None),
        lambda s: ("GET", "/account_notifications", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/apps", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/grading_standards", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/grading_standards", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/grading_settings", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/accessibility", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/course_pacing", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/content_migrations", pseud("adp")(s), None),
        lambda s: ("GET", "/epub_exports", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/external_tools/1/finished?lti_msg=done", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/external_tools/1/finished?lti_errormsg=boom", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/ai_experiences", pseud("adp")(s), None),
        lambda s: ("GET", "/no_such_route_w16_404", pseud("adp")(s), None),
        lambda s: ("GET", "/rubrics", pseud("adp")(s), None),
    ])

# --- Group 4b: Error/unauth + Pages + Files + Courses + Context + Small ERBs ---
B4B_SETUP = r'''
a = Account.default
a.update!(default_locale: %s)
a.allow_self_enrollment!
sa = Account.site_admin
sa.enable_feature!(:a11y_checker_account_statistics)
sa.enable_feature!(:a11y_checker_ga2_features)
a.enable_feature!(:a11y_checker)
PluginSetting.find_or_create_by!(name: "canvadocs") { |p| p.settings = {}; p.disabled = true }
ad = User.create!(name: "Ad FourB")
adp = ad.pseudonyms.create!(unique_id: "ad4b@x.com", account: a)
ad.communication_channels.create!(path: "ad4b@x.com", path_type: "email").confirm!
ad.register!
a.account_users.create!(user: ad)
sa.account_users.create!(user: ad)
st = User.create!(name: "Stu FourB")
stp = st.pseudonyms.create!(unique_id: "st4b@x.com", account: a)
st.communication_channels.create!(path: "st4b@x.com", path_type: "email").confirm!
st.register!
st2 = User.create!(name: "Stu Files")
stp2 = st2.pseudonyms.create!(unique_id: "st24b@x.com", account: a)
st2.communication_channels.create!(path: "st24b@x.com", path_type: "email").confirm!
st2.register!
c = a.courses.create!(name: "Course FourB", workflow_state: "available", is_public: false, self_enrollment: true, self_enrollment_code: "ENROLL4B")
c.enroll_teacher(ad, enrollment_state: "active")
c.enroll_student(st2, enrollment_state: "active")
c2 = a.courses.create!(name: "Course Unpub", workflow_state: "claimed")
c2.enroll_student(st, enrollment_state: "active")
c3 = a.courses.create!(name: "Course Priv", workflow_state: "available", is_public: true)
wp = c.wiki_pages.create!(title: "Sample Page", body: "<p>hello</p>", workflow_state: "active")
c.wiki.update!(front_page_url: wp.url)
gc = c.group_categories.create!(name: "GC4B")
g = c.groups.create!(name: "Grp FourB", group_category: gc)
g.add_user(ad)
gwp = g.wiki_pages.create!(title: "Group Page", body: "<p>ghello</p>", workflow_state: "active")
cf = Folder.root_folders(c).first || c.folders.create!(name: "course files")
catt = c.attachments.create!(display_name: "notes.zip", filename: "notes.zip", content_type: "application/zip", folder: cf, size: 1234, file_state: "available")
catt.update_columns(workflow_state: "processed")
uf = Folder.root_folders(ad).first || ad.folders.create!(name: "my files")
uatt = ad.attachments.create!(display_name: "mine.zip", filename: "mine.zip", content_type: "application/zip", folder: uf, size: 512, file_state: "available")
uatt.update_columns(workflow_state: "processed")
asg = c.assignments.create!(title: "EP Asg", submission_types: "online_url", workflow_state: "published")
sub = asg.submit_homework(ad, submission_type: "online_url", url: "https://example.com/work")
ep = ad.eportfolios.create!(name: "My Port", workflow_state: "active")
ep_cat = ep.eportfolio_categories.create!(name: "Cat 1")
ep_entry = ep.eportfolio_entries.create!(name: "Entry 1", eportfolio_category: ep_cat, content: "[]")
ep.update_columns(updated_at: Time.utc(Time.now.utc.year, 5, 3, 9, 5, 0))
puts JSON.generate({
  aid: a.id, cid: c.id, cid2: c2.id, cid3: c3.id, gid: g.id,
  adp: adp.id, adid: ad.id, stp: stp.id, stp2: stp2.id,
  purl: wp.url, gpurl: gwp.url,
  cfid: catt.id, ufid: uatt.id,
  epid: ep.id, entryid: ep_entry.id, subid: sub.id,
})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"b4b_pages_{loc}", B4B_SETUP % l, [
        lambda s: ("GET", "/some/image", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/pages", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/wiki", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/pages/{s['purl']}", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/pages/{s['purl']}/edit", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/pages/{s['purl']}/revisions", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/pages", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/pages/{s['gpurl']}", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/pages/{s['gpurl']}/revisions", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/files", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/files", pseud("adp")(s), None),
        lambda s: ("GET", "/files", pseud("stp2")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/files/{s['cfid']}", pseud("adp")(s), None),
        lambda s: ("GET", f"/users/{s['adid']}/files/{s['ufid']}", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/users", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/link_validator", pseud("adp")(s), None),
        lambda s: ("GET", "/enroll/ENROLL4B", pseud("stp")(s), None),
        lambda s: ("GET", "/enroll/ENROLL4B", {}, None),
        lambda s: ("GET", f"/accounts/{s['aid']}/developer_keys", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/accessibility", pseud("adp")(s), None),
        lambda s: ("GET", "/graphiql", pseud("adp")(s), None),
        lambda s: ("GET", "/plugins/canvadocs", pseud("adp")(s), None),
        lambda s: ("GET", "/jobs_v1", pseud("adp")(s), None),
        lambda s: ("GET", "/feeds/calendars/user_badcodew16.ics", {}, None),
        lambda s: ("GET", f"/courses/{s['cid']}/content_exports", pseud("adp")(s), None),
        lambda s: ("GET", "/dashboard/eportfolios", pseud("adp")(s), None),
        lambda s: ("GET", "/dashboard/eportfolios", pseud("stp")(s), None),
        lambda s: ("GET", f"/eportfolios/{s['epid']}/entries/{s['entryid']}/submissions/{s['subid']}", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid2']}/pages", pseud("stp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid3']}/pages", pseud("stp")(s), None),
    ])

# --- Group 4c: Accounts, Gradebook, Outcomes/Rubrics, Calendar, Users, Discussions, Groups ---
B4C_SETUP = r'''
a = Account.default
a.update!(default_locale: %s)
a.settings[:open_registration] = true
a.save!
a.enable_feature!(:enhanced_rubrics)
a.enable_feature!(:discussion_insights)
a.disable_feature!(:login_registration_ui_identity)
ap = a.authentication_providers.find_by(auth_type: "canvas") || a.authentication_providers.create!(auth_type: "canvas", workflow_state: "active")
ap.update_columns(jit_provisioning: true, auth_filter: "all")
sa = Account.site_admin
ad = User.create!(name: "Ad FourC")
adp = ad.pseudonyms.create!(unique_id: "ad4c@x.com", account: a)
ad.communication_channels.create!(path: "ad4c@x.com", path_type: "email").confirm!
ad.register!
a.account_users.create!(user: ad)
sad = User.create!(name: "Site Ad")
sadp = sad.pseudonyms.create!(unique_id: "sad4c@x.com", account: a)
sad.communication_channels.create!(path: "sad4c@x.com", path_type: "email").confirm!
sad.register!
sa.account_users.create!(user: sad)
tc = User.create!(name: "Teach FourC")
tcp = tc.pseudonyms.create!(unique_id: "tc4c@x.com", account: a)
tc.communication_channels.create!(path: "tc4c@x.com", path_type: "email").confirm!
tc.register!
st = User.create!(name: "Stu FourC")
stp = st.pseudonyms.create!(unique_id: "st4c@x.com", account: a)
st.communication_channels.create!(path: "st4c@x.com", path_type: "email").confirm!
st.register!
st.update_columns(avatar_state: "submitted")
ts = Time.utc(Time.now.utc.year, 5, 3, 9, 5, 0)
c = a.courses.create!(name: "Course FourC", workflow_state: "available")
c.update_columns(created_at: ts, updated_at: ts)
c.enroll_teacher(tc, enrollment_state: "active")
c.enroll_student(st, enrollment_state: "active")
asg = c.assignments.create!(title: "Asg FourC", points_possible: 10, submission_types: "online_upload", workflow_state: "published")
c2 = a.courses.create!(name: "Course GBUp", workflow_state: "available")
c2.assignment_groups.create!(name: "AG2")
c2.update_columns(created_at: ts + 60, updated_at: ts + 60)
c2.enroll_teacher(tc, enrollment_state: "active")
c2.enroll_student(st, enrollment_state: "active")
c3 = a.courses.create!(name: "Course Appt", workflow_state: "available")
c3.update_columns(created_at: ts + 120, updated_at: ts + 120)
prog = Progress.create!(context: c2, tag: "gradebook_upload", workflow_state: "completed", completion: 100)
GradebookUpload.create!(course: c2, user: tc, progress: prog, gradebook: "{}")
t = c.discussion_topics.create!(title: "Disc FourC", message: "hello", user: tc)
t.update_columns(created_at: ts, updated_at: ts, posted_at: ts)
gc = c.group_categories.create!(name: "GC4C")
g = c.groups.create!(name: "Grp FourC", group_category: gc)
g.add_user(tc)
g.update_columns(created_at: ts, updated_at: ts)
gt = g.discussion_topics.create!(title: "GDisc FourC", message: "ghello", user: tc)
gt.update_columns(created_at: ts, updated_at: ts, posted_at: ts)
gc2 = c2.group_categories.create!(name: "GC4C2")
g2 = c2.groups.create!(name: "Grp Empty", group_category: gc2)
g2.add_user(st)
g2.wiki_pages.create!(title: "Grp Page", body: "<p>hi</p>", workflow_state: "active")
g2.update_columns(created_at: ts, updated_at: ts)
ag = AppointmentGroup.create!(title: "Office Hours", contexts: [c3], workflow_state: "active")
msg = Message.create!(user: sad, to: "sad4c@x.com", from: "canvas@example.com", subject: "Hello Msg", body: "Body text", path_type: "email", workflow_state: "sent")
mts = Time.now.utc.beginning_of_day
msg.update_columns(created_at: mts, updated_at: mts, sent_at: mts)
puts JSON.generate({
  aid: a.id, cid: c.id, cid2: c2.id, asgid: asg.id, gid: g.id, g2id: g2.id,
  tid: t.id, gtid: gt.id, agid: ag.id,
  adp: adp.id, adid: ad.id, sadp: sadp.id, sadid: sad.id, tcp: tcp.id, tcid: tc.id, stp: stp.id, stid: st.id,
})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"b4c_pages_{loc}", B4C_SETUP % l, [
        lambda s: ("GET", f"/accounts/{s['aid']}/brand_configs", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/admin_tools", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/users", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/sub_accounts", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/avatars", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/statistics", pseud("adp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/sis_import", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/gradebook", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/gradebook/history", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/gradebook_uploads/new", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid2']}/gradebook_upload", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/gradebook/submissions_upload/{s['asgid']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/outcomes", pseud("tcp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/outcomes", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/rubrics", pseud("tcp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/rubrics", pseud("adp")(s), None),
        lambda s: ("GET", "/calendar", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/calendar_events/new", pseud("tcp")(s), None),
        lambda s: ("GET", f"/users/{s['tcid']}/calendar_events/new", pseud("tcp")(s), None),
        lambda s: ("GET", f"/appointment_groups/{s['agid']}/edit", pseud("adp")(s), None),
        lambda s: ("GET", "/profile/content_shares", pseud("tcp")(s), None),
        lambda s: ("GET", f"/users/{s['stid']}/admin_merge", pseud("adp")(s), None),
        lambda s: ("GET", "/grades", pseud("tcp")(s), None),
        lambda s: ("GET", f"/users/{s['sadid']}/messages", pseud("sadp")(s), None),
        lambda s: ("GET", "/register_from_website", {}, None),
        lambda s: ("GET", f"/users/{s['tcid']}/teacher_activity/course/{s['cid']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/announcements", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/announcements", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/discussion_topics", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/discussion_topics", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/discussion_topics/{s['tid']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/discussion_topics/{s['tid']}/insights", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/discussion_topics/{s['gtid']}/insights", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/groups", pseud("tcp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/groups", pseud("adp")(s), None),
        lambda s: ("GET", "/groups", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['g2id']}", pseud("stp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/users", pseud("tcp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/calendar_settings", pseud("adp")(s), None),
    ])

# --- Group 4d: Rate limiting, Release notes, Jobs v2, Undelete, User exports, Blank sub, Info 404, Terms, Course stats/copy/services, Modules ---
B4D_SETUP = r'''
a = Account.default
a.update!(default_locale: %s)
a.default_enrollment_term
ts = Time.utc(Time.now.utc.year, 5, 3, 9, 5, 0)
a.enrollment_terms.create!(name: "Fall Term", start_at: ts, end_at: Time.utc(Time.now.utc.year + 1, 11, 20, 15, 0, 0))
sa = Account.site_admin
ad = User.create!(name: "Ad FourD")
adp = ad.pseudonyms.create!(unique_id: "ad4d@x.com", account: a)
ad.communication_channels.create!(path: "ad4d@x.com", path_type: "email").confirm!
ad.register!
a.account_users.create!(user: ad)
sad = User.create!(name: "Site Ad FourD")
sadp = sad.pseudonyms.create!(unique_id: "sad4d@x.com", account: a)
sad.communication_channels.create!(path: "sad4d@x.com", path_type: "email").confirm!
sad.register!
sa.account_users.create!(user: sad)
tc = User.create!(name: "Teach FourD")
tcp = tc.pseudonyms.create!(unique_id: "tc4d@x.com", account: a)
tc.communication_channels.create!(path: "tc4d@x.com", path_type: "email").confirm!
tc.register!
st = User.create!(name: "Stu FourD")
stp = st.pseudonyms.create!(unique_id: "st4d@x.com", account: a)
st.communication_channels.create!(path: "st4d@x.com", path_type: "email").confirm!
st.register!
c = a.courses.create!(name: "Course FourD", course_code: "C4D", workflow_state: "available", start_at: ts, conclude_at: Time.utc(Time.now.utc.year + 1, 11, 20, 15, 0, 0))
c.enroll_teacher(tc, enrollment_state: "active")
c.enroll_student(st, enrollment_state: "active")
del_asg = c.assignments.create!(title: "Deleted Asg", workflow_state: "deleted")
del_asg.update_columns(created_at: ts, updated_at: ts)
gc = c.group_categories.create!(name: "GC4D")
g = c.groups.create!(name: "Grp FourD", group_category: gc)
g.add_user(tc)
del_gt = g.discussion_topics.create!(title: "Del GDisc", message: "bye", user: tc, workflow_state: "deleted")
del_gt.update_columns(created_at: ts, updated_at: ts)
m = c.context_modules.create!(name: "Mod One", workflow_state: "active")
ext1 = m.add_item(type: "external_url", title: "Docs Link", url: "https://example.com/docs", new_tab: false)
ext2 = m.add_item(type: "external_url", title: "Tab Link", url: "https://example.com/tab", new_tab: true)
puts JSON.generate({
  aid: a.id, said: sa.id, cid: c.id, gid: g.id,
  ext1: ext1.id, ext2: ext2.id,
  adp: adp.id, sadp: sadp.id, tcp: tcp.id, stp: stp.id,
})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"b4d_pages_{loc}", B4D_SETUP % l, [
        lambda s: ("GET", f"/accounts/{s['aid']}/rate_limiting", pseud("sadp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/rate_limiting", pseud("stp")(s), None),
        lambda s: ("GET", f"/accounts/{s['said']}/release_notes", pseud("sadp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/release_notes", pseud("sadp")(s), None),
        lambda s: ("GET", "/jobs_v2", pseud("sadp")(s), None),
        lambda s: ("GET", "/job_stats", pseud("sadp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/undelete", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/undelete", pseud("tcp")(s), None),
        lambda s: ("GET", "/dashboard/data_exports", pseud("stp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/gradebook/blank_submission", pseud("tcp")(s), None),
        lambda s: ("GET", "/test_error?code=404", pseud("tcp")(s), None),
        lambda s: ("GET", "/test_error?code=404&message=hi", pseud("tcp")(s), None),
        lambda s: ("GET", f"/accounts/{s['aid']}/terms", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/statistics", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/copy", pseud("adp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/user_services", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/modules/progressions", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/modules/items/{s['ext1']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/modules/items/{s['ext2']}", pseud("tcp")(s), None),
    ])

B4E_SETUP = r'''
loc = %s
a = Account.default; a.update!(default_locale: loc)
mk = lambda do |name, email|
  u = User.create!(name: name, locale: loc)
  p = u.pseudonyms.create!(unique_id: email, account: a)
  u.communication_channels.create!(path: email, path_type: "email").confirm!
  u.register!
  [u, p]
end
ad, adp = mk.call("Ad4E", "ad4e@example.com")
a.account_users.create!(user: ad)
tc, tcp = mk.call("T4E", "tc4e@example.com")
st, stp = mk.call("S4E", "st4e@example.com")
st2, _ = mk.call("S4E2", "st4e2@example.com")
out, outp = mk.call("Out4E", "out4e@example.com")
c = a.courses.create!(name: "C4E", course_code: "C4E", workflow_state: "available")
c.enroll_teacher(tc, enrollment_state: "active")
c.enroll_student(st, enrollment_state: "active")
pe = c.enroll_student(st2, enrollment_state: "active"); pe.conclude
c2 = a.courses.create!(name: "C4E2", course_code: "C4E2", workflow_state: "created")
c2.enroll_student(st, enrollment_state: "active")
g = c.groups.create!(name: "G4E")
g.add_user(st)
PluginSetting.create!(name: "etherpad", settings: {})
PluginSetting.create!(name: "big_blue_button", settings: { "recording_enabled" => true })
col = c.collaborations.create!(title: "Col4E", description: "Desc4E", collaboration_type: "EtherPad", user: tc)
col.update_column(:created_at, Time.utc(2026, 5, 1, 10, 0, 0))
att = Attachment.create!(context: c, filename: "clip.mp4", display_name: "clip.mp4", content_type: "video/mp4", uploaded_data: StringIO.new("vid"))
ep = st.eportfolios.create!(name: "EP4E", public: false)
ep.ensure_defaults
ep.eportfolio_entries.first.update!(allow_comments: true, show_comments: true)
ep_pub = st.eportfolios.create!(name: "EP4EPub", public: true)
ep_pub.ensure_defaults
puts JSON.generate({
  aid: a.id, cid: c.id, gid: g.id, att: att.id, ep: ep.id, ep_pub: ep_pub.id,
  adp: adp.id, tcp: tcp.id, stp: stp.id, outp: outp.id,
})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"b4e_pages_{loc}", B4E_SETUP % l, [
        lambda s: ("GET", "/profile/observees", pseud("stp")(s), None),
        lambda s: ("GET", "/login/oauth2/auth?code=abc", pseud("stp")(s), None),
        lambda s: ("GET", "/logout", pseud("stp")(s), None),
        lambda s: ("GET", "/login/no_such_provider", pseud("stp")(s), None),
        lambda s: ("GET", f"/media_attachments/{s['att']}/immersive_view", pseud("stp")(s), None),
        lambda s: ("GET", f"/media_attachments/{s['att']}/immersive_view", pseud("outp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/collaborations", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/conferences", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/collaborations", pseud("stp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/conferences", pseud("stp")(s), None),
        lambda s: ("GET", f"/eportfolios/{s['ep']}", pseud("stp")(s), None),
        lambda s: ("GET", f"/eportfolios/{s['ep_pub']}", pseud("stp")(s), None),
        lambda s: ("GET", f"/eportfolios/{s['ep']}?view=preview", pseud("stp")(s), None),
        lambda s: ("GET", "/courses", pseud("stp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/confirm_action?event=delete", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/confirm_action?event=delete", pseud("adp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/confirm_action?event=conclude", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/users/prior", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/user_services", pseud("tcp")(s), None),
    ])

B4F_SETUP = r'''
loc = %s
a = Account.default
a.enable_feature!(:modules_page_rewrite)
ad = User.create!(name: "Admin4F", short_name: "Admin4F", locale: loc)
adp = ad.pseudonyms.create!(unique_id: "ad4f@example.com", account: a)
a.account_users.create!(user: ad)
tc = User.create!(name: "Teach4F", short_name: "Teach4F", locale: loc)
tcp = tc.pseudonyms.create!(unique_id: "tc4f@example.com", account: a)
st = User.create!(name: "Stud4F", short_name: "Stud4F", locale: loc)
stp = st.pseudonyms.create!(unique_id: "st4f@example.com", account: a)
out = User.create!(name: "Out4F", short_name: "Out4F", locale: loc)
outp = out.pseudonyms.create!(unique_id: "out4f@example.com", account: a)
c_feed = a.courses.create!(name: "Feed4F", course_code: "FD4F", default_view: "feed")
c_feed.offer!
c_feed.enroll_teacher(tc).accept!
c_feed.enroll_student(st).accept!
g = c_feed.groups.create!(name: "Grp4F", account: a)
g.add_user(st)
AssetUserAccess.create!(
  user: st, context: c_feed, root_account: a,
  asset_code: "home:course_#{c_feed.id}", asset_group_code: "home",
  asset_category: "home", display_name: "Feed4F", view_score: 3.0,
  last_access: Time.utc(2026, 5, 1, 14, 30, 0),
)
c_wiki = a.courses.create!(name: "Wiki4F", course_code: "WK4F")
c_wiki.offer!
c_wiki.enroll_teacher(tc).accept!
wp = c_wiki.wiki_pages.create!(title: "Front4F", body: "<p>Hello</p>")
c_wiki.wiki.update!(has_no_front_page: false, front_page_url: wp.url)
c_wiki.update_column(:default_view, "wiki")
c_asg = a.courses.create!(name: "Asg4F", course_code: "AS4F", default_view: "assignments")
c_asg.offer!
c_asg.enroll_teacher(tc).accept!
c_mod = a.courses.create!(name: "Mod4F", course_code: "MD4F", default_view: "modules")
c_mod.offer!
c_mod.enroll_teacher(tc).accept!
k5_acct = Account.create!(name: "K5Acct4F", parent_account: a, root_account: a)
k5_acct.settings[:enable_as_k5_account] = { value: true, locked: false }
k5_acct.save!
c_k5 = k5_acct.courses.create!(name: "Home4F", course_code: "HR4F", homeroom_course: true)
c_k5.offer!
c_k5.enroll_teacher(tc).accept!
puts JSON.generate({
  aid: a.id, cid_feed: c_feed.id, cid_wiki: c_wiki.id, cid_asg: c_asg.id,
  cid_mod: c_mod.id, cid_k5: c_k5.id, gid: g.id, st: st.id, out: out.id,
  adp: adp.id, tcp: tcp.id, stp: stp.id, outp: outp.id,
})
'''
for loc in ["en", "es", "en-GB", "ca", "de", "ar"]:
    l = "nil" if loc == "en" else f'"{loc}"'
    case(f"b4f_pages_{loc}", B4F_SETUP % l, [
        lambda s: ("GET", f"/courses/{s['cid_feed']}/users/{s['st']}/usage", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_feed']}/users/{s['st']}/usage", pseud("stp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/users/{s['st']}/usage", pseud("stp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_feed']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_feed']}", pseud("stp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_feed']}?for_reload=1", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_feed']}", pseud("outp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_wiki']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_asg']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_mod']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/courses/{s['cid_k5']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/users/{s['st']}", pseud("stp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/users/{s['st']}", pseud("tcp")(s), None),
        lambda s: ("GET", f"/groups/{s['gid']}/users/{s['out']}", pseud("tcp")(s), None),
    ])

def run(name):
    setup, reqs, sql = CASES[name]
    results = {}
    sides = ["rails", "rails2"] + ([] if RAILS_ONLY else ["rust"])
    for side in sides:
        s = runner(setup)
        out = []
        for i, r in enumerate(reqs):
            m, p, h, b = r(s)[:4]
            st, hd, body = send(side.rstrip("2"), m, p, h, b)
            with open(f"{OUT}/{name}.{side}.{i}", "w") as fh:
                fh.write(body)
            loc = re.sub(r"\b\d{5,}\b", "N", hd.get("location") or "")
            skip = ("_csrf_token", "log_session_id", "_normandy_session")
            cookies = sorted(cookie_shape(c) for c in hd["set-cookie"] if not c.startswith(skip))
            nb = norm_body(body)
            with open(f"{OUT}/{name}.{side}.{i}.norm", "w") as fh:
                fh.write(nb)
            out.append((m, re.sub(r"\b\d{3,}\b", "N", p), st, hd.get("content-type"), loc, cookies, nb))
        results[side] = (out, re.sub(r"\b\d{5,}\b", "N", psql(sql)))
    same_rails = results["rails"] == results["rails2"]
    if RAILS_ONLY:
        print(f"RAILS {name} ({len(results['rails'][0])} reqs){'' if same_rails else ' [rails differs from itself]'}")
        if not same_rails:
            for i, (a, b) in enumerate(zip(results["rails"][0], results["rails2"][0])):
                if a[6] != b[6]:
                    d = list(difflib.unified_diff(a[6].splitlines(), b[6].splitlines(), "r1", "r2", lineterm="", n=0))
                    print(f"  self-diff body {i}: {len(d)} lines")
                    for l in d[:10]:
                        print("    " + l[:200])
        return True, len(results["rails"][0])
    ok = results["rails"] == results["rust"]
    n = len(results["rails"][0])
    print(f"{'OK  ' if ok else 'DIFF'} {name} ({n} reqs){'' if same_rails else ' [rails differs from itself]'}")
    if not ok:
        for i, (a, b) in enumerate(zip(results["rails"][0], results["rust"][0])):
            if a[:6] != b[:6]:
                print("  rails:", str(a[:6])[:400])
                print("  rust: ", str(b[:6])[:400])
            if a[6] != b[6]:
                d = list(difflib.unified_diff(a[6].splitlines(), b[6].splitlines(), "rails", "rust", lineterm="", n=0))
                print(f"  body {i}: {len(d)} diff lines")
                for l in d[:30]:
                    print("    " + l[:300])
        if results["rails"][1] != results["rust"][1]:
            print("  rows rails:", results["rails"][1][:300])
            print("  rows rust: ", results["rust"][1][:300])
    return ok, n

total = passed = 0
for n in CASES:
    if ONLY and not any(n == o or (o.endswith("*") and n.startswith(o[:-1])) for o in ONLY):
        continue
    ok, k = run(n)
    total += k
    passed += k if ok else 0
print(f"{passed}/{total} requests identical")
