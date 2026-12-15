"""Gate 1 cases for w25-api-users. A case's `pre` steps run first on the same
server, carrying cookies; only the last response is compared."""
from dataclasses import dataclass, field
from urllib.parse import quote


@dataclass
class Case:
    name: str
    path: object
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    raw_body: object = None
    write: bool = True
    rows: object = None
    root: str = "root"
    pre: list = field(default_factory=list)
    drop: list = field(default_factory=list)
    # SQL run after `pre`, before the compared request
    sql: str = None
    # who should answer: "rust", or "proxy" for a known fallback
    served: str = "rust"


JSON = "application/json, text/javascript, */*; q=0.01"
XHR = {"X-Requested-With": "XMLHttpRequest"}
SETS = {}



ES = {"Accept-Language": "es"}


def locale(s):
    out = []
    for who in ["named", "shorty", "blank", "bulk", "nilname"]:
        out.append(Case(f"api self es {who}", "/api/v1/users/self", who=who, accept=JSON, headers=ES))
        out.append(Case(f"profile page es {who}", "/profile", who=who, headers=ES))
    return out


SETS["locale"] = locale

FLAG_ON = lambda s: (f"INSERT INTO feature_flags (context_id, context_type, feature, state, created_at, updated_at) "
                     f"SELECT {s['root']}, 'Account', 'file_association_access', 'on', '2026-12-10 12:00:00', '2026-12-10 12:00:00' WHERE NOT EXISTS "
                     f"(SELECT 1 FROM feature_flags WHERE feature = 'file_association_access')")


def setting(value):
    v = value.replace("'", "''")
    return (f"DELETE FROM settings WHERE name = 'avatar_external_url_patterns'; "
            f"INSERT INTO settings (name, value, created_at, updated_at) "
            f"VALUES ('avatar_external_url_patterns', '{v}', '2026-12-10 12:00:00', '2026-12-10 12:00:00')")


def avatar(s):
    out = []
    for flag in [False, True]:
        sql = FLAG_ON if flag else None
        tag = "flag" if flag else "noflag"
        for who in ["att", "ext"]:
            out.append(Case(f"api show {who} {tag}", lambda s, w=who: f"/api/v1/users/{s[w]}?include[]=avatar_state",
                            who="admin", accept=JSON, write=False, sql=sql))
            out.append(Case(f"api self {who} {tag}", "/api/v1/users/self", who=who, accept=JSON, sql=sql))
            out.append(Case(f"profile api {who} {tag}", lambda s, w=who: f"/api/v1/users/{s[w]}/profile",
                            who="admin", accept=JSON, write=False, sql=sql))
        out.append(Case(f"account users {tag}", lambda s: f"/api/v1/accounts/{s['root']}/users?include[]=avatar_url&per_page=50",
                        who="admin", accept=JSON, write=False, sql=sql))
        for q in ["order=desc", "sort=name", "sort=name&order=desc", "sort=username&order=desc"]:
            out.append(Case(f"account users {tag} {q}", lambda s, q=q: f"/api/v1/accounts/{s['root']}/users?{q}&per_page=50",
                            who="admin", accept=JSON, write=False, sql=sql))
        out.append(Case(f"course users {tag}", lambda s: f"/api/v1/courses/{s['course']}/users?include[]=avatar_url",
                        who="admin", accept=JSON, write=False, sql=sql))
    for name, pattern, url in [
        ("onig backref", r"^https://ok\.example/,(?<x>q)\k<x>", "https://ok.example/a.png"),
        ("onig backref match", r"^https://nope/,(?<x>q)\k<x>", "https://qq.example/a.png"),
        ("posix class", r"^https://[[:alpha:]]+\.example/", "https://ok.example/b.png"),
        ("no match", r"^https://ok\.example/", "https://bad.example/a.png"),
        ("invalid", r"^https://ok\.example/,[", "https://ok.example/a.png"),
        ("invalid no url", r"[", None),
    ]:
        form = {"user[avatar][url]": url} if url else {"user[avatar][state]": "approved"}
        out.append(Case(f"avatar pattern {name}", lambda s: f"/api/v1/users/{s['user']}", who="admin", method="PUT",
                        accept=JSON, form=form, sql=setting(pattern)))
    return out


