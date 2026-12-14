"""Gate 1 cases for w24-auth-api. A case's `pre` steps run first on the same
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


JSON = "application/json, text/javascript, */*; q=0.01"
XHR = {"X-Requested-With": "XMLHttpRequest"}
SETS = {}


def login(uid, **kw):
    return Case(f"login {uid}", "/login/canvas", method="POST",
                form={"pseudonym_session[unique_id]": uid, "pseudonym_session[password]": "password123"}, **kw)


def tok(name, path="/"):
    sep = "&" if "?" in path else "?"
    return lambda s: f"{path}{sep}session_token={quote(s[name])}"


def me(name, pre):
    """Who the session the token left is: `GET /api/v1/users/self`."""
    return Case(name, "/api/v1/users/self", accept=JSON, pre=pre)


def jwks(s):
    out = []
    for path in ("/api/lti/security/jwks", "/internal/services/jwks", "/login/oauth2/jwks"):
        out += [
            Case(f"{path} json", path, accept=JSON),
            Case(f"{path} html", path),
            Case(f"{path} xhr", path, accept=JSON, headers=XHR),
        ]
    return out


SETS["jwks"] = jwks


def tokens(s):
    out = []
    for t in ("t_plain", "t_remember", "t_consent", "t_noconsent", "t_become", "t_become_refused",
              "t_become_missing", "t_susp", "t_blank", "t_gone", "t_gone_consent", "t_missing", "t_extra"):
        out.append(Case(f"{t} /", tok(t)))
        out.append(me(f"{t} then self", [Case(t, tok(t))]))
    out += [
        Case("t_plain xhr", tok("t_plain"), accept=JSON, headers=XHR),
        # Authlogic's 10-minute last_request_at threshold
        Case("t_plain stale lra", tok("t_plain"), sql=lambda s: f"UPDATE pseudonyms SET last_request_at = '2026-12-01' WHERE id = {s['user_p']}"),
        Case("t_plain fresh lra", tok("t_plain"), sql=lambda s: f"UPDATE pseudonyms SET last_request_at = '2026-12-10 11:55' WHERE id = {s['user_p']}"),
        Case("t_become_missing xhr", tok("t_become_missing"), accept=JSON, headers=XHR),
        Case("t_susp json", tok("t_susp"), accept=JSON),
        # already logged in as another user, then the token
        Case("t_susp over a login", tok("t_susp"), pre=[Case("o", tok("t_other"))]),
        me("t_susp over a login, then self", [Case("o", tok("t_other")), Case("s", tok("t_susp"))]),
        Case("t_plain same user", tok("t_plain"), pre=[Case("p", tok("t_plain"))]),
        Case("t_become same user", tok("t_become"), pre=[Case("a", tok("t_become"))]),
        Case("t_consent same user", tok("t_consent"), pre=[Case("p", tok("t_plain"))]),
        me("t_consent same user, then self", [Case("p", tok("t_plain")), Case("c", tok("t_consent"))]),
        # the query is rebuilt without the token
        Case("query kept", tok("t_plain", "/courses?b=x+y&a=1&a=2&c&d=&e[]=1&f=%7C|")),
        Case("query only token", tok("t_plain", "/courses?")),
        Case("path with a bracket", tok("t_plain", "/courses/[x]")),
        Case("course page", lambda s: tok("t_plain", f"/courses/{s['course']}")(s)),
        Case("api path", tok("t_plain", "/api/v1/users/self"), accept=JSON),
        me("api path then self", [Case("a", tok("t_plain", "/api/v1/users/self"), accept=JSON)]),
        Case("api path become", tok("t_become", "/api/v1/users/self"), accept=JSON),
        Case("api path suspended", tok("t_susp", "/api/v1/users/self"), accept=JSON),
        Case("api path missing target", tok("t_become_missing", "/api/v1/users/self"), accept=JSON),
        Case("api path extra key", tok("t_extra", "/api/v1/users/self"), accept=JSON),
        Case("api path bad token", "/api/v1/users/self?session_token=nope", accept=JSON),
        Case("login page", tok("t_plain", "/login/canvas")),
        # return_to stored by a logged-out page visit
        Case("return_to", tok("t_plain"), pre=[Case("r", lambda s: f"/courses/{s['course']}")]),
        # session[:oauth2] stored by the provider's auth step
        Case("oauth2 confirm", tok("t_plain"),
             pre=[Case("o", lambda s: f"/login/oauth2/auth?client_id={s['key']}&redirect_uri=https://tool.example/cb&response_type=code")]),
        Case("oauth2 oob", tok("t_plain"),
             pre=[Case("o", lambda s: f"/login/oauth2/auth?client_id={s['key']}&redirect_uri=urn:ietf:wg:oauth:2.0:oob&response_type=code")]),
        Case("oauth2 trusted", tok("t_plain"),
             pre=[Case("o", lambda s: f"/login/oauth2/auth?client_id={s['trusted']}&redirect_uri=https://tool.example/cb&response_type=code&state=st")]),
        Case("oauth2 without a pseudonym", tok("t_gone"),
             pre=[Case("o", lambda s: f"/login/oauth2/auth?client_id={s['key']}&redirect_uri=https://tool.example/cb&response_type=code")]),
    ]
    return out


SETS["tokens"] = tokens


def terms(s):
    pre = [Case("login page", "/login/canvas"), login("terms.user@example.com", headers={"X-CSRF-Token": "@jar"})]
    return [
        Case("terms page", lambda s: f"/courses/{s['course']}", pre=pre),
        Case("terms page json", lambda s: f"/courses/{s['course']}", pre=pre, accept=JSON),
        Case("terms on a file with a verifier", lambda s: f"/files/{s['file']}?verifier=v", pre=pre),
        Case("terms on another page with a verifier", lambda s: f"/courses/{s['course']}?verifier=v", pre=pre),
        Case("terms without a login", "/", pre=pre,
             sql="UPDATE pseudonyms SET workflow_state = 'deleted' WHERE unique_id = 'terms.user@example.com'"),
        Case("terms on a POST", lambda s: f"/courses/{s['course']}/modules/1/collapse", method="POST", pre=pre,
             headers={"X-CSRF-Token": "@jar"}, form={"collapse": "1"}),
    ]


SETS["terms"] = terms


def override(s):
    sub = lambda s: f"/courses/{s['course']}/assignments/{s['assignment']}/submissions/{s['user']}"
    out = []
    for verb in ("GET", "DELETE", "LINK", "BOGUS"):
        out.append(Case(f"submission POST _method={verb}", sub, method="POST", who="other_p",
                        form={"_method": verb}))
    out += [
        Case("submission POST X-HTTP-Method-Override GET", sub, method="POST", who="other_p",
             headers={"X-HTTP-Method-Override": "GET"}, form={"a": "1"}),
        Case("page_views POST _method=DELETE", "/page_views/x", method="POST", who="user_p", form={"_method": "DELETE"}),
        Case("page_views POST _method=GET", "/page_views/x", method="POST", who="user_p", form={"_method": "GET"}),
        Case("account_users POST _method=GET", lambda s: f"/accounts/{s['root']}/account_users/1", method="POST",
             who="admin_p", form={"_method": "GET"}),
    ]
    return out


SETS["override"] = override


def bodies(s):
    put = "/api/v1/users/self/settings"
    out = []
    for name, ct, body in (
        ("json array", "application/json", b"[1,2]"),
        ("json string", "application/json", b'"x"'),
        ("json null", "application/json", b"null"),
        ("json bad", "application/json", b"{bad"),
        ("json blank", "application/json", b"   "),
        ("json trailing", "application/json", b"{} x"),
        ("text/x-json bad", "text/x-json", b"{bad"),
        ("json charset", "application/json; charset=utf-8", b'{"manual_mark_as_read":true}'),
        ("text/plain", "text/plain", b"manual_mark_as_read=true"),
        ("xml", "application/xml", b"<a>1</a>"),
        ("octet", "application/octet-stream", b"\x00\x01"),
    ):
        out.append(Case(f"PUT {name}", put, method="PUT", who="user_p", accept=JSON,
                        headers={"Content-Type": ct} if ct else {}, raw_body=body))
    deep = lambda n: "a" + "[b]" * n
    nest = lambda n: ("{\"a\":" * n + "1" + "}" * n).encode()
    form = "application/x-www-form-urlencoded"
    for name, ct, body in (
        ("form conflict", form, b"a[]=1&a[b]=2"),
        ("form 5000 params", form, "&".join(f"k{i}=v" for i in range(5000)).encode()),
        ("multipart garbage", "multipart/form-data; boundary=XX", b"garbage"),
        ("json nest 99", "application/json", nest(99)),
        ("json nest 101", "application/json", nest(101)),
        ("json nest 120", "application/json", nest(120)),
    ):
        out.append(Case(f"PUT {name}", put, method="PUT", who="user_p", accept=JSON,
                        headers={"Content-Type": ct}, raw_body=body))
    for name, q in (("query conflict", "a[]=1&a[b]=2"), ("query deep 41", deep(41) + "=1"),
                    ("query deep 99", deep(99) + "=1"), ("query deep 100", deep(100) + "=1"),
                    ("query lists 200", "a" + "[]" * 200 + "=1")):
        out.append(Case(f"GET {name}", f"{put}?{q}", who="user_p", accept=JSON))
    out += [
        Case("json bad xhr non-api", lambda s: f"/courses/{s['course']}/modules/1/collapse", method="POST",
             who="other_p", accept=JSON, headers={"Content-Type": "application/json", **XHR}, raw_body=b"{bad"),
    ]
    return out


SETS["bodies"] = bodies


def cookie(s):
    """`load_user`'s `session[:user_id]` starts a session when the request
    has no cookie: the test pseudonym header or a token (cp24). Seed with
    EXTRA_SEED=cookie_seed.rb."""
    me_path = "/api/v1/users/self"
    return [
        Case("api pseudonym header", me_path, who="user_p", accept=JSON),
        Case("api token", me_path, token="user", accept=JSON),
        Case("api anonymous", me_path, accept=JSON),
        Case("api pseudonym header 404", "/api/v1/courses/999999", who="user_p", accept=JSON),
        Case("page pseudonym header", lambda s: f"/courses/{s['course']}", who="user_p"),
        Case("api with a session cookie", me_path, accept=JSON, pre=[login("plain.user@example.com")]),
    ]


SETS["cookie"] = cookie
