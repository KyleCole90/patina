"""Gate 1 cases for w22-auth. A case's `pre` steps run first on the same
server, carrying cookies; only the last response is compared."""
from dataclasses import dataclass, field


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
    write: bool = False
    rows: object = None
    root: str = "root"
    pre: list = field(default_factory=list)
    drop: list = field(default_factory=list)


OFFICE = {"User-Agent": "Mozilla/4.0 (compatible; ms-office; MSOffice 16)"}
WORD = {"User-Agent": "Microsoft Office Word/16.0 (Windows NT 10.0)"}
NOT_OFFICE = {"User-Agent": "Microsoft Office Word/sixteen"}
IPHONE = {"User-Agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)"}
ANDROID = {"User-Agent": "Mozilla/5.0 (Linux; Android 14; Pixel 8) Mobile"}
FILES = {"X-Canvas-Test-Host": "files.example.com"}


def ms_office(s):
    out = []
    for ua_name, ua in (("ms-office", OFFICE), ("Word/16.0", WORD), ("Word/sixteen", NOT_OFFICE)):
        out += [
            Case(f"{ua_name} /login/cas", "/login/cas", root="sso", headers=ua),
            Case(f"{ua_name} /login/openid_connect", "/login/openid_connect", root="sso", headers=ua),
            Case(f"{ua_name} /login/google/:id", lambda s: f"/login/google/{s['google']}", root="sso", headers=ua),
            Case(f"{ua_name} /login/microsoft/:id", lambda s: f"/login/microsoft/{s['microsoft']}", root="sso", headers=ua),
            Case(f"{ua_name} /login/clever/:id", lambda s: f"/login/clever/{s['clever']}", root="sso", headers=ua),
            Case(f"{ua_name} /login/canvas", "/login/canvas", headers=ua),
            Case(f"{ua_name} /courses logged out", "/courses", headers=ua),
            Case(f"{ua_name} /profile/settings logged out", "/profile/settings", headers=ua),
        ]
    out += [
        Case("ms-office /login/canvas on a root without canvas", "/login/canvas", root="disco", headers=OFFICE),
        Case("iphone /login/canvas", "/login/canvas", headers=IPHONE),
        Case("mobile=1 /login/canvas", "/login/canvas?mobile=1"),
        Case("android /login/canvas, login_hint", "/login/canvas?login_hint=a%22b%40example.com", headers=ANDROID),
        Case("iphone /login/canvas in the sso root", "/login/canvas", root="sso", headers=IPHONE),
        Case("iphone /login/canvas, self-registration", "/login/canvas", root="mob", headers=IPHONE),
        Case("iphone /login/canvas, canvas_login=1", "/login/canvas?canvas_login=1", root="mob", headers=IPHONE),
        Case("iphone /login/canvas, delegated first", "/login/canvas", root="mob2", headers=IPHONE),
        Case("iphone /login/canvas with a flash", "/login/canvas", headers=IPHONE, write=True,
             pre=[Case("bad", "/login/canvas", method="POST", form={"pseudonym_session[unique_id]": "x@example.com", "pseudonym_session[password]": "nope"})]),
        Case("iphone /login/canvas logged in", "/login/canvas", headers=IPHONE, pre=[login("plain.user@example.com")]),
    ]
    return out


def files_domain(s):
    return [
        Case("files host /login/canvas", "/login/canvas", headers=FILES),
        Case("files host /login/cas", "/login/cas", root="sso", headers=FILES),
        Case("files host /login/openid_connect", "/login/openid_connect", root="sso", headers=FILES),
    ]


def oauth2_params(s):
    out = []
    for kind in ("google", "microsoft", "clever"):
        p = lambda s, kind=kind: f"/login/{kind}/{s[kind]}?login_hint=a%40b.c&force_login=1"
        out.append(Case(f"{kind} login_hint force_login", p, root="sso"))
    out.append(Case("oidc login_hint force_login", "/login/openid_connect?login_hint=a%40b.c&force_login=1", root="sso"))
    out.append(Case("cas force_login", "/login/cas?force_login=1", root="sso"))
    for kind in ("google", "microsoft", "clever"):
        out.append(Case(f"GET /login/{kind}", f"/login/{kind}", root="sso"))
    for kind in ("google", "microsoft"):
        out.append(Case(f"POST /login/{kind}", f"/login/{kind}", root="sso", method="POST", form={"login_hint": "x"}))
    out.append(Case("GET /login/google on a root without google", "/login/google"))
    return out


