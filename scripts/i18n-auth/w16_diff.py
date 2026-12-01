#!/usr/bin/env python3
"""Wave 16 i18n-auth gate 1: each case sets up a fresh DB, sends the same
request to Rails and to Rust (setup again before each side), and diffs the
status, the JSON body and the rows the case dumps. Each side runs twice:
fields that differ between the two Rails runs are random and masked.
Usage: w16_diff.py <slot> [case ...]"""
import json, re, subprocess, sys, urllib.error, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 5
ONLY = set(sys.argv[2:])
RAILS_C, RUST_C = f"canvas-test-server-{SLOT}", f"canvas-rust-test-server-{SLOT}"

def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()

BASE = {"rails": f"http://{ip(RAILS_C)}:3000", "rust": f"http://{ip(RUST_C)}:3000"}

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
    subprocess.run(["docker", "exec", "-i", RAILS_C, "sh", "-c", "cat > /tmp/w16_setup.rb"], input=RESET + code, text=True, check=True)
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RAILS_C, "bin/rails", "runner", "/tmp/w16_setup.rb"],
                                  stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

def psql(sql):
    return subprocess.check_output(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", f"canvas_test_{SLOT}",
                                    "-AtXc", sql], text=True)

def send(side, method, path, headers, body):
    h = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "User-Agent": "w16-diff"}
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
    return name + "; " + "; ".join(sorted(attrs))

ERR_SQL = ("SELECT message, category, email, user_id IS NOT NULL, account_id IS NOT NULL, user_agent, request_method, "
           "url, subject, http_env, data FROM error_reports ORDER BY id")

def mask_err(text):
    text = re.sub(r"(request_id|session_id|hostname|pid|  hash): .*", r"\1: X", text)
    text = re.sub(r"(at|dk)=\d+", r"\1=N", text)
    text = re.sub(r"\d{3,}", "N", text)
    return text

FORM = {"Content-Type": "application/x-www-form-urlencoded"}

CASES = {}
def case(f):
    CASES[f.__name__] = f
    return f

@case
def scope_refused():
    setup = r'''
a = Account.default
c = a.courses.create!(name: "C", workflow_state: "available")
u = User.create!(name: "T"); u.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(u, enrollment_state: "active")
dk = DeveloperKey.create!(account: a, require_scopes: true, scopes: ["url:GET|/api/v1/courses"])
dk.developer_key_account_bindings.first&.update!(workflow_state: "on")
tok = u.access_tokens.create!(purpose: "p", developer_key: dk, scopes: ["url:GET|/api/v1/courses"])
puts JSON.generate({cid: c.id, tok: tok.full_token})
'''
    def req(s):
        return "GET", f"/api/v1/courses/{s['cid']}/files", {"Authorization": f"Bearer {s['tok']}"}, None
    return setup, [req, lambda s: ("GET", f"/api/v1/courses/{s['cid']}/files?per_page=2", {"Authorization": f"Bearer {s['tok']}", "Accept": "application/json"}, None)], ERR_SQL

@case
def scope_allowed():
    setup = scope_refused()[0]
    return setup, [lambda s: ("GET", "/api/v1/courses", {"Authorization": f"Bearer {s['tok']}"}, None)], ERR_SQL

@case
def sns_push():
    setup = r'''
u = User.create!(name: "U", workflow_state: "registered"); u.pseudonyms.create!(unique_id: "u@x.com", account: Account.default)
u.communication_channels.create!(path: "u@x.com", path_type: "email").confirm!
dk = DeveloperKey.default; dk.update!(sns_arn: "arn:aws:s3:us-east-1:12345678910:foo/bar")
tok = u.access_tokens.create!(developer_key: dk, purpose: "Test")
o = User.create!(name: "O")
puts JSON.generate({uid: u.id, oid: o.id, tok: tok.full_token})
'''
    body = "communication_channel[token]=registration_token&communication_channel[type]=push"
    return setup, [
        lambda s: ("POST", f"/api/v1/users/{s['uid']}/communication_channels", {"Authorization": f"Bearer {s['tok']}", **FORM}, body),
        lambda s: ("POST", f"/api/v1/users/self/communication_channels", {"Authorization": f"Bearer {s['tok']}", **FORM}, body.replace("registration_token", "OTHER")),
        # another user's channels: push skips the edit check in Rails too
        lambda s: ("POST", f"/api/v1/users/{s['oid']}/communication_channels", {"Authorization": f"Bearer {s['tok']}", **FORM}, body),
    ], ERR_SQL + "; SELECT count(*) FROM notification_endpoints; SELECT count(*) FROM communication_channels"