SETS["avatar"] = avatar


def ulist(s):
    out = []
    for name, lst in [("accent", "jöhn@example.com"), ("fullwidth", "ＰＬＡＩＮ.user@example.com"),
                      ("prohibited", "a\ue000b@example.com"), ("ascii", "plain.user@example.com")]:
        out.append(Case(f"user_list v1 {name}", lambda s: f"/courses/{s['course']}/user_lists.json", who="admin",
                        method="POST", accept=JSON, form={"user_list": lst.encode().decode("unicode_escape") if "\\u" in lst else lst}))
        out.append(Case(f"user_list v2 {name}", lambda s: f"/courses/{s['course']}/user_lists.json", who="admin",
                        method="POST", accept=JSON,
                        form={"user_list": lst.encode().decode("unicode_escape") if "\\u" in lst else lst, "v2": "1", "search_type": "unique_id"}))
    return out


SETS["ulist"] = ulist


def ojbody(s):
    """JSON request bodies through Oj's parser: errors, depth, numbers."""
    ct = {"Content-Type": "application/json"}
    color = lambda s: f"/api/v1/users/self/colors/course_{s['course']}"
    deep = lambda n: ('{"hexcode":"#abcdef","x":' + "[" * n + "]" * n + "}").encode()
    bodies = [
        ("valid", b'{"hexcode":"#abcdef"}'),
        ("duplicate key", b'{"hexcode":"#000000","hexcode":"#abcdef"}'),
        ("nul after document", b'{"hexcode":"#abcdef"}\x00junk'),
        ("nested 300", deep(300)),
        ("nested 1000", deep(1000)),
        ("nested 1028", deep(1028)),
        ("nested 1029", deep(1029)),
        ("nested 1030", deep(1030)),
        ("nested 5000", deep(5000)),
        ("trailing junk", b'{"hexcode":"#abcdef"} x'),
        ("two documents", b'{"hexcode":"#abcdef"}{}'),
        ("comment after", b'{"hexcode":"#abcdef"} /* c */'),
        ("blank", b"   \n "),
        ("bare word", b"  x"),
        ("key path", b'{"a":{"b":[1,{"c":}]}}'),
        ("unterminated", b'{"hexcode":"#abc'),
        ("multiline", b'{\n  "hexcode": "#abcdef",\n  "b": x\n}'),
        ("invalid utf8", b'{"hexcode":"#abcdef","x":"\xff"}'),
        ("lone surrogate", b'{"hexcode":"#abcdef","x":"\\ud800"}'),
        ("infinity", b'{"hexcode":"#abcdef","n":1e400}'),
        ("nan", b'{"hexcode":"#abcdef","n":nan}'),
        ("wide integer", b'{"hexcode":"#abcdef","n":18446744073709551617}'),
        ("wide hexcode", b'{"hexcode":18446744073709551617}'),
        ("infinite hexcode", b'{"hexcode":1e400}'),
        ("NaN hexcode", b'{"hexcode":nan}'),
        ("bool hexcode", b'{"hexcode":true}'),
        ("invalid float", b'{"hexcode":"#abcdef","n":1.5e}'),
        ("leading zeros", b'{"hexcode":"#abcdef","n":00}'),
        ("top-level array", b"[1,2]"),
        ("long key", ('{"' + "k" * 300 + '":}').encode()),
        # a message past Oj's 126-byte cut
        ("long path", ('{"hexcode":"#abcdef","' + "k" * 110 + '":x}').encode()),
    ]
    out = [Case(f"color {name}", color, who="admin", method="PUT", accept=JSON, headers=ct, raw_body=body)
           for name, body in bodies]
    out += [Case(f"color logged out {name}", color, method="PUT", accept=JSON, headers=ct, raw_body=body)
            for name, body in bodies if name in ("valid", "trailing junk", "nested 300", "invalid utf8")]
    # form handlers: a JSON body of strings reads as a form would
    for name, body in [("strings", b'{"include":["avatar_url","email"]}'),
                       ("nested strings", b'{"include":["avatar_url"],"x":{"y":["a",null]}}'),
                       ("number", b'{"include":["avatar_url"],"x":1}'),
                       ("boolean", b'{"include":["avatar_url"],"x":true}')]:
        out.append(Case(f"form handler {name}", "/api/v1/users/self", who="admin", accept=JSON, headers=ct, raw_body=body))
    out.append(Case("form handler page views strings", lambda s: f"/api/v1/users/{s['admin']}/page_views", who="admin",
                    accept=JSON, headers=ct, raw_body=b'{"start_time":"2026-01-01T00:00:00Z","per_page":"5"}'))
    return out