def logout_flag(s):
    out_ = Case("logout", "/logout", who="fl", method="DELETE", root="flagged")
    out_plain = Case("logout", "/logout", who="sso", method="DELETE", root="sso")
    return [
        Case("logout flagged", "/logout", who="fl", method="DELETE", root="flagged", write=True),
        Case("logout not flagged", "/logout", who="sso", method="DELETE", root="sso", write=True),
        Case("cas after flagged logout", "/login/cas", root="flagged", pre=[out_], write=True),
        Case("oidc after flagged logout", "/login/openid_connect", root="flagged", pre=[out_], write=True),
        Case("cas after logout", "/login/cas", root="sso", pre=[out_plain], write=True),
        Case("oidc after logout", "/login/openid_connect", root="sso", pre=[out_plain], write=True),
        Case("cas twice after flagged logout", "/login/cas", root="flagged",
             pre=[out_, Case("cas", "/login/cas", root="flagged")], write=True),
    ]


def delegated(s):
    err = lambda root: Case("callback error", "/login/oauth2/callback?error_description=Bad%20%3Cb%3Ething%3C%2Fb%3E", root=root)
    return [
        Case("callback error_description", "/login/oauth2/callback?error_description=nope", root="sso"),
        Case("/login after delegated error", "/login", root="sso", pre=[err("sso")]),
        Case("/login twice after delegated error", "/login", root="sso", pre=[err("sso"), Case("l", "/login", root="sso")]),
        Case("/login/canvas after delegated error", "/login/canvas", root="sso", pre=[err("sso")]),
        Case("/courses after delegated error", "/courses", root="sso", pre=[err("sso")]),
        Case("discovery after delegated error (query)", "/login", root="disco", pre=[err("disco")]),
        Case("discovery after delegated error (no query)", "/login", root="disco2", pre=[err("disco2")]),
        Case("discovery plain", "/login", root="disco"),
        Case("callback nonce without a session", lambda s: f"/login/oauth2/callback?code=c&state={s['nonce_state']}", root="sso", write=True),
        Case("callback nonce mismatch", lambda s: f"/login/oauth2/callback?code=c&state={s['nonce_state']}", root="sso", write=True,
             pre=[Case("n", "/login/openid_connect", root="sso")]),
        Case("callback bad state jwt", "/login/oauth2/callback?code=c&state=garbage", root="sso", write=True),
        Case("callback numeric nonce", lambda s: f"/login/oauth2/callback?code=c&state={s['nonce_num_state']}", root="sso", write=True,
             pre=[Case("n", "/login/openid_connect", root="sso")]),
        Case("callback blank nonce", lambda s: f"/login/oauth2/callback?code=c&state={s['nonce_blank_state']}", root="sso", write=True),
    ]


def login(uid, root="root", **kw):
    return Case(f"login {uid}", "/login/canvas", method="POST", root=root, write=True,
                form={"pseudonym_session[unique_id]": uid, "pseudonym_session[password]": "password123"}, **kw)


JSON = "application/json, text/javascript, */*; q=0.01"
XHR = {"X-Requested-With": "XMLHttpRequest"}
HTTPS = {"X-Forwarded-Proto": "https"}


def wrong_account(s):
    return [
        login("sa.plain@example.com"),
        login("sa.admin@example.com"),
        login("sa.plain@example.com", accept=JSON),
        login("sa.plain@example.com", accept=JSON, headers=XHR),
        Case("/courses after sa.admin login", "/courses", pre=[login("sa.admin@example.com")], write=True),
        Case("/ after sa.plain login", "/?cross_domain_login=www.example.com", pre=[login("sa.plain@example.com")], write=True),
        login("plain.user@example.com"),
    ]