@case
def sns_unconfigured():
    setup = sns_push()[0].replace('dk.update!(sns_arn: "arn:aws:s3:us-east-1:12345678910:foo/bar")', "dk.update!(sns_arn: nil)")
    body = "communication_channel[token]=registration_token&communication_channel[type]=push"
    return setup, [lambda s: ("POST", f"/api/v1/users/{s['uid']}/communication_channels", {"Authorization": f"Bearer {s['tok']}", **FORM}, body)], ERR_SQL

USERS_SETUP = r'''
a = Account.default
c = a.courses.create!(name: "C", workflow_state: "available", locale: "%s")
t = User.create!(name: "Teach"); t.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
[["bee", "B"], ["æee", "Ae"], ["Zed", "Z"], ["ábc", "A2"], ["abc", "A3"]].each do |sn, n|
  s = User.create!(name: n, sortable_name: sn); s.pseudonyms.create!(unique_id: "#{n}@x.com", account: a)
  c.enroll_student(s, enrollment_state: "active")
end
puts JSON.generate({cid: c.id, tp: t.pseudonyms.first.id})
'''

for loc in ["is", "es", "de"]:
    def mk(loc=loc):
        def f():
            return USERS_SETUP % loc, [
                lambda s: ("GET", f"/api/v1/courses/{s['cid']}/users.json", {"X-Canvas-Test-Pseudonym": str(s["tp"])}, None),
                lambda s: ("GET", f"/api/v1/courses/{s['cid']}/users?sort=username&per_page=3&page=2", {"X-Canvas-Test-Pseudonym": str(s["tp"])}, None),
                lambda s: ("GET", f"/api/v1/courses/{s['cid']}/users?enrollment_type[]=student&include[]=enrollments", {"X-Canvas-Test-Pseudonym": str(s["tp"])}, None),
                lambda s: ("GET", f"/api/v1/courses/{s['cid']}/users", {}, None),
            ], "SELECT id, browser_locale FROM users ORDER BY id"
        f.__name__ = f"users_locale_{loc}"
        return f
    case(mk())

ASG_SETUP = r'''
a = Account.default
c = a.courses.create!(name: "C", workflow_state: "available", locale: "%s")
t = User.create!(name: "Teach"); t.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Stu"); s.pseudonyms.create!(unique_id: "s@x.com", account: a)
c.enroll_student(s, enrollment_state: "active")
asg = %s
puts JSON.generate({cid: c.id, tp: t.pseudonyms.first.id, sp: s.pseudonyms.first.id, aid: asg&.id})
'''
ASG_SQL = ("SELECT name, default_assignment_name, position, workflow_state FROM assignment_groups ORDER BY id; "
           "SELECT title, points_possible, submission_types, workflow_state, assignment_group_id IS NOT NULL FROM assignments ORDER BY id")

for loc in ["is", "es"]:
    for pre in ["nil", 'c.assignments.create!(title: "Old", points_possible: 5)']:
        def mk(loc=loc, pre=pre):
            def f():
                body = json.dumps({"assignment": {"name": "You can create", "submission_types": ["online_text_entry"], "points_possible": 10}})
                upd = json.dumps({"assignment": {"name": "You can edit"}})
                reqs = [lambda s: ("POST", f"/api/v1/courses/{s['cid']}/assignments", {"X-Canvas-Test-Pseudonym": str(s["tp"]), "Content-Type": "application/json"}, body),
                        lambda s: ("POST", f"/api/v1/courses/{s['cid']}/assignments", {"X-Canvas-Test-Pseudonym": str(s["sp"]), "Content-Type": "application/json"}, body)]
                if pre != "nil":
                    reqs.append(lambda s: ("PUT", f"/api/v1/courses/{s['cid']}/assignments/{s['aid']}", {"X-Canvas-Test-Pseudonym": str(s["tp"]), "Content-Type": "application/json"}, upd))
                    reqs.append(lambda s: ("PUT", f"/api/v1/courses/{s['cid']}/assignments/{s['aid']}", {"X-Canvas-Test-Pseudonym": str(s["sp"]), "Content-Type": "application/json"}, upd))
                return ASG_SETUP % (loc, pre), reqs, ASG_SQL
            f.__name__ = f"asg_locale_{loc}_{'update' if pre != 'nil' else 'create'}"
            return f
        case(mk())