SETS["ojbody"] = ojbody


def captcha(s):
    """reCAPTCHA on self-registration; run with AUTH_CAPTCHA=1 (keys in
    credentials, Google at a private address both servers refuse)."""
    def ap(settings):
        return (f"UPDATE authentication_providers SET jit_provisioning = true, auth_filter = 'all', "
                f"settings = '{settings}' WHERE account_id = {s['root']} AND auth_type = 'canvas'")
    student = {"user[name]": "Reg Student", "user[terms_of_use]": "1", "pseudonym[unique_id]": "reg.student@example.com",
               "user[initial_enrollment_type]": "student"}
    out = []
    for tag, settings in [("captcha on", '{"enable_captcha":true}'), ("captcha off", '{"enable_captcha":false}'),
                          ("captcha default", '{}')]:
        out.append(Case(f"register page {tag}", "/register", write=False, sql=ap(settings)))
        out.append(Case(f"self registration {tag}", "/users", method="POST", accept=JSON, headers=XHR,
                        form=dict(student), sql=ap(settings)))
        out.append(Case(f"self registration api {tag}", "/api/v1/accounts/self/self_registration", method="POST",
                        accept=JSON, form=dict(student), sql=ap(settings)))
    return out


SETS["captcha"] = captcha


def ucreate(s):
    """users#create with session state: a flash, `session[:oauth2]`."""
    selfreg = (f"UPDATE authentication_providers SET jit_provisioning = true, auth_filter = 'all', settings = '{{}}' "
               f"WHERE account_id = {s['root']} AND auth_type = 'canvas'")
    noreg = (f"UPDATE authentication_providers SET jit_provisioning = false WHERE account_id = {s['root']} AND auth_type = 'canvas'")
    student = {"user[name]": "Reg Student", "user[terms_of_use]": "1", "pseudonym[unique_id]": "reg.student@example.com",
               "user[initial_enrollment_type]": "student"}
    bad = {"user[name]": "", "pseudonym[unique_id]": "reg.bad@example.com", "user[initial_enrollment_type]": "student"}
    refused = Case("refused", "/users", method="POST", accept=JSON, form=dict(student), sql=noreg)
    oauth = lambda k: Case("o", lambda s: f"/login/oauth2/auth?client_id={s[k]}&redirect_uri=https://tool.example/cb&response_type=code&state=st")
    out = []
    for xhr in (True, False):
        h = XHR if xhr else {}
        tag = "xhr" if xhr else "form"
        out.append(Case(f"create after flash {tag}", "/users", method="POST", accept=JSON, headers=h, form=dict(student),
                        pre=[refused], sql=selfreg))
        out.append(Case(f"create invalid after flash {tag}", "/users", method="POST", accept=JSON, headers=h, form=dict(bad),
                        pre=[refused], sql=selfreg))
    out.append(Case("create with oauth2 confirm", "/users", method="POST", accept=JSON, headers=XHR, form=dict(student),
                    pre=[oauth("key")], sql=selfreg))
    out.append(Case("create api with oauth2 confirm", "/api/v1/accounts/self/self_registration", method="POST", accept=JSON,
                    form=dict(student), pre=[oauth("key")], sql=selfreg))
    out.append(Case("create with oauth2 trusted", "/users", method="POST", accept=JSON, headers=XHR, form=dict(student),
                    pre=[oauth("trusted")], sql=selfreg))
    return out