def mfa(s):
    return [
        login("mfa.admin@example.com", root="mfa"),
        login("mfa.plain@example.com", root="mfa"),
        Case("/login/otp after mfa.admin login", "/login/otp", root="mfa", pre=[login("mfa.admin@example.com", root="mfa")], write=True),
        Case("/courses pending otp after a bad code", "/courses", root="mfa", write=True,
             pre=[login("mfa.admin@example.com", root="mfa"), Case("otp", "/login/otp", root="mfa"),
                  Case("bad code", "/login/otp", root="mfa", method="POST", form={"otp_login[verification_code]": "000000"})]),
        Case("xhr pending otp after a bad code", "/courses", root="mfa", write=True, headers=XHR,
             pre=[login("mfa.admin@example.com", root="mfa"), Case("otp", "/login/otp", root="mfa"),
                  Case("bad code", "/login/otp", root="mfa", method="POST", form={"otp_login[verification_code]": "000000"})]),
    ]


def otp(s):
    ck = lambda v: {"Cookie": f"canvas_otp_remember_me={v}"}
    return [
        login("otp.user@example.com"),
        login("otp.user@example.com", headers=ck(s["otp_cookie"])),
        login("otp.user@example.com", headers=ck(s["otp_cookie_other_ip"])),
        login("otp.user@example.com", headers=ck("garbage")),
    ]


def remember_me(s):
    rem = login("plain.user@example.com")
    rem.form["pseudonym_session[remember_me]"] = "1"
    # `pseudonym_credentials` is a secure cookie: Rails writes it over https only
    rem.headers = dict(HTTPS)
    # a web page logs in by the remember-me cookie, marking the new session
    back = Case("by cookie", "/profile/settings", headers=HTTPS, drop=["_normandy_session", "_csrf_token"])
    pre = [rem, back]
    return [
        rem,
        Case("/profile/settings by remember-me", "/profile/settings", pre=[rem], write=True, headers=HTTPS, drop=["_normandy_session", "_csrf_token"]),
        Case("tokens list by remember-me", "/api/v1/users/self/user_generated_tokens", pre=pre, write=True, accept=JSON, headers=HTTPS),
        Case("tokens create by remember-me", "/api/v1/users/self/tokens", method="POST", pre=pre, write=True,
             accept=JSON, form={"token[purpose]": "x"}, headers={**HTTPS, "Referer": "https://www.example.com/profile/settings"}),
        Case("tokens create by remember-me, no referer", "/api/v1/users/self/tokens", method="POST", pre=pre, write=True,
             accept=JSON, form={"token[purpose]": "x"}, headers=HTTPS),
        Case("tokens show missing by remember-me", "/api/v1/users/self/tokens/999999", pre=pre, write=True, accept=JSON, headers=HTTPS),
        Case("tokens list by session", "/api/v1/users/self/user_generated_tokens", pre=[rem], write=True, accept=JSON, headers=HTTPS),
        Case("tokens create, string token", "/api/v1/users/self/tokens", method="POST", pre=[rem], write=True,
             accept=JSON, form={"token": "abc"}, headers=HTTPS),
        Case("tokens create, array token", "/api/v1/users/self/tokens", method="POST", pre=[rem], write=True,
             accept=JSON, form={"token[]": "abc"}, headers=HTTPS),
        Case("/login after tokens redirect", "/login", write=True, headers=HTTPS,
             pre=pre + [Case("t", "/api/v1/users/self/user_generated_tokens", accept=JSON, headers=HTTPS)]),
    ]


def pseudonyms(s):
    adm = login("sa.admin@example.com")
    mk = lambda name, form, **kw: Case(name, "/users/self/pseudonyms", method="POST", pre=[adm], write=True,
                                       accept=JSON, form=form, headers=dict(XHR), **kw)
    return [
        mk("pseudonym create with a flash", {"pseudonym[unique_id]": "new1@example.com"}),
        mk("pseudonym create in the sso root", {"pseudonym[unique_id]": "new2@example.com", "pseudonym[account_id]": str(s["sso"])}),
        mk("pseudonym create in a missing root", {"pseudonym[unique_id]": "new3@example.com", "pseudonym[account_id]": "999999"}),
        mk("pseudonym create without params", {"x": "1"}),
        Case("pseudonym create without params, no flash", "/users/self/pseudonyms", method="POST", write=True,
             pre=[adm, Case("sweep", "/profile/settings")], accept=JSON, form={"x": "1"}, headers=dict(XHR)),
        Case("pseudonym update with a flash", lambda s: f"/users/self/pseudonyms/{s['sa_admin_p']}", method="PUT", pre=[adm],
             write=True, accept=JSON, headers=XHR, form={"pseudonym[sis_user_id]": "sis9"}),
        Case("pseudonym create HTML duplicate", "/users/self/pseudonyms", method="POST", pre=[adm], write=True,
             form={"pseudonym[unique_id]": "sa.admin@example.com"}),
        Case("pseudonym create HTML taken", "/users/self/pseudonyms", method="POST", pre=[adm], write=True,
             form={"pseudonym[unique_id]": "plain.user@example.com"}),
        Case("pseudonym create, browser-like Accept", "/users/self/pseudonyms", method="POST", pre=[adm], write=True,
             accept=JSON, form={"pseudonym[unique_id]": "new5@example.com"}),
        Case("/courses after pseudonym create", "/courses", pre=[adm, mk("c", {"pseudonym[unique_id]": "new4@example.com"})], write=True),
    ]