LOGIN_SETUP = r'''
a = Account.default
u = User.create!(name: "L", workflow_state: "registered")
p = u.pseudonyms.create!(unique_id: "rm@x.com", password: "CfWtyAWtwfQtHeGRTx9BnaU4N", password_confirmation: "CfWtyAWtwfQtHeGRTx9BnaU4N", account: a)
%s
puts JSON.generate({pid: p.id})
'''
REMEMBER_SQL = ("SELECT count(*), bool_and(crypted_token LIKE '$2a$10$%%' AND length(crypted_token) = 60), bool_and(length(token_salt) = 16) "
                "FROM session_persistence_tokens; SELECT login_count FROM pseudonyms ORDER BY id")

for extra in ["", "require \"rotp\"; a.settings[:mfa_settings] = :required; a.save!; u.update!(otp_secret_key: ROTP::Base32.random)"]:
    for rm in ["1", "0", "true"]:
        def mk(extra=extra, rm=rm):
            def f():
                body = f"pseudonym_session[unique_id]=rm%40x.com&pseudonym_session[password]=CfWtyAWtwfQtHeGRTx9BnaU4N&pseudonym_session[remember_me]={rm}"
                bad = body.replace("CfWty", "nope")
                return LOGIN_SETUP % extra, [
                    lambda s: ("POST", "/login/canvas", FORM, body),
                    lambda s: ("POST", "/login/canvas", {**FORM, "X-Forwarded-Proto": "https"}, body),
                ], REMEMBER_SQL
            f.__name__ = f"remember_me_{rm}{'_mfa' if extra else ''}"
            return f
        case(mk())

CAS_SETUP = r'''
a = Account.default
ap = AuthenticationProvider::CAS.new(auth_type: "cas", auth_base: "%s")
a.authentication_providers << ap
ap.move_to_bottom
puts JSON.generate({aid: ap.id})
'''
for base in ["https://localhost/cas", "http://127.0.0.1:9/cas", "https://no-such-host.invalid/cas"]:
    def mk(base=base):
        def f():
            return CAS_SETUP % base, [
                lambda s: ("GET", "/login/cas", {}, None),
                lambda s: ("GET", "/login/cas?force_login=1", {}, None),
                lambda s: ("GET", "/login/cas?ticket=ST-abcd", {}, None),
            ], "SELECT count(*) FROM pseudonyms; SELECT count(*) FROM error_reports"
        f.__name__ = "cas_" + re.sub(r"\W+", "_", base.split("//")[1])
        return f
    case(mk())

PS_SETUP = r'''
a = Account.default
%s
adm = User.create!(name: "Adm"); ap = adm.pseudonyms.create!(unique_id: "adm@x.com", account: a); a.account_users.create!(user: adm)
u = User.create!(name: "U"); up = u.pseudonyms.create!(unique_id: "u@x.com", account: a, sis_user_id: "S1", integration_id: "I1")
u2 = User.create!(name: "U2"); up2 = u2.pseudonyms.create!(unique_id: "u2@x.com", account: a)
puts JSON.generate({aid: a.id, uid: u.id, ap: ap.id, up2: up2.id, uid2: u2.id})
'''
PS_BODIES = ["login[unique_id]=u@x.com", "login[unique_id]=u@x.com&login[sis_user_id]=S1", "login[unique_id]=",
             "login[unique_id]=new1&login[password]=a", "login[unique_id]=new2&login[declared_user_type]=zz",
             "login[unique_id]=" + "a" * 101, "login[unique_id]=a%09b", "login[unique_id]=n3&login[sis_user_id]=S1",
             "login[unique_id]=n4&login[integration_id]=I1", "login[unique_id]=n5&login[sis_user_id]=S1&login[integration_id]=I1",
             "login[unique_id]=&login[declared_user_type]=zz", "login[unique_id]=&login[declared_user_type]=zz&login[password]=a",
             "login[unique_id]=n6&login[workflow_state]=bogus", "login[unique_id]=noemail"]
UPD_BODIES = ["login[unique_id]=u@x.com", "login[unique_id]=", "login[unique_id]=" + "b" * 101, "login[sis_user_id]=S1",
              "login[integration_id]=I1", "login[declared_user_type]=zz&login[unique_id]=", "login[password]=a",
              "login[workflow_state]=bogus", "login[unique_id]=fine@x.com"]