SETS["ucreate"] = ucreate


def downloads(s):
    path = f"/users/{s['user']}/media_download"
    cases = [
        Case(f"download {entry} {query}", f"{path}?entryId={entry}&{query}", who=who)
        for entry, query, who in [
            ("e_ready", "media_type=video", "user"),
            ("e_ready", "media_type=audio", "other"),
            ("e_ready", "type=flv&redirect=1", None),
            ("e_ready", "type=ogg", "user"),
            ("e_ready", "type=mp3&media_type=video", "user"),
            ("e_none", "type=mp4", "user"),
            ("e_dl", "media_type=audio", "user"),
            ("e_err", "type=mp4", None),
        ]
    ]
    cases.append(Case("legacy mp4", f"/courses/{s['course']}/media_download.mp4?entryId=e_ready", who="user"))
    return cases


SETS["downloads"] = downloads


def multipart(s):
    ct = {"Content-Type": "multipart/form-data; boundary=xyz"}
    head = b'--xyz\r\nContent-Disposition: form-data; name='
    tail = b'\r\n\r\n#abcdef\r\n--xyz--\r\n'
    bodies = [
        ("typed", head + b'"hexcode"\r\nContent-Type: text/plain' + tail),
        ("bare", head + b'hexcode' + tail),
        ("percent", head + b'"he%78code"' + tail),
        ("file", head + b'"extra"; filename="x"\r\n\r\n\xff\r\n' + head + b'"hexcode"' + tail),
        ("empty filename", head + b'"hexcode"; filename=""' + tail),
        ("truncated", head + b'"hexcode"' + tail[:-10]),
        ("missing boundary", b"bad"),
    ]
    return [Case(f"multipart {name}", f"/api/v1/users/self/colors/course_{s['course']}",
                 who="admin", method="PUT", accept=JSON, headers=ct, raw_body=body) for name, body in bodies]


def zones(s):
    dates = ["2026-02-23", "2026-12-10", "2027-02-15"]
    paths = [
        ("/profile/settings", "user"),
        (f"/users/{s['user']}", "admin"),
        (f"/courses/{s['course']}/users/{s['user']}", "other"),
        (f"/courses/{s['course']}/settings", "other"),
        (f"/accounts/{s['root']}/settings", "admin"),
        (f"/accounts/{s['root']}/settings", "user"),
        ("/profile/settings", None),
    ]
    return [Case(f"zones {date} {path} {who}", path, who=who,
                 headers={"X-Canvas-Test-Now": date + "T12:00:00.000000Z"})
            for date in dates for path, who in paths]


SETS["multipart"] = multipart
SETS["zones"] = zones


def bookmarks(s):
    path = "/search/bookmarks?service_type=diigo"
    out = [Case(f"search {who}", path, who=who, accept=JSON, headers=XHR) for who in ["user", "other", None]]
    for who, name in [("user", "replaced"), ("other", "new"), ("other", "denied"), (None, "anonymous")]:
        out.append(Case(f"register {name}", "/profile/user_services", who=who, method="POST", accept=JSON,
                        pre=[Case("csrf", "/profile/settings", who=who)],
                        headers={**XHR, "X-CSRF-Token": "@jar"},
                        form={"user_service[service]": "diigo", "user_service[user_name]": name,
                              "user_service[password]": "synthetic"}))
    return out


SETS["bookmarks"] = bookmarks