def logout_pages(s):
    dlogin = login("disco.user@example.com", root="disco")
    dout = Case("logout", "/logout", method="DELETE", root="disco")
    plogin = login("plain.user@example.com")
    forgery = {"X-Canvas-Test-Forgery": "1"}
    return [
        Case("logout_landing after logout", "/logout", root="disco", pre=[dlogin, dout], write=True),
        Case("logout_landing twice", "/logout", root="disco", pre=[dlogin, dout, Case("l", "/logout", root="disco")], write=True),
        Case("logout_landing logged out, no flash", "/logout", root="disco"),
        Case("logout_confirm", "/logout", pre=[plogin], write=True),
        Case("logout_confirm with a flash", "/logout", pre=[login("sa.admin@example.com")], write=True),
        Case("logout without a CSRF token", "/logout", method="DELETE", pre=[plogin], write=True, headers=forgery),
        Case("logout with a CSRF header", "/logout", method="DELETE", pre=[plogin], write=True,
             headers={**forgery, "X-CSRF-Token": "@jar"}),
    ]



def comm_channels(s):
    me = login("plain.user@example.com")
    ban = login("ban.user@example.com", root="ban")
    csrf = {**XHR, "X-CSRF-Token": "@jar"}
    url = "/api/v1/users/self/communication_channels"
    cc = lambda addr: {"communication_channel[type]": "email", "communication_channel[address]": addr}
    return [
        Case("cc create invalid address", url, method="POST", pre=[me], write=True, accept=JSON, headers=csrf, form=cc("not an email")),
        Case("cc create two @", url, method="POST", pre=[me], write=True, accept=JSON, headers=csrf, form=cc("a@b@c.example")),
        Case("cc create valid", url, method="POST", pre=[me], write=True, accept=JSON, headers=csrf, form=cc("new.cc@example.com")),
        Case("cc create without the param", url, method="POST", pre=[me], write=True, accept=JSON, headers=csrf, form={"x": "1"}),
        Case("cc create banned domain", url, method="POST", root="ban", pre=[ban], write=True, accept=JSON, headers=csrf,
             form=cc("x@banned.example")),
        Case("cc create in a banning root, other domain", url, method="POST", root="ban", pre=[ban], write=True, accept=JSON,
             headers=csrf, form=cc("x@fine.example")),
    ]

SETS = {
    "ms_office": ms_office,
    "files_domain": files_domain,
    "oauth2_params": oauth2_params,
    "logout_flag": logout_flag,
    "delegated": delegated,
    "wrong_account": wrong_account,
    "mfa": mfa,
    "otp": otp,
    "remember_me": remember_me,
    "pseudonyms": pseudonyms,
    "comm_channels": comm_channels,
    "logout_pages": logout_pages,
}
SETS["gate4"] = lambda s: ms_office(s) + remember_me(s)
SETS["gate4b"] = lambda s: delegated(s) + logout_pages(s)
SETS["gate4c"] = lambda s: ms_office(s) + delegated(s)
SETS["gate4d"] = lambda s: comm_channels(s) + remember_me(s)
SETS["all"] = lambda s: [c for k in list(SETS) if k not in ("all", "gate4", "gate4b", "gate4c", "gate4d") for c in SETS[k](s)]