for extra in ["", "a.settings[:email_pseudonyms] = true; a.save!"]:
    def mk(extra=extra):
        def f():
            reqs = [lambda s, b=b: ("POST", f"/api/v1/accounts/{s['aid']}/logins", {"X-Canvas-Test-Pseudonym": str(s["ap"]), **FORM}, b + f"&user[id]={s['uid']}") for b in PS_BODIES]
            reqs += [lambda s, b=b: ("PUT", f"/api/v1/accounts/{s['aid']}/logins/{s['up2']}", {"X-Canvas-Test-Pseudonym": str(s["ap"]), **FORM}, b) for b in UPD_BODIES]
            reqs += [lambda s, b=b: ("POST", f"/users/{s['uid2']}/pseudonyms", {"X-Canvas-Test-Pseudonym": str(s["ap"]), "Accept": "application/json", **FORM}, b.replace("login[", "pseudonym[")) for b in PS_BODIES[:6]]
            return PS_SETUP % extra, reqs, "SELECT unique_id, sis_user_id, integration_id, declared_user_type, workflow_state FROM pseudonyms ORDER BY id"
        f.__name__ = "pseudonym_errors" + ("_email" if extra else "")
        return f
    case(mk())

CSRF_SETUP = r'''
a = Account.default
c = a.courses.create!(name: "C", workflow_state: "available")
t = User.create!(name: "T"); tp = t.pseudonyms.create!(unique_id: "t@x.com", account: a)
t.communication_channels.create!(path: "t@x.com", path_type: "email").confirm!
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "S"); s.pseudonyms.create!(unique_id: "s@x.com", account: a)
c.enroll_student(s, enrollment_state: "active")
asg = c.assignments.create!(title: "A", points_possible: 10, submission_types: "online_text_entry")
puts JSON.generate({cid: c.id, aid: asg.id, sid: s.id, tp: tp.id})
'''

@case
def csrf_aut():
    def r(extra):
        return lambda s: ("POST", f"/courses/{s['cid']}/assignments/{s['aid']}/submissions/{s['sid']}",
                          {"X-Canvas-Test-Forgery": "1", "X-Canvas-Test-Pseudonym": str(s["tp"]), "Cookie": "_csrf_token=abc", **FORM, **extra},
                          "_method=PUT&submission[comment]=hi")
    return CSRF_SETUP, [r({"Accept": "text/html"}), r({"Accept": "application/json"}), r({"Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest"}),
                        r({"Accept": "*/*"}),
                        lambda s: ("POST", f"/courses/{s['cid']}/assignments/{s['aid']}/submissions/{s['sid']}",
                                   {"X-Canvas-Test-Forgery": "1", "X-Canvas-Test-Pseudonym": str(s["tp"]), "X-Requested-With": "XMLHttpRequest",
                                    "Accept": "application/json, text/javascript, application/json+canvas-string-ids, */*; q=0.01", **FORM},
                                   "_method=PUT&submission[comment]=hi&authenticity_token=")], "SELECT count(*) FROM error_reports; SELECT count(*) FROM submission_comments"