def drive(s):
    start = Case("start", "/oauth?service=google_drive&return_to=%2Fprofile%2Fsettings", who="user")
    return [start, Case("anonymous start", "/oauth?service=google_drive"),
            *[Case(f"drive {name}", "/oauth_success?service=google_drive&code=" + code + "&state=@state",
                   who=who, pre=[start], drop=drop)
              for name, who, code, drop in [("ok", "user", "good", []), ("bad", "user", "bad", []),
                                            ("wrong nonce", "user", "good", ["_normandy_session"])]],
            Case("logged out", "/oauth_success?service=google_drive&code=bad&state=invalid"),
            Case("invalid", "/oauth_success?service=google_drive&code=good&state=invalid", who="user")]


SETS["drive"] = drive


def contexts(s):
    course = f"/courses/{s['course']}"
    account = f"/accounts/{s['root']}"
    api = [course + sub for sub in ["", "/assignments", "/users", "/settings", "/sections", "/modules",
                                     "/discussion_topics", "/pages", "/groups", "/quizzes", "/enrollments",
                                     "/files", "/tabs", "/features", "/grading_standards"]]
    api += [account + sub for sub in ["", "/users", "/courses", "/admins", "/reports", "/features"]]
    api += ["/users/self", "/users/self/profile", "/courses/sis_course_id:sis-course/assignments"]
    return [Case(f"context {path}", "/api/v1" + path, accept=JSON) for path in api]


SETS["contexts"] = contexts


def observe(s):
    path = "/api/v1/users/self/observees"
    saml = f"UPDATE authentication_providers SET parent_registration=TRUE WHERE id={s['ap']}"
    out = [Case(f"observe {name}", path, who=who, accept=JSON, method="POST", sql=sql,
                form={"observee[unique_id]": uid, "observee[password]": pwd}) for name, who, uid, pwd, sql in [
                    ("ok", "other", "ldapuser1", "secret1", None),
                    ("unknown", "other", "unknown", "secret1", None),
                    ("bad", "other", "ldapuser1", "incorrect", None),
                    ("local", "other", "named.later@example.com", "password123", None),
                    ("saml", "other", "ldapuser1", "not-used", saml),
                    ("logged out", None, "ldapuser1", "secret1", None),
                ]]
    for old in ["secret1", "incorrect"]:
        out.append(Case(f"pw {old}", "/profile", method="PUT", who="user", accept=JSON, headers={**XHR, "X-CSRF-Token": "@jar"},
                        pre=[Case("csrf", "/profile/settings", who="user")],
                        form={"user[name]": "Plain User", "pseudonym[password_id]": s["user_p"],
                              "pseudonym[change_password]": "1", "pseudonym[old_password]": old,
                              "pseudonym[password]": "new-password-123", "pseudonym[password_confirmation]": "new-password-123"}))
    return out


SETS["observe"] = observe


def update_session(s):
    flash = Case("flash", "/oauth?service=unavailable", who="user")
    return [Case(f"update {who} redirect={back}", "/api/v1/users/self", method="PUT", accept=JSON, who=who,
                 pre=[flash] if who else [],
                 form={"user[name]": "Session User", **({"redirect_to_previous": "1"} if back else {})})
            for who in ["user", None] for back in [False, True]]


SETS["update_session"] = update_session


def merges(s):
    # The fixture references only local users. A non-default shard row
    # must not divert a local request to the other shard.
    shard = """INSERT INTO switchman_shards(id,name,created_at,updated_at)
               VALUES(427,'unused',TIMESTAMP '2026-12-10',TIMESTAMP '2026-12-10') ON CONFLICT DO NOTHING"""
    path = f"/api/v1/users/{s['ext']}/merge_into/{s['shorty']}"
    merge = Case("merge local", path, method="PUT", accept=JSON, who="admin", sql=shard)
    return [merge, Case("split local", f"/api/v1/users/{s['shorty']}/split", method="POST",
                        accept=JSON, who="admin", pre=[merge], sql=shard),
            Case("merge denied", path, method="PUT", accept=JSON, who="user"),
            Case("merge logged out", path, method="PUT", accept=JSON)]


