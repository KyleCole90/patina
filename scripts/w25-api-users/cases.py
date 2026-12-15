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
