#!/usr/bin/env python3
"""Wave 16 i18n-tail gate 1: each case sets up a fresh DB, sends the same
requests to Rails and to Rust (setup again before each side), and diffs the
status, location, cookies, the normalized body and the rows the case dumps.
Rails runs twice; a case where Rails differs from itself is flagged.
Bodies are saved to /scratch/wave16-leftovers/i18n-tail/out/<case>.<side>.<n>.
Usage: tail_diff.py <slot> [--rails-only] [case-prefix ...]
--base compares the HEAD Rust binary (container canvas-rust-test-server-<slot>b)
with this one instead of Rails, on raw bodies (random tokens masked only):
the English byte-identical check."""
import json, os, re, subprocess, sys, urllib.error, urllib.request

args = sys.argv[1:]
SLOT = int(args.pop(0)) if args and args[0].isdigit() else 5
RAILS_ONLY = "--rails-only" in args
VS_BASE = "--base" in args
ONLY = [a for a in args if not a.startswith("--")]
RAILS_C, RUST_C = f"canvas-test-server-{SLOT}", f"canvas-rust-test-server-{SLOT}"
OUT = "/scratch/wave16-leftovers/i18n-tail/out"
os.makedirs(OUT, exist_ok=True)

def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()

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
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
'''

def runner(code):
    subprocess.run(["docker", "exec", "-i", RAILS_C, "sh", "-c", "cat > /tmp/w16_tail_setup.rb"], input=RESET + code, text=True, check=True)
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", "/tmp/w16_tail_setup.rb"],
                                  stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

def psql(sql):
    if not sql:
        return ""
    return subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", f"canvas_test_{SLOT}",
                                    "-AtXc", sql], text=True)

def send(side, method, path, headers, body):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "User-Agent": "Mozilla/5.0 w16-tail",
         "Accept": "text/html,application/xhtml+xml,*/*;q=0.8"}
    h.update(headers)
    req = urllib.request.Request(BASE[side] + path, data=body.encode() if body is not None else None, headers=h, method=method)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hd = {k.lower(): v for k, v in r.headers.items()}
    hd["set-cookie"] = [c for h in (r.headers.get_all("Set-Cookie") or []) for c in h.split("\n") if c]
    return r.status, hd, r.read().decode("utf-8", "replace")

def cookie_shape(c):
    name, _, rest = c.partition("=")
    attrs = [a.strip().lower() for a in rest.split(";")[1:]]
    attrs = ["expires=X" if a.startswith("expires=") else a for a in attrs]
    # Rust's session cookie always says `SameSite=Lax` (pre-existing)
    attrs = [a for a in attrs if a != "samesite=lax"]
    return name + "; " + "; ".join(sorted(attrs))

def mask_raw(b):
    # random per user (differ between two runs of the same binary)
    b = re.sub(r'"conversation_cache_key":"[^"]*"', '"conversation_cache_key":"X"', b)
    b = re.sub(r'"weekly_notification_range":\{[^}]*\}', '"weekly_notification_range":"X"', b)
    b = re.sub(r'(name="authenticity_token" value=|csrf_token" content=|"AUTHENTICITY_TOKEN":)"[^"]*"', r'\1"X"', b)
    b = re.sub(r'nonce="[^"]*"', 'nonce="X"', b)
    b = re.sub(r'(token=|"JWT":"|"jwt":")[A-Za-z0-9._-]{20,}', r"\1X", b)
    b = re.sub(r"(course|user|enrollment)_[A-Za-z0-9]{40}", r"\1_UUID", b)
    b = re.sub(r'"(current_user_uuid|DOMAIN_ROOT_ACCOUNT_UUID|current_user_usage_metrics_id|user_cache_key|session_id|request_id|anonymous_id|lti_id|uuid|lti_context_id)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)", "T", b)
    return re.sub(r"\d{3,}", "N", b)

def norm_body(b):
    if VS_BASE:
        return mask_raw(b)
    try:
        b = json.dumps(json.loads(b), sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    except ValueError:
        pass
    b = re.sub(r'"(current_user_uuid|DOMAIN_ROOT_ACCOUNT_UUID|current_user_usage_metrics_id|user_cache_key|JWT|jwt|session_id|request_id|anonymous_id|lti_id|uuid)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'(name="authenticity_token" value=|csrf_token" content=|"AUTHENTICITY_TOKEN":)"[^"]*"', r'\1"X"', b)
    b = re.sub(r'nonce="[^"]*"', 'nonce="X"', b)
    b = re.sub(r"(course|user|enrollment)_[A-Za-z0-9]{40}", r"\1_UUID", b)
    b = re.sub(r'"(secure_params|lti_context_id|lti_id|uuid|anonymous_id)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)", "T", b)
    b = re.sub(r"\d{3,}", "N", b)
    # layout whitespace: blank lines and indentation (allowed difference)
    if b.lstrip().startswith("<!DOCTYPE"):
        # `<style>` blocks: whitespace only (Rust writes each rule on a line)
        b = re.sub(r"(<style[^>]*>)(.*?)(</style>)", lambda m: m.group(1) + re.sub(r"\s*([{};:])\s*", r"\1", re.sub(r"\s+", " ", m.group(2))).strip() + m.group(3), b, flags=re.S)
        b = re.sub(r"<[^>]*>", lambda m: re.sub(r"\s+(/?>)$", r"\1", re.sub(r"\s+", " ", m.group(0))), b)
        b = re.sub(r">([^<]*)<", lambda m: ">" + re.sub(r"\s+", " ", m.group(1)) + "<", b)
        b = re.sub(r"\s*(<[^>]*>)\s*", r"\n\1\n", b)
        b = "\n".join(re.sub(r"\s+", " ", l).strip() for l in b.splitlines() if l.strip())
    return b

CASES = {}
def case(name, setup, reqs, sql=""):
    CASES[name] = (setup, reqs, sql)

def pseud(key="tp"):
    return lambda s: {"X-Canvas-Test-Pseudonym": str(s[key])}

# --- the shell: /profile/settings with a user locale ---------------------
PROFILE = r'''
a = Account.default
%s
u = User.create!(name: "Pat Smith", locale: %s); p = u.pseudonyms.create!(unique_id: "pat@x.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a)
u.communication_channels.create!(path: "pat@x.com", path_type: "email").confirm!
puts JSON.generate({tp: p.id, uid: u.id})
'''
for loc in ["es", "en-GB", "ca", "is", "de", "en", "nil"]:
    l = "nil" if loc == "nil" else f'"{loc}"'
    case(f"profile_{loc}", PROFILE % ("", l), [lambda s: ("GET", "/profile/settings", pseud()(s), None)], "SELECT id, browser_locale FROM users ORDER BY id")
    case(f"profile_root_{loc}", PROFILE % (f'a.update!(default_locale: {l})', "nil"), [lambda s: ("GET", "/profile/settings", pseud()(s), None)], "SELECT id, browser_locale FROM users ORDER BY id")

# pronouns: the cp15 request (`profile_spec` "changes pronouns")
PRONOUNS = r'''
a = Account.default
a.settings[:can_add_pronouns] = true
%s
a.save!
u = User.create!(name: "Pat Smith", locale: %s); p = u.pseudonyms.create!(unique_id: "pat@x.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: a)
u.communication_channels.create!(path: "pat@x.com", path_type: "email").confirm!
u.register!
u.update!(pronouns: %s)
puts JSON.generate({tp: p.id, uid: u.id})
'''
for loc, prons, mine in [("nil", "", '"She/Her"'), ("nil", "", "nil"), ('"es"', "", '"He/Him"'), ("nil", 'a.pronouns = ["Ze/Zir", "They/Them"]', '"Ze/Zir"'), ('"de"', 'a.pronouns = ["Ze/Zir", "They/Them"]', '"They/Them"')]:
    case(f"pronouns_{loc.strip(chr(34))}_{len(prons)}_{mine.strip(chr(34)).replace('/', '')}", PRONOUNS % (prons, loc, mine), [
        lambda s: ("GET", "/profile/settings", pseud()(s), None),
        lambda s: ("GET", "/", pseud()(s), None),
    ], "SELECT pronouns FROM users ORDER BY id")

# --- the section page under a root locale --------------------------------
SECTION = r'''
a = Account.default
a.update!(default_locale: %s)
c = a.courses.create!(name: "Course S", workflow_state: "available")
t = User.create!(name: "Teach"); t.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Stu"); s.pseudonyms.create!(unique_id: "s@x.com", account: a)
c.enroll_student(s, enrollment_state: "active")
puts JSON.generate({cid: c.id, sid: c.default_section.id, tp: t.pseudonyms.first.id, sp: s.pseudonyms.first.id})
'''
for loc in ["en-GB", "es", "ca", "is", "de", "nil"]:
    l = "nil" if loc == "nil" else f'"{loc}"'
    case(f"section_{loc}", SECTION % l, [
        lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", pseud()(s), None),
        lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", pseud("sp")(s), None),
    ], "SELECT id, browser_locale FROM users ORDER BY id")

# --- /login/canvas under a root locale ------------------------------------
LOGIN = r'''
a = Account.default
a.update!(default_locale: %s)
puts JSON.generate({aid: a.id})
'''
for loc in ["ca", "es", "en-GB", "is", "de", "nil"]:
    l = "nil" if loc == "nil" else f'"{loc}"'
    case(f"login_{loc}", LOGIN % l, [lambda s: ("GET", "/login/canvas", {}, None)])

# --- student errors under a course locale (task 2) -------------------------
ERRS = r'''
a = Account.default
c = a.courses.create!(name: "C", workflow_state: "available", locale: %s)
t = User.create!(name: "Teach"); t.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Stu"); s.pseudonyms.create!(unique_id: "s@x.com", account: a)
c.enroll_student(s, enrollment_state: "active")
asg = c.assignments.create!(title: "Old", points_possible: 5)
o = a.courses.create!(name: "Other", workflow_state: "available", locale: %s)
puts JSON.generate({cid: c.id, oid: o.id, tp: t.pseudonyms.first.id, sp: s.pseudonyms.first.id, aid: asg.id})
'''
JSONH = {"Content-Type": "application/json", "Accept": "application/json"}
for loc in ["es", "is", "de", "en-GB", "ca", "en"]:
    l = f'"{loc}"'
    case(f"errors_{loc}", ERRS % (l, l), [
        lambda s: ("POST", f"/api/v1/courses/{s['cid']}/assignments", {**pseud("sp")(s), **JSONH}, json.dumps({"assignment": {"name": "X"}})),
        lambda s: ("PUT", f"/api/v1/courses/{s['cid']}/assignments/{s['aid']}", {**pseud("sp")(s), **JSONH}, json.dumps({"assignment": {"name": "Y"}})),
        lambda s: ("GET", f"/api/v1/courses/{s['oid']}/users", {**pseud("sp")(s), "Accept": "application/json"}, None),
        lambda s: ("GET", f"/api/v1/courses/{s['oid']}/assignments/{s['aid']}/date_details", {**pseud("sp")(s), "Accept": "application/json"}, None),
        lambda s: ("GET", f"/api/v1/courses/{s['oid']}/module_item_sequence?asset_type=Assignment&asset_id={s['aid']}", {**pseud("sp")(s), "Accept": "application/json"}, None),
        lambda s: ("GET", f"/api/v1/courses/{s['oid']}/enrollments", {**pseud("sp")(s), "Accept": "application/json"}, None),
        lambda s: ("GET", f"/api/v1/courses/{s['oid']}/sections", {**pseud("sp")(s), "Accept": "application/json"}, None),
        lambda s: ("POST", f"/api/v1/courses/{s['cid']}/assignments", {**pseud("tp")(s), **JSONH}, json.dumps({"assignment": {"name": "Z", "points_possible": 3}})),
    ], "SELECT title FROM assignments ORDER BY id")

# --- other locale sources on a page ----------------------------------------
case("section_course_locale_es", SECTION.replace('c = a.courses.create!(name: "Course S", workflow_state: "available")', 'c = a.courses.create!(name: "Course S", workflow_state: "available", locale: "es")') % "nil", [
    lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", pseud()(s), None),
], "SELECT id, browser_locale FROM users ORDER BY id")
case("section_course_locale_browser", SECTION.replace('c = a.courses.create!(name: "Course S", workflow_state: "available")', 'c = a.courses.create!(name: "Course S", workflow_state: "available", locale: "es")') % "nil", [
    lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", {**pseud()(s), "Accept-Language": "en-US,en;q=0.9"}, None),
    lambda s: ("GET", f"/api/v1/courses/{s['cid']}/users", {**pseud("sp")(s), "Accept-Language": "de", "Accept": "application/json"}, None),
], "SELECT id, browser_locale FROM users ORDER BY id")
case("section_browser_es", SECTION % "nil", [
    lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", {**pseud()(s), "Accept-Language": "es-ES,es;q=0.9,en;q=0.8"}, None),
    lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", {**pseud()(s), "Accept-Language": "de"}, None),
    lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", pseud()(s), None),
], "SELECT id, browser_locale FROM users ORDER BY id")
case("section_subaccount_is", SECTION.replace('c = a.courses.create!(name: "Course S", workflow_state: "available")', 'sub = a.sub_accounts.create!(name: "Sub", default_locale: "is"); c = sub.courses.create!(name: "Course S", workflow_state: "available")') % "nil", [
    lambda s: ("GET", f"/courses/{s['cid']}/sections/{s['sid']}", pseud()(s), None),
], "SELECT id, browser_locale FROM users ORDER BY id")
case("login_browser", LOGIN % "nil", [
    lambda s: ("GET", "/login/canvas", {"Accept-Language": "ca"}, None),
    lambda s: ("GET", "/login/canvas", {"Accept-Language": "fr-CA,fr;q=0.8"}, None),
    lambda s: ("GET", "/login/canvas", {"Accept-Language": "ar"}, None),
])

# --- English pages (with --base: byte-identical to HEAD) -------------------
ENGLISH = r'''
a = Account.default
c = a.courses.create!(name: "Course E", workflow_state: "available")
t = User.create!(name: "Teach Er"); tp = t.pseudonyms.create!(unique_id: "t@x.com", account: a)
t.communication_channels.create!(path: "t@x.com", path_type: "email").confirm!
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Stu Dent"); sp = s.pseudonyms.create!(unique_id: "s@x.com", account: a)
c.enroll_student(s, enrollment_state: "active")
asg = c.assignments.create!(title: "A1", points_possible: 5)
c.discussion_topics.create!(title: "D1", message: "hi")
c.wiki_pages.create!(title: "P1", body: "b")
m = c.context_modules.create!(name: "M1"); m.add_item(type: "assignment", id: asg.id)
ad = User.create!(name: "Ad Min"); adp = ad.pseudonyms.create!(unique_id: "ad@x.com", account: a); a.account_users.create!(user: ad)
puts JSON.generate({cid: c.id, sid: c.default_section.id, aid: asg.id, tp: tp.id, sp: sp.id, adp: adp.id, acc: a.id, uid: t.id})
'''
EN_PAGES = [
    ("tp", "/"), ("tp", "/courses"), ("tp", "/courses/{cid}"), ("tp", "/courses/{cid}/assignments"),
    ("tp", "/courses/{cid}/assignments/{aid}"), ("tp", "/courses/{cid}/users"), ("tp", "/courses/{cid}/settings"),
    ("tp", "/courses/{cid}/modules"), ("tp", "/courses/{cid}/discussion_topics"), ("tp", "/courses/{cid}/pages"),
    ("tp", "/courses/{cid}/files"), ("tp", "/courses/{cid}/grades"), ("tp", "/courses/{cid}/sections/{sid}"),
    ("tp", "/calendar"), ("tp", "/conversations"), ("tp", "/profile/settings"), ("tp", "/profile/communication"),
    ("tp", "/about/{uid}"), ("sp", "/courses/{cid}"), ("sp", "/courses/{cid}/grades"), ("sp", "/courses/{cid}/assignments/{aid}"),
    ("adp", "/accounts/{acc}"), ("adp", "/accounts/{acc}/settings"), ("adp", "/accounts/{acc}/users"),
    (None, "/login/canvas"), (None, "/courses/{cid}"),
]
case("english_pages", ENGLISH, [
    (lambda s, who=who, path=path: ("GET", path.format(**s), pseud(who)(s) if who else {}, None)) for who, path in EN_PAGES
] + [
    lambda s: ("GET", "/courses/{cid}".format(**s), {**pseud("tp")(s), "Accept-Language": "en-US,en;q=0.9"}, None),
    lambda s: ("GET", "/courses/{cid}".format(**s), {**pseud("tp")(s), "Accept-Language": "en-GB"}, None),
])

# --- voided sessions: a login page after the user's logout ---------------
VOID = r'''
a = Account.default
u = User.create!(name: "Vee", workflow_state: "registered")
p = u.pseudonyms.create!(unique_id: "v@x.com", password: "CfWtyAWtwfQtHeGRTx9BnaU4N", password_confirmation: "CfWtyAWtwfQtHeGRTx9BnaU4N", account: a)
c = a.courses.create!(name: "C", workflow_state: "available"); c.enroll_teacher(u, enrollment_state: "active")
puts JSON.generate({pid: p.id, uid: u.id, cid: c.id})
'''
LOGIN_BODY = "pseudonym_session[unique_id]=v%40x.com&pseudonym_session[password]=CfWtyAWtwfQtHeGRTx9BnaU4N"
# log in, then the user logs out (a microsecond time in the cookie's second or later)
STAMP = lambda s: ("RUN", f"User.find({s['uid']}).update_columns(last_logged_out: Time.now.utc); sleep 1.1")
for path in ["/login/canvas", "/login"]:
    case(f"voided{path.replace('/', '_')}", VOID, [
        lambda s: ("POST", "/login/canvas", {"Content-Type": "application/x-www-form-urlencoded"}, LOGIN_BODY, True),
        STAMP,
        lambda s, path=path: ("GET", path, {}, None, True),
        lambda s: ("GET", "/profile/settings", {}, None, True),
    ], "SELECT login_count FROM pseudonyms ORDER BY id")
# the logout in the login's second: void (Rails compares the cookie's whole
# seconds with the logout's microseconds); at the second itself: not void
for name, extra in [("voided_same_second", "+ Rational(1, 1_000_000)"), ("voided_equal_second", "")]:
    case(name, VOID, [
        lambda s: ("POST", "/login/canvas", {"Content-Type": "application/x-www-form-urlencoded"}, LOGIN_BODY, True),
        lambda s, extra=extra: ("RUN", f"p = Pseudonym.find({s['pid']}); p.user.update_columns(last_logged_out: Time.at(p.current_login_at.to_i) {extra})"),
        lambda s: ("GET", "/profile/settings", {}, None, True),
        lambda s: ("GET", "/login/canvas", {}, None, True),
        lambda s: ("GET", "/profile/settings", {}, None, True),
    ])
# the test header with a cookie refreshed before the logout
case("voided_header", VOID, [
    lambda s: ("GET", "/file_session/clear", {"X-Canvas-Test-Pseudonym": str(s["pid"])}, None, True),
    STAMP,
    lambda s: ("GET", "/login/canvas", {"X-Canvas-Test-Pseudonym": str(s["pid"])}, None, True),
    lambda s: ("GET", "/file_session/clear", {"X-Canvas-Test-Pseudonym": str(s["pid"])}, None, True),
])

def ruby(code):
    """A Rails runner step between requests (no reset)."""
    subprocess.run(["docker", "exec", "-i", RAILS_C, "sh", "-c", "cat > /tmp/w16_tail_step.rb"], input=code, text=True, check=True)
    subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", "/tmp/w16_tail_step.rb"],
                            stderr=subprocess.DEVNULL, text=True)

def offline(name):
    """Compare the bodies saved by the last run again (normalization changes)."""
    out = []
    for side in ["rails", "rust"]:
        i, bodies = 0, []
        while os.path.exists(f"{OUT}/{name}.{side}.{i}"):
            bodies.append(norm_body(open(f"{OUT}/{name}.{side}.{i}").read()))
            i += 1
        out.append(bodies)
    same = out[0] == out[1] and out[0]
    print(f"{'OK  ' if same else 'DIFF'} {name} (bodies only, {len(out[0])} saved)")
    if not same:
        import difflib
        for i, (a, b) in enumerate(zip(*out)):
            if a != b:
                for l in list(difflib.unified_diff(a.splitlines(), b.splitlines(), "rails", "rust", lineterm="", n=0))[:12]:
                    print("    " + l[:250])
    return bool(same), len(out[0])

def run(name):
    setup, reqs, sql = CASES[name]
    results = {}
    sides = ["rails", "rails2"] + ([] if RAILS_ONLY else ["rust"])
    for side in sides:
        s = runner(setup)
        out = []
        jar = {}
        for i, r in enumerate(reqs):
            step = r(s)
            if step[0] == "RUN":
                ruby(step[1])
                continue
            m, p, h, b = step[:4]
            use_jar = len(step) > 4 and step[4]
            if use_jar and jar:
                h = {**h, "Cookie": "; ".join(f"{k}={v}" for k, v in jar.items())}
            st, hd, body = send(side.rstrip("2"), m, p, h, b)
            if use_jar:
                for c in hd["set-cookie"]:
                    k, _, v = c.split(";")[0].partition("=")
                    if "max-age=0" in c.lower() or "1970" in c:
                        jar.pop(k, None)
                    else:
                        jar[k] = v
            with open(f"{OUT}/{name}.{side}.{i}", "w") as fh:
                fh.write(body)
            loc = re.sub(r"\d{3,}", "N", hd.get("location") or "")
            # the session cookie counts only where the case is about sessions
            # (Rails' login page writes one in English too, Rust doesn't)
            skip = ("_csrf_token", "log_session_id") + (() if name.startswith("voided") else ("_normandy_session",))
            cookies = sorted(cookie_shape(c) for c in hd["set-cookie"] if not c.startswith(skip))
            nb = norm_body(body)
            with open(f"{OUT}/{name}.{side}.{i}.norm", "w") as fh:
                fh.write(nb)
            out.append((m, re.sub(r"\d{3,}", "N", p), st, hd.get("content-type"), loc, cookies, nb))
        results[side] = (out, re.sub(r"\d{3,}", "N", psql(sql)))
    same_rails = results["rails"] == results["rails2"]
    if RAILS_ONLY:
        print(f"RAILS {name} ({len(results['rails'][0])} requests){'' if same_rails else ' [rails differs from itself]'}")
        for a, b in zip(results["rails"][0], results["rails2"][0]):
            print("  ", a[:6] if a[:6] == b[:6] else f"{a[:6]}\n   vs {b[:6]}", "" if a[6] == b[6] else "[bodies differ]")
        return True, len(results['rails'][0])
    ok = results["rails"] == results["rust"]
    n = len(results["rails"][0])
    print(f"{'OK  ' if ok else 'DIFF'} {name} ({n} requests){'' if same_rails else ' [rails differs from itself]'}")
    if not ok:
        for i, (a, b) in enumerate(zip(results["rails"][0], results["rust"][0])):
            if a[:6] != b[:6]:
                print("  rails:", str(a[:6])[:400]); print("  rust: ", str(b[:6])[:400])
            if a[6] != b[6]:
                import difflib
                d = list(difflib.unified_diff(a[6].splitlines(), b[6].splitlines(), "rails", "rust", lineterm="", n=0))
                print(f"  body {i}: {len(d)} diff lines")
                for l in d[:30]:
                    print("    " + l[:300])
        if results["rails"][1] != results["rust"][1]:
            print("  rows rails:", results["rails"][1][:300]); print("  rows rust: ", results["rust"][1][:300])
    return ok, n

total = passed = 0
for n in CASES:
    if ONLY and not any(n == o or (o.endswith("*") and n.startswith(o[:-1])) for o in ONLY):
        continue
    ok, k = offline(n) if "--offline" in args else run(n)
    total += k; passed += k if ok else 0
print(f"{passed}/{total} requests identical")