SETS["merges"] = merges


def grades(s):
    bad = f"UPDATE grading_standards SET data = NULL WHERE id = {s['gs']}"
    return [Case(f"grades {kind}", "/grades", who=who, sql=query) for kind, who, query in [
        ("default", "user", None), ("nil", "user", bad), ("empty", "user", bad.replace("NULL", "'--- []'")),
        ("teacher", "other", bad), ("logged out", None, bad)]]


SETS["grades"] = grades


def deleted(s):
    prefix = f"/api/v1/courses/{s['course']}"
    paths = ["modules", "users", "discussion_topics", "pages", "groups", "features", "grading_standards",
             "rubrics", "course_paces", "smartsearch", "ai_experiences", "brand_variables", "sections"]
    return [Case(f"deleted {sub} {tok or who}", prefix + "/" + sub, who=who, token=tok, accept=JSON)
            for sub in paths for who, tok in [(None, "inst"), ("admin", None), (None, None)]]


SETS["deleted"] = deleted


def stored_yaml(s):
    path = f"/api/v1/courses/{s['course']}/rubrics/{s['rubric']}"
    disallowed = f"UPDATE rubrics SET data = '--- !ruby/object:NotPermitted {{}}' WHERE id = {s['rubric']}"
    return [Case("rubric zone", path, who="other", accept=JSON),
            Case("rubric rejected tag", path, who="other", accept=JSON, sql=disallowed),
            Case("rubric logged out", path, accept=JSON, sql=disallowed),
            Case("rubric student", path, who="user", accept=JSON, sql=disallowed)]


SETS["stored_yaml"] = stored_yaml


def mapped_ids(s):
    course = f"/api/v1/courses/{s['course']}"
    paths = [
        "/api/v1/users/sis_user_id:seed-user/communication_channels",
        "/api/v1/users/hex:sis_user_id:736565642d75736572/communication_channels",
        "/api/v1/users/sis_user_id:missing/communication_channels",
        f"/api/v1/users/uuid:{s['user_uuid']}/logins",
        "/api/v1/accounts/hex:sis_account_id:736565642d6163636f756e74",
        f"/api/v1/accounts/uuid:{s['account_uuid']}",
        "/accounts/sis_account_id:seed-account/files",
        course + "/sections/sis_section_id:seed-section/pace",
        course + "/sections/sis_integration_id:seed-integration/pace",
        f"/courses/{s['course']}/sections/sis_section_id:seed-section",
        f"/api/v1/accounts/{s['root']}/accessibility_issue_summary?enrollment_term_id=sis_term_id:seed-term",
    ]
    cases = [Case(f"mapped {path}", path, who="admin", accept=JSON) for path in paths]
    cases.extend(Case(f"mapped {who}", paths[0], who=who, accept=JSON) for who in ["other", None])
    cases.append(Case("mapped term update", course, who="admin", method="PUT", accept=JSON,
                      form={"course[enrollment_term_id]": "sis_term_id:seed-term"}))
    return cases


SETS["mapped_ids"] = mapped_ids


def module_yaml(s):
    path = f"/api/v1/courses/{s['course']}/modules/{s['mod']}"
    cases = [Case("module list invalid prerequisites", path.rsplit("/", 1)[0], who="other", accept=JSON,
                  sql=f"UPDATE context_modules SET prerequisites='--- foo' WHERE id={s['mod']}")]
    return cases + [
            Case(f"module {col} {data}", path + suffix, who="other", accept=JSON,
                 sql=f"UPDATE context_modules SET {col}='--- {data}' WHERE id={s['mod']}")
            for col, suffix in [("prerequisites", ""), ("completion_requirements", "/items")]
            for data in ["{}", "foo", "[text]", "[null]", "[1]", "{key: 1}"]]


SETS["module_yaml"] = module_yaml
