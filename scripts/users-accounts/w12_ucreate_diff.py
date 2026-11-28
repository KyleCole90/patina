#!/usr/bin/env python3
"""Wave 12 Gate 1: users#create (web POST /users, /accounts/:id/users and the
API), Rails vs Rust. Each side runs on a fresh setup, so ids, timestamps and
random tokens are normalized; a follow-up request with the response's cookies
checks the session a self-registration logs in."""
import http.cookiejar, json, re, sys, urllib.error, urllib.parse, urllib.request

base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
P, R = S["pseudonyms"], S["root"]
T = {"user[terms_of_use]": "1"}
CASES = [
    ("teacher", None, "/users", {"user[name]": "teacher!", "pseudonym[unique_id]": "teacher@example.com", "user[initial_enrollment_type]": "teacher", **T}),
    ("teacher no terms", None, "/users", {"user[name]": "teach2", "pseudonym[unique_id]": "teach2@example.com", "user[initial_enrollment_type]": "teacher"}),
    ("teacher taken", None, "/users", {"user[name]": "dup", "pseudonym[unique_id]": "taken@example.com", "user[initial_enrollment_type]": "teacher", **T}),
    ("teacher bad email", None, "/users", {"user[name]": "bad", "pseudonym[unique_id]": "not an email", "user[initial_enrollment_type]": "teacher", **T}),
    ("teacher no name", None, "/users", {"user[name]": "", "pseudonym[unique_id]": "noname@example.com", "user[initial_enrollment_type]": "teacher", **T}),
    ("student join", None, "/users", {"self_enrollment": "1", "user[self_enrollment_code]": S["join"], "pseudonym_type": "username", "user[name]": "student!", "pseudonym[unique_id]": "student", "pseudonym[password]": "asdfasdf", "pseudonym[password_confirmation]": "asdfasdf", "user[initial_enrollment_type]": "student", **T}),
    ("student short pw", None, "/users", {"self_enrollment": "1", "user[self_enrollment_code]": S["join"], "pseudonym_type": "username", "user[name]": "s2", "pseudonym[unique_id]": "student2", "pseudonym[password]": "asd", "pseudonym[password_confirmation]": "asd", "user[initial_enrollment_type]": "student", **T}),
    ("student bad code", None, "/users", {"self_enrollment": "1", "user[self_enrollment_code]": "NOPE", "pseudonym_type": "username", "user[name]": "s3", "pseudonym[unique_id]": "student3", "pseudonym[password]": "asdfasdf", "pseudonym[password_confirmation]": "asdfasdf", "user[initial_enrollment_type]": "student", **T}),
    ("parent", None, "/users", {"user[name]": "parent!", "pseudonym[unique_id]": "parent@example.com", "pseudonym[password]": "password", "pseudonym[password_confirmation]": "password", "pairing_code[code]": S["pairing"], "user[initial_enrollment_type]": "observer", **T}),
    ("parent bad code", None, "/users", {"user[name]": "p2", "pseudonym[unique_id]": "p2@example.com", "pseudonym[password]": "password", "pseudonym[password_confirmation]": "password", "pairing_code[code]": "zzzzzz", "user[initial_enrollment_type]": "observer", **T}),
    ("admin web", "admin", f"/accounts/{R}/users", {"user[name]": "Web Made", "user[short_name]": "Webby", "pseudonym[unique_id]": "webmade@example.com", "pseudonym[sis_user_id]": "WEB1", "pseudonym[send_confirmation]": "0"}),
    ("api admin", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Api Made", "pseudonym[unique_id]": "apimade@example.com", "pseudonym[password]": "password123", "pseudonym[send_confirmation]": "0"}),
    ("api admin dest", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Dest", "pseudonym[unique_id]": "dest@example.com", "pseudonym[password]": "password123", "destination": "http://127.0.0.1:3000/courses/1"}),
    ("api admin bad dest", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Dest2", "pseudonym[unique_id]": "dest2@example.com", "pseudonym[password]": "password123", "destination": "http://hacker.com/courses/1"}),
    ("api anon self", None, f"/api/v1/accounts/{R}/users", {"user[name]": "Anon", "pseudonym[unique_id]": "anon@example.com", **T}),
    ("api anon no unique", None, f"/api/v1/accounts/{R}/users", {"user[name]": "Anon", "pseudonym[password]": "password123", **T}),
    ("json teacher", None, "/users", {"__json": {"user": {"initial_enrollment_type": "teacher", "name": "New Teach", "terms_of_use": "1"}, "pseudonym": {"unique_id": "newteach@example.com"}}}),
    ("json parent", None, "/users", {"__json": {"user": {"initial_enrollment_type": "observer", "name": "New Parent", "skip_registration": "1", "terms_of_use": "1"}, "pseudonym": {"password": "password1", "password_confirmation": "password1", "unique_id": "newparent@example.com"}, "pairing_code": {"code": S["pairing2"]}, "communication_channel": {"skip_confirmation": "1"}}}),
    ("json student", None, "/users", {"__json": {"user": {"initial_enrollment_type": "student", "name": "New Stu", "self_enrollment_code": S["join"], "terms_of_use": "1"}, "pseudonym": {"password": "password1", "password_confirmation": "password1", "path": "newstu@example.com", "unique_id": "newstu"}, "self_enrollment": "1", "pseudonym_type": "username"}}),
    ("json admin modal", "admin", f"/accounts/{R}/users", {"__json": {"user": {"name": "Test User", "short_name": "Test User", "sortable_name": "User, Test"}, "pseudonym": {"unique_id": "someemail@example.com", "send_confirmation": True}}}),
    ("json admin no confirm", "admin", f"/accounts/{R}/users", {"__json": {"user": {"name": "Conf Off", "short_name": "Conf Off", "sortable_name": "Off, Conf"}, "pseudonym": {"unique_id": "confoff@example.com", "send_confirmation": False}}}),
    ("api site admin full", "admin", f"/api/v1/accounts/{S['site_admin']}/users", {"user[name]": "Test User", "user[short_name]": "Test", "user[sortable_name]": "User, T.", "user[time_zone]": "Mountain Time (US & Canada)", "user[locale]": "en", "pseudonym[unique_id]": "satest@example.com", "pseudonym[password]": "password123", "pseudonym[sis_user_id]": "12345", "pseudonym[send_confirmation]": "0", "communication_channel[confirmation_url]": "true"}),
    ("api site admin provider", "admin", f"/api/v1/accounts/{S['site_admin']}/users", {"user[name]": "Fb User", "pseudonym[unique_id]": "fb@example.com", "pseudonym[password]": "password123", "pseudonym[send_confirmation]": "0", "pseudonym[authentication_provider_id]": "facebook"}),
    ("api site admin sms", "admin", f"/api/v1/accounts/{S['site_admin']}/users", {"user[name]": "Sms User", "pseudonym[unique_id]": "sms@example.com", "pseudonym[password]": "password123", "pseudonym[send_confirmation]": "0", "communication_channel[type]": "sms", "communication_channel[address]": "8018888888"}),
    ("api admin send confirmation", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Conf", "pseudonym[unique_id]": "conf@example.com", "pseudonym[password]": "password123", "pseudonym[send_confirmation]": "1"}),
    ("api admin auto validate", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Auto", "pseudonym[unique_id]": "auto@example.com", "communication_channel[skip_confirmation]": "true"}),
    ("api admin unrecognized dest", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Dest3", "pseudonym[unique_id]": "dest3@example.com", "pseudonym[password]": "password123", "destination": "http://127.0.0.1:3000/hacker/1"}),
    ("api plain self", "plain", f"/api/v1/accounts/{R}/users", {"user[name]": "By Plain", "pseudonym[unique_id]": "byplain@example.com", **T}),
    ("api plain not email", "plain", f"/api/v1/accounts/{R}/users", {"user[name]": "By Plain", "pseudonym[unique_id]": "byplain2", **T}),
    ("api admin bad email forced", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Bad", "pseudonym[unique_id]": "bademail@", "force_validations": "true"}),
    ("api admin bad email", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Bad2", "pseudonym[unique_id]": "bademail@"}),
    ("api sis reactivation none", "admin", f"/api/v1/accounts/{R}/users", {"enable_sis_reactivation": "1", "user[name]": "Re Act", "pseudonym[unique_id]": "react@example.com", "pseudonym[password]": "password123", "pseudonym[sis_user_id]": "REACT1"}),
    ("api sis reactivation active", "admin", f"/api/v1/accounts/{R}/users", {"enable_sis_reactivation": "1", "user[name]": "Re Act2", "pseudonym[unique_id]": "react2@example.com", "pseudonym[password]": "password123", "pseudonym[sis_user_id]": "REACT1"}),
    ("api admin cc address", "admin", f"/api/v1/accounts/{R}/users", {"user[name]": "Cc", "pseudonym[unique_id]": "ccuser", "pseudonym[password]": "password123", "communication_channel[type]": "email", "communication_channel[address]": "cc@example.com"}),
]
TOKENS = {"self_enrollment_code", "current_login_ip", "last_login_ip", "account_uuid", "uuid", "lti_id", "lti_context_id", "persistence_token", "single_access_token", "perishable_token", "crypted_password", "password_salt", "confirmation_code", "session_token", "reset_password_token"}
def norm(body):
    try: j = json.loads(body)
    except ValueError: return body
    ids = {}
    def walk(v, k=None):
        if isinstance(v, dict): return {kk: walk(vv, kk) for kk, vv in v.items()}
        if isinstance(v, list): return [walk(x, "id" if k in ("root_account_ids",) else k) for x in v]
        # Allowed: the login IP is the proxy's in Rails and the forwarded-for
        # address (none here) in Rust, as on /login/canvas
        if k in ("current_login_ip", "last_login_ip"): return "IP"
        if k in TOKENS and v: return "TOK"
        if isinstance(k, str) and (k == "id" or k.endswith("_id")) and isinstance(v, (int, str)) and str(v).isdigit():
            return ids.setdefault(str(v), f"ID{len(ids)}")
        if isinstance(v, str) and re.match(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d", v): return "T"
        if k == "confirmation_url" and isinstance(v, str): return re.sub(r"/register/[^/]+$", "/register/TOK", v)
        if k == "destination" and isinstance(v, str): return re.sub(r"session_token=[^&]+", "session_token=TOK", v)
        return v
    return json.dumps(walk(j))
out = []
for label, who, path, form in CASES:
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*; q=0.01", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "Content-Type": "application/x-www-form-urlencoded"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(P[who])
    if "__json" in form:
        h["Content-Type"] = "application/json"
        data = json.dumps(form["__json"]).encode()
    else:
        data = urllib.parse.urlencode(form).encode()
    try: r = op.open(urllib.request.Request(base + path, data=data, headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    # Allowed: Rails also hands this cookie-less client a `_csrf_token` and
    # `log_session_id`; only the session (the login) is compared
    # Allowed (also on /register): a logged-in request's cookies aren't
    # re-sent by Rust, whose API responses never rewrite an unchanged session
    cookies = sorted(c.name for c in jar if c.name == "_normandy_session") if not who else None
    me = None
    if not who:
        h2 = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Forgery": "0"}
        try: r2 = op.open(urllib.request.Request(base + "/api/v1/users/self/profile", headers=h2), timeout=60)
        except urllib.error.HTTPError as e: r2 = e
        b2 = r2.read().decode()
        try: me = (r2.status, json.loads(b2.replace("while(1);", "")).get("name"))
        except (ValueError, AttributeError): me = (r2.status, None)
    out.append({"case": label, "status": r.status, "ctype": (r.headers.get("content-type") or "").split(";")[0], "cookies": cookies, "me": me, "body": norm(body)})
print(json.dumps(out))