SEC_SETUP = r'''
a = Account.default
%s
c = a.courses.create!(name: "C", workflow_state: "available")
sec = c.course_sections.create!(name: "Sec A")
t = User.create!(name: "T"); tp = t.pseudonyms.create!(unique_id: "t@x.com", account: a)
c.enroll_teacher(t, enrollment_state: "active", section: sec)
s = User.create!(name: "S"); sp = s.pseudonyms.create!(unique_id: "s@x.com", account: a)
c.enroll_student(s, enrollment_state: "active", section: sec)
puts JSON.generate({cid: c.id, sec: sec.id, tp: tp.id, sp: sp.id})
'''
SEC_SQL = "SELECT name, start_at, end_at, restrict_enrollments_to_section_dates, stuck_sis_fields FROM course_sections ORDER BY id; SELECT id, browser_locale FROM users ORDER BY id"
for extra in ['a.update!(default_locale: "en-GB")', 'a.update!(default_locale: "es")', 'User.last && nil']:
    def mk(extra=extra):
        def f():
            upd = "_method=PUT&course_section[name]=edited&course_section[start_at]=2015-03-04T01:00:00Z&course_section[end_at]=2015-03-04T23:00:00Z"
            reqs = [
                lambda s: ("GET", f"/api/v1/sections/{s['sec']}/enrollments", {"X-Canvas-Test-Pseudonym": str(s["tp"])}, None),
                lambda s: ("GET", f"/api/v1/sections/{s['sec']}/enrollments?per_page=1", {"X-Canvas-Test-Pseudonym": str(s["sp"])}, None),
                lambda s: ("GET", f"/api/v1/sections/{s['sec']}/enrollments", {"X-Canvas-Test-Pseudonym": str(s["sp"]), "Accept-Language": "fr"}, None),
                lambda s: ("POST", f"/courses/{s['cid']}/sections/{s['sec']}", {"X-Canvas-Test-Pseudonym": str(s["tp"]), "Accept": "application/json", **FORM}, upd),
                lambda s: ("POST", f"/courses/{s['cid']}/sections/{s['sec']}", {"X-Canvas-Test-Pseudonym": str(s["tp"]), "Accept": "text/html", **FORM}, upd.replace("edited", "edited2")),
                lambda s: ("POST", f"/courses/{s['cid']}/sections/{s['sec']}", {"X-Canvas-Test-Pseudonym": str(s["sp"]), "Accept": "application/json", **FORM}, upd),
            ]
            return SEC_SETUP % extra, reqs, SEC_SQL
        f.__name__ = "sections_" + (re.search(r'"([a-zA-Z-]+)"', extra).group(1) if '"' in extra else "en")
        return f
    case(mk())

LDAP_SETUP = r'''
a = Account.default
adm = User.create!(name: "Adm"); ap = adm.pseudonyms.create!(unique_id: "adm@x.com", account: a); a.account_users.create!(user: adm)
t = User.create!(name: "T"); tp = t.pseudonyms.create!(unique_id: "t@x.com", account: a)
[["127.0.0.1", 9], ["no-such-host.invalid", 389], ["localhost", 389]].each do |h, port|
  a.authentication_providers.create!(auth_type: "ldap", auth_host: h, auth_port: port)
end
puts JSON.generate({aid: a.id, ap: ap.id, tp: tp.id})
'''

@case
def ldap_connections():
    return LDAP_SETUP, [
        lambda s: ("GET", f"/accounts/{s['aid']}/test_ldap_connections", {"X-Canvas-Test-Pseudonym": str(s["ap"]), "Accept": "application/json"}, None),
        lambda s: ("GET", f"/accounts/{s['aid']}/test_ldap_connections", {"X-Canvas-Test-Pseudonym": str(s["ap"])}, None),
        lambda s: ("GET", f"/accounts/{s['aid']}/test_ldap_connections", {"X-Canvas-Test-Pseudonym": str(s["tp"]), "Accept": "application/json"}, None),
        lambda s: ("GET", f"/accounts/{s['aid']}/test_ldap_connections", {"Accept": "application/json"}, None),
    ], "SELECT count(*) FROM error_reports"

OTP_SETUP = r'''
require "rotp"
a = Account.default
a.settings[:mfa_settings] = :required; a.save!
u = User.create!(name: "otp", workflow_state: "registered")
p = u.pseudonyms.create!(unique_id: "tuwmfac", password: "CfWtyAWtwfQtHeGRTx9BnaU4N", password_confirmation: "CfWtyAWtwfQtHeGRTx9BnaU4N", account: a)
u.update!(otp_secret_key: ROTP::Base32.random, otp_communication_channel: u.communication_channels.sms.create!(path: "%s"))
puts JSON.generate({pid: p.id})
'''

for path in ["1234567890", "+441234567890"]:
    def mk(path=path):
        def f():
            return OTP_SETUP % path, ["OTP"], ERR_SQL
        f.__name__ = "otp_" + path.strip("+")
        return f
    case(mk())

def run_otp(name):
    """POST /login/canvas to Rails (the session it sets is valid for both),
    then GET /login/otp with that session on each side."""
    import http.cookies
    setup = CASES[name]()[0]
    results = {}
    for side in ["rails", "rails2", "rust"]:
        s = runner(setup)
        st, hd, body = send("rails", "POST", "/login/canvas", FORM, "pseudonym_session[unique_id]=tuwmfac&pseudonym_session[password]=CfWtyAWtwfQtHeGRTx9BnaU4N")
        jar = "; ".join(c.split(";")[0] for c in hd["set-cookie"])
        out = []
        for accept, extra in [("text/html", {}), ("*/*", {}), ("application/json", {"X-Requested-With": "XMLHttpRequest"})]:
            st, hd2, body = send(side.rstrip("2"), "GET", "/login/otp", {"Cookie": jar, "Accept": accept, **extra}, None)
            cookies = sorted(cookie_shape(c) for c in hd2["set-cookie"] if not c.startswith(("_csrf_token", "_normandy_session", "log_session_id")))
            out.append((st, hd2.get("content-type"), cookies, norm_body(body)))
        results[side] = (out, mask_err(psql(ERR_SQL)))
    ok = results["rails"] == results["rust"]
    print(f"{'OK  ' if ok else 'DIFF'} {name} (3 requests){'' if results['rails'] == results['rails2'] else ' [rails differs from itself]'}")
    if not ok:
        import difflib
        for a, b in zip(results["rails"][0], results["rust"][0]):
            for l in difflib.unified_diff(str(a).split("\\n"), str(b).split("\\n"), "rails", "rust", lineterm="", n=0):
                print("  " + l[:250])
        for l in difflib.unified_diff(results["rails"][1].splitlines(), results["rust"][1].splitlines(), "rails", "rust", lineterm="", n=1):
            print("  " + l[:300])
    return ok, 3

def norm_body(b):
    # JSON objects compare as objects: key order is an allowed difference
    try:
        b = json.dumps(json.loads(b), sort_keys=True, separators=(",", ":"))
    except ValueError:
        pass
    b = re.sub(r'"error_report_id":\d+', '"error_report_id":N', b)
    b = re.sub(r'"(created_at|updated_at|html_url|url)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", b)
    b = re.sub(r'"(id|assignment_group_id|course_id|user_id|secure_params|lti_context_id|discussion_topic|uuid)":("[^"]*"|\d+)', r'"\1":N', b)
    b = re.sub(r'"(uuid|lti_context_id|secure_params|anonymous_id)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'"anonymous_id": ?"[^"]*"', '"anonymous_id":"X"', b)
    b = re.sub(r"(course|user)_[A-Za-z0-9]{40}", r"\1_UUID", b)
    b = re.sub(r'"(current_user_uuid|DOMAIN_ROOT_ACCOUNT_UUID|current_user_usage_metrics_id|user_cache_key)":"[^"]*"', r'"\1":"X"', b)
    b = re.sub(r'(name="authenticity_token" value=|csrf_token" content=)"[^"]*"', r'\1"X"', b)
    b = re.sub(r"\d{3,}", "N", b)
    b = re.sub(r"Unexpected error, ID: \d+", "Unexpected error, ID: N", b)
    # layout whitespace: blank lines and indentation (allowed difference)
    if b.lstrip().startswith("<!DOCTYPE"):
        b = "\n".join(l.strip() for l in b.splitlines() if l.strip())
    return b

def run(name):
    setup, reqs, sql = CASES[name]()
    results = {}
    for side in ["rails", "rails2", "rust"]:
        s = runner(setup)
        out = []
        for r in reqs:
            m, p, h, b = r(s)
            st, hd, body = send(side.rstrip("2"), m, p, h, b)
            loc = re.sub(r"\d{3,}", "N", hd.get("location") or "")
            cookies = sorted(cookie_shape(c) for c in hd["set-cookie"] if not c.startswith(("_csrf_token", "_normandy_session", "log_session_id")))
            out.append((m, re.sub(r"\d{3,}", "N", p), st, hd.get("content-type"), loc, cookies, norm_body(body)))
        results[side] = (out, mask_err(psql(sql)))
    ok = results["rails"] == results["rust"]
    same_rails = results["rails"] == results["rails2"]
    print(f"{'OK  ' if ok else 'DIFF'} {name} ({len(reqs)} requests){'' if same_rails else ' [rails differs from itself]'}")
    if not ok:
        for a, b in zip(results["rails"][0], results["rust"][0]):
            if a != b:
                print("  rails:", str(a)[:600]); print("  rust: ", str(b)[:600])
        if results["rails"][1] != results["rust"][1]:
            import difflib
            for l in difflib.unified_diff(results["rails"][1].splitlines(), results["rust"][1].splitlines(), "rails", "rust", lineterm="", n=1):
                print("  " + l[:300])
    return ok, len(reqs)

total = passed = 0
for n in CASES:
    if ONLY and n not in ONLY:
        continue
    ok, k = run_otp(n) if n.startswith("otp_") else run(n)
    total += k; passed += k if ok else 0
print(f"{passed}/{total} requests identical")
