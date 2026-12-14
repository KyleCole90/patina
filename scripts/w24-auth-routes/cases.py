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
SETS["all"] = lambda s: [c for k in list(SETS) if k not in ("isolation", "security", "token_scopes", "channels", "pages", "all", "gate4", "gate4b", "gate4c", "gate4d") for c in SETS[k](s)]


def signed_in(cases):
    # Drive the normal login flow. A test-only injected pseudonym skips
    # the request that established the session and its cookies.
    names = {"user": "plain.user", "sa_admin": "sa.admin", "limit": "at.limit",
             "ban": "ban.user", "token_other": "token.other"}
    for case in cases:
        if case.who in names:
            case.pre = [login(names[case.who] + "@example.com", root="ban" if case.who == "ban" else "root")]
            case.who = None
            if case.method != "GET":
                case.headers = {**case.headers, "X-CSRF-Token": "@jar"}
    return cases


def login_pages(s):
    out = []
    for root in ("root", "observer", "spanish", "french", "ldap", "indexed", "modern", "captcha", "mob2"):
        for mobile in (True, False):
            label = "mobile" if mobile else "desktop"
            out.append(Case(f"{root} {label}", "/login/canvas", root=root, write=True,
                            headers=IPHONE if mobile else {}))
    for root in ("root", "observer", "spanish", "modern", "captcha"):
        for mobile in (True, False):
            label = "mobile" if mobile else "desktop"
            out.append(Case(f"missing password {root} {label}", "/login/canvas", root=root, method="POST",
                            form={"pseudonym_session[unique_id]": "student@example.com"}, write=True,
                            headers=IPHONE if mobile else {}))
    return out + [
        Case("confirm no session", "/login/oauth2/confirm", write=True),
        Case("confirm signed in", "/login/oauth2/confirm", who="user", write=True),
        Case("confirm flash", "/login/canvas", pre=[Case("no session", "/login/oauth2/confirm")], write=True),
        Case("provider redirect", f"/accounts/{s['root']}/authentication_providers?canvas_login=1&authentication_provider=42&extra=bad", write=True),
        Case("encoded provider", f"/accounts/{s['root']}/authentication_providers?authentication_provider=a%20%26%20b", write=True),
        Case("nested provider", f"/accounts/{s['root']}/authentication_providers?authentication_provider%5B%5D=1", write=True),
        Case("directory", "/login/ldap", root="ldap", write=True),
        Case("directory mobile", "/login/ldap?id=42", root="ldap", headers=IPHONE, write=True),
        Case("missing directory", "/login/ldap", write=True),
        Case("missing xhr", "/login/ldap", headers=XHR, write=True),
        Case("missing text", "/login/ldap", accept="text/plain", write=True),
        Case("missing json", "/login/ldap", accept=JSON, write=True),
        Case("missing with login referer", "/login/ldap", headers={"Referer": "http://www.example.com/login"}, write=True),
        Case("id mobile", "/login/canvas?id=a%26b", headers=IPHONE, write=True),
        Case("signed in", "/login/canvas", headers=IPHONE, who="user", write=True),
        Case("site admin on another root", "/login/canvas", root="observer", who="sa_admin", write=True),
    ]


SETS["pages"] = lambda s: signed_in(login_pages(s))


def channel_errors(s):
    url = "/api/v1/users/self/communication_channels"
    reset = f"/api/v1/accounts/{s['root']}/bounced_communication_channels/reset"
    admin = "sa_admin"
    def create(label, form, **kw):
        return Case(label, url, method="POST", form=form, accept=JSON, write=True, **kw)
    def channel(kind, address):
        return {"communication_channel[type]": kind, "communication_channel[address]": address}
    return [
        create("no address", {"communication_channel[type]": "email"}, who="user"),
        create("empty address", channel("email", ""), who="user"),
        create("missing type", {"communication_channel[address]": "a@b.example"}, who="user"),
        create("empty type and address", channel("", ""), who="user"),
        create("unknown type", channel("fax", "a@b.example"), who="user"),
        create("duplicate", channel("email", "plain.user@example.com"), who="user"),
        create("non-hash string", {"communication_channel": "abc"}, who="user"),
        create("non-hash list", {"communication_channel[]": "abc"}, who="user"),
        create("logged out", channel("email", "test@example.com")),
        create("upper-case banned", channel("email", "me@BANNED.EXAMPLE"), root="ban", who="ban"),
        create("allowed subdomain", channel("email", "me@sub.banned.example"), root="ban", who="ban"),
        create("limit", channel("email", "test@example.com"), who="limit"),
        Case("web build login", "/communication_channels", method="POST", who="user", accept=JSON, headers=XHR,
             form={**channel("email", "another@example.com"), "build_pseudonym": "1"}, write=True),
        Case("web duplicate login", "/communication_channels", method="POST", who="user", accept=JSON, headers=XHR,
             form={**channel("email", "plain.user@example.com"), "build_pseudonym": "1"}, write=True),
        Case("web own list", f"/communication_channels?user_id={s['user']}", who="user", accept=JSON, write=True),
        Case("web other list", f"/communication_channels?user_id={s['other']}", who="user", write=True),
        Case("web destroy", "/communication_channels/0", method="DELETE", who="user", accept=JSON,
             form={"type": "email", "address": "PLAIN.USER@example.com"}, write=True),
        Case("web destroy other", "/communication_channels/0", method="DELETE", who="user", accept=JSON,
             form={"type": "email", "address": "other.user@example.com"}, write=True),
        Case("SIS pagination", "/api/v1/users/sis_user_id:space%20id/communication_channels", who="user", accept=JSON, write=True),
        Case("reset", reset, who=admin, method="POST", accept=JSON, form={}, write=True),
        Case("filtered reset", reset, who=admin, method="POST", accept=JSON, write=True,
             form={"pattern": "*@example.com", "path_type": "email", "order": "desc", "with_invalid_paths": "0",
                   "after": "2026-01-01", "before": "2026-12-01"}),
        Case("reset after", reset, who=admin, method="POST", accept=JSON, write=True,
             form={"after": "2026-02-01 12:00:00.123456789", "pattern": "foo: bar"}),
        Case("reset blank", reset, who=admin, method="POST", accept=JSON, write=True,
             form={"after": "", "pattern": "", "path_type": ""}),
        Case("reset refused", reset, who="user", method="POST", accept=JSON, form={"pattern": "*"}, write=True),
        Case("reset logged out", reset, method="POST", accept=JSON, form={"pattern": "*"}, write=True),
    ]


SETS["channels"] = lambda s: signed_in(channel_errors(s))


def token_scopes(s):
    def api(name, method, token, who="user", target="self"):
        path = f"/api/v1/users/{target}/tokens"
        if method == "PUT":
            path += f"/{s['active']}"
        return Case(name, path, who=who, method=method, json_body={"token": token}, accept=JSON, write=True)

    def activate(key, who="user", **attrs):
        path = f"/profile/tokens/{s[key]}/activate"
        return Case(f"activate {key} {who} {attrs.get('accept', 'html')}", path, who=who,
                    method="POST", form={}, write=True, **attrs)

    valid = {"purpose": "Reports", "scopes": ["url:GET|/api/v1/users"]}
    invalid = {"purpose": "Invalid", "scopes": ["wrong"]}
    return [
        api("scoped create", "POST", valid),
        api("invalid create", "POST", invalid),
        api("invalid purpose and scope", "POST", {**invalid, "purpose": ""}),
        api("scoped logged out", "POST", valid, who=None),
        api("scoped unauthorized", "POST", valid, who="token_other", target=s["owner"]),
        api("admin expiration", "POST", valid, who="sa_admin"),
        api("admin shorter", "POST", {**valid, "expires_at": "2026-12-11T01:02:03Z"}, who="sa_admin"),
        api("invalid param", "POST", 22),
        api("scoped update", "PUT", valid),
        api("invalid update", "PUT", invalid),
        api("clear scopes", "PUT", {"scopes": []}),
        api("ignore scalar", "PUT", {"scopes": "wrong", "purpose": "Updated"}),
        api("long purpose", "PUT", {"purpose": "x" * 256}),
        api("wrong param", "PUT", False),
        activate("active"), activate("pending"), activate("obsolete", accept=JSON),
        activate("pending", who=None), activate("pending", who=None, accept=JSON),
        activate("pending", who="token_other", accept=JSON),
    ]


SETS["token_scopes"] = lambda s: signed_in(token_scopes(s))


def security(s):
    out = [Case(key, f"/oauth/redirect_proxy?code=a%26b&state={s[key]}", write=True)
           for key in ("fragment", "no_query", "relative", "missing", "spaces", "unicode", "empty")]
    out.extend([
        Case("proxy logged in", f"/oauth/redirect_proxy?state={s['fragment']}", who="user", write=True),
        Case("proxy invalid state", "/oauth/redirect_proxy?state=bad", write=True),
        Case("default kid", "/api/lti/security/jwks", accept=JSON, write=True),
        Case("short timestamp", "/login/oauth2/jwks?rotation_check=1", accept=JSON, write=True),
        Case("malformed kid", "/internal/services/jwks?rotation_check=1", accept=JSON, write=True),
    ])
    return out


SETS["security"] = lambda s: signed_in(security(s))


# The Rust session policy intentionally rejects cross-tenant user cookies
# that OSS Rails accepts. Keep this discrepancy independently reproducible.
SETS["isolation"] = lambda s: signed_in([
    Case("other root", "/login/canvas", root="observer", who="user", write=True),
])


def debugging(s):
    def debug(name, provider, method, account="sso", who="sa_admin", **kw):
        path = f"/accounts/{s[account]}/authentication_providers/{s[provider]}/debugging"
        return Case(name, path, method=method, who=who, write=True, **kw)

    return [
        debug("cas html", "cas", "PUT"),
        debug("google html", "google", "PUT"),
        debug("oidc json", "oidc", "PUT", accept=JSON, headers=XHR),
        debug("child redirect", "cas", "GET", account="sub"),
        debug("denied", "cas", "GET", account="root", who="user"),
        debug("logged out", "cas", "GET", who=None),
        debug("denied json", "cas", "GET", who="user", accept=JSON, headers=XHR),
        debug("inactive", "cas", "GET"),
        debug("unsupported", "clever", "PUT"),
        debug("unsupported show", "clever", "GET"),
        debug("unsupported stop", "clever", "DELETE"),
        *[Case("sub " + name, f"/accounts/{s['sub']}/test_ldap_{name}", who="sa_admin", write=True)
          for name in ("connections", "binds", "searches", "logins")],
    ]


SETS["debugging"] = lambda s: signed_in(debugging(s))


def formats(s):
    return [
        Case("login json", "/login/canvas", accept="application/json", write=True),
        Case("login xhr json", "/login/canvas", accept=JSON, headers=XHR, write=True),
        Case("logout json", "/logout", who="user", accept="application/json", write=True),
        Case("logout xhr json", "/logout", who="user", accept=JSON, headers=XHR, write=True),
    ]


SETS["formats"] = lambda s: signed_in(formats(s))


def policy(s):
    def create(name, password, confirm=True, who="sa_admin", **params):
        attrs = {"unique_id": "policy@example.com", "password": password, **params}
        if confirm is not None:
            attrs["password_confirmation"] = password if confirm is True else confirm
        return Case(name, "/users/self/pseudonyms", method="POST", accept=JSON, write=True,
                    who=who, headers=XHR, form={f"pseudonym[{k}]": v for k, v in attrs.items()})

    return [
        create("repeat letters", "aaaaabbbb"),
        create("repeat unicode", "éééééabcd"),
        create("keyboard", "abqwert89"),
        create("reverse", "edcba1234"),
        create("multiple errors", "aaaaaedcba"),
        create("exact limit", "dcba1234"),
        create("no confirm", "dcba1234", None),
        create("wrong confirm", "dcba1234", "different"),
        create("empty confirm", "dcba1234", ""),
        create("invalid account", "dcba1234", account_id="invalid"),
        create("unauthorized", "qwert6789", who="user"),
        create("logged out", "qwert6789", who=None),
        *[Case(f"shape {v}", "/users/self/pseudonyms", method="POST", accept=JSON, write=True,
               who="sa_admin", headers=XHR, json_body={"pseudonym": v}) for v in (1, "x", ["x"])],
    ]


SETS["policy"] = lambda s: signed_in(policy(s))


SETS["logo"] = lambda s: [Case("login relative logo", "/login/canvas", write=True)]
SETS["missing_logo"] = lambda s: [Case("login missing logo", "/login/canvas", write=True)]




def w24_tokens(s):
    p = "/api/v1/users/self/user_generated_tokens"
    return [Case(f"user_generated_tokens per_page={n}", f"{p}?per_page={n}", who="user", accept=JSON)
            for n in ("0", "-1", "abc", "1")]


SETS["w24_tokens"] = lambda s: signed_in(w24_tokens(s))


def w24_accounts(s):
    out = []
    for p in ("/api/v1/accounts/999999/authentication_providers",
              "/api/v1/accounts/999999/authentication_providers/1",
              "/api/v1/accounts/999999/sso_settings",
              "/api/v1/accounts/999999/authentication_providers/1/debugging",
              "/api/v1/accounts/sis_account_id:nope/authentication_providers",
              "/api/v1/accounts/self/authentication_providers",
              "/accounts/999999/authentication_providers/1/debugging",
              "/accounts/self/authentication_providers/1/debugging",
              "/accounts/999999/authentication_providers/1/debugging.json"):
        out.append(Case(f"logged out {p}", p, accept=JSON))
        out.append(Case(f"logged out html {p}", p))
    return out


SETS["w24_accounts"] = w24_accounts


def w24_batch(s):
    me = login("plain.user@example.com")
    sa = login("sa.admin@example.com")
    csrf = {**XHR, "X-CSRF-Token": "@jar"}
    tok = "/login/oauth2/token"
    void = Case("login remember me", "/login/canvas", method="POST", write=True,
                form={"pseudonym_session[unique_id]": "void.user@example.com",
                      "pseudonym_session[password]": "password123", "pseudonym_session[remember_me]": "1"})
    later = {"X-Canvas-Test-Now": "2026-12-11T12:00:00.000000Z"}
    cc = lambda addr, **kw: {"communication_channel[type]": "email", "communication_channel[address]": addr, **kw}
    ps = lambda uid: {"pseudonym[unique_id]": uid, "pseudonym[password]": "dcba1234", "pseudonym[password_confirmation]": "dcba1234"}
    return [
        *[Case(f"discovery {r}", "/login", root=r) for r in ("dint", "dtrue", "dfloat", "dfalse")],
        login("bogus.mfa@example.com", root="mb"),
        login("mixed.mfa@example.com", root="mo"),
        login("mixed.mfa@example.com", root="mb"),
        login("terms.user@example.com", root="terms"),
        login("ＰLAIN.user@example.com "),
        login("plain@example.com"),
        login("plain�@example.com"),
        Case("login page voided remember me", "/login/canvas", pre=[void], headers=later, write=True),
        Case("login page voided remember me json", "/login/canvas", pre=[void], headers=later, accept=JSON, write=True),
        Case("oauth2 delete token expire_sessions", tok + "?expire_sessions=1", method="DELETE", token="plain", write=True, accept=JSON),
        Case("oauth2 delete token", tok, method="DELETE", token="plain", write=True, accept=JSON),
        Case("oauth2 delete session expire_sessions", tok + "?expire_sessions=1", method="DELETE", pre=[me], headers=csrf, write=True, accept=JSON),
        Case("ldap connection tests", lambda s: f"/accounts/{s['ldt']}/test_ldap_connections", who="sa_admin", accept=JSON),
        *[Case(f"auth providers page {r}", lambda s, r=r: f"/accounts/{s[r]}/authentication_providers", who="sa_admin", root=r, write=True)
          for r in ("saml_unset", "saml_int", "saml_sym", "saml_str")],
        Case("auth providers page github global", lambda s: f"/accounts/{s['root']}/authentication_providers", who="sa_admin", write=True),
        Case("cc build_pseudonym skip_confirmation", "/communication_channels", method="POST", pre=[sa], headers=csrf, write=True, accept=JSON,
             form=cc("w24.new@example.com", build_pseudonym="1", skip_confirmation="1")),
        Case("cc build_pseudonym fullwidth", "/communication_channels", method="POST", pre=[sa], headers=csrf, write=True, accept=JSON,
             form=cc("Ｗ24.new@example.com", build_pseudonym="1", skip_confirmation="1")),
        Case("cc build_pseudonym taken", "/communication_channels", method="POST", pre=[sa], headers=csrf, write=True, accept=JSON,
             form=cc("plain.user@example.com", build_pseudonym="1", skip_confirmation="1")),
        Case("cc build_pseudonym unconfirmed", "/communication_channels", method="POST", pre=[me], headers=csrf, write=True, accept=JSON,
             form=cc("w24.other@example.com", build_pseudonym="1")),
        Case("pseudonym create fullwidth", "/users/self/pseudonyms", method="POST", pre=[sa], headers=csrf, write=True, accept=JSON,
             form=ps("Ｗ24.Login@Example.com")),
        Case("pseudonym create prohibited", "/users/self/pseudonyms", method="POST", pre=[sa], headers=csrf, write=True, accept=JSON,
             form=ps("w24@example.com")),
        Case("pseudonym create deleted root", "/users/self/pseudonyms", method="POST", pre=[sa], headers=csrf, write=True, accept=JSON,
             form={**ps("w24.deleted@example.com"), "pseudonym[account_id]": str(s.get("delroot"))}),
        Case("forgot password fullwidth", "/forgot_password", method="POST", write=True, accept=JSON, headers=XHR,
             form={"pseudonym_session[unique_id_forgot]": "ＰLAIN.user@example.com"}),
    ]


SETS["w24_batch"] = w24_batch


def totp(secret="JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP", at=1796904000):
    """ROTP's code at the frozen test clock (2026-12-10T12:00:00Z)."""
    import base64, hashlib, hmac, struct
    key = base64.b32decode(secret)
    h = hmac.new(key, struct.pack(">Q", at // 30), hashlib.sha1).digest()
    o = h[-1] & 15
    return "%06d" % ((struct.unpack(">I", h[o:o + 4])[0] & 0x7fffffff) % 1000000)


def page_secret(body):
    import re
    m = re.search(r'otp-login__secret-key">([A-Z2-7]{32})<', body)
    return totp(m.group(1)) if m else "nope"


def w24_otp(s):
    csrf = {"X-CSRF-Token": "@jar"}
    li = lambda u, root="otpo": login(f"{u}@example.com", root=root)
    verify = lambda code, **kw: {"otp_login[verification_code]": code, **kw}
    post = lambda name, form, pre, **kw: Case(name, "/login/otp", method="POST", root=kw.pop("root", "otpo"), pre=pre, headers={**csrf, **kw.pop("headers", {})}, write=True, form=form, **kw)
    app, cfg = li("otp.app"), li("otp.cfg", "otpr")
    cfg_page = Case("cfg page", "/login/otp", root="otpr")
    return [
        Case("logged out /login/otp", "/login/otp", root="otpo"),
        Case("logged out /login/otp.json", "/login/otp.json", root="otpo", accept=JSON),
        Case("app page", "/login/otp", root="otpo", pre=[app], write=True),
        Case("app json", "/login/otp.json", root="otpo", pre=[app], write=True, accept=JSON),
        Case("app accept json", "/login/otp", root="otpo", pre=[app], write=True, accept=JSON),
        post("app wrong code", verify("000000"), [app]),
        post("app wrong code json", verify("000000"), [app], accept=JSON, headers=XHR),
        post("app code", verify(totp()), [app]),
        post("app code spaced json", verify(totp()[:3] + " " + totp()[3:]), [app], accept=JSON, headers=XHR),
        post("app code remember", verify(totp(), **{"otp_login[remember_me]": "1"}), [app]),
        post("app backup code", lambda s, _: verify(s["otp_backup"]), [app]),
        post("app code reused", verify(totp()), [app, post("first", verify(totp()), [])]),
        post("app no otp_login", {"x": "1"}, [app]),
        post("app otp_login string", {"otp_login": "x"}, [app]),
        Case("app remembered login", "/login/canvas", method="POST", root="otpo", write=True,
             pre=[app, post("remember", verify(totp(), **{"otp_login[remember_me]": "1"}), []), Case("out", "/logout", method="DELETE", root="otpo", headers=csrf)],
             form={"pseudonym_session[unique_id]": "otp.app@example.com", "pseudonym_session[password]": "password123"}),
        Case("app pending xhr", "/courses", root="otpo", pre=[app], write=True, headers=XHR),
        Case("app pending xhr with flash", "/courses", root="otpo", write=True, headers=XHR,
             pre=[app, post("bad", verify("000000"), [])]),
        Case("app pending xhr with flash, then page", "/login/otp", root="otpo", write=True,
             pre=[app, post("bad", verify("000000"), []), Case("xhr", "/courses", root="otpo", headers=XHR)]),
        Case("sms page", "/login/otp", root="otpo", pre=[li("otp.sms")], write=True),
        Case("intl page", "/login/otp", root="otpo", pre=[li("otp.intl")], write=True),
        Case("mail page", "/login/otp", root="otpo", pre=[li("otp.mail")], write=True),
        Case("sms json", "/login/otp.json", root="otpo", pre=[li("otp.sms")], write=True, accept=JSON),
        Case("cfg page", "/login/otp", root="otpr", pre=[cfg], write=True),
        Case("cfg json", "/login/otp.json", root="otpr", pre=[cfg], write=True, accept=JSON),
        Case("cfg page twice", "/login/otp", root="otpr", pre=[cfg, cfg_page], write=True),
        post("cfg code", lambda s, body: verify(page_secret(body)), [cfg, cfg_page], root="otpr"),
        post("cfg code json", lambda s, body: verify(page_secret(body)), [cfg, cfg_page], root="otpr", accept=JSON, headers=XHR),
        post("cfg wrong code", verify("000000"), [cfg, cfg_page], root="otpr"),
        Case("sms not configuring", "/login/otp/sms", method="POST", root="otpo", pre=[app], headers=csrf, write=True, form={"x": "1"}),
        Case("sms configuring phone", "/login/otp/sms", method="POST", root="otpr", pre=[cfg, cfg_page], headers=csrf, write=True,
             form={"otp_login[phone_number]": "(555) 222-3333"}),
        Case("sms configuring blank phone", "/login/otp/sms", method="POST", root="otpr", pre=[cfg, cfg_page], headers=csrf, write=True,
             form={"otp_login[phone_number]": "abc"}),
        Case("sms configuring bad cc", "/login/otp/sms", method="POST", root="otpr", pre=[cfg, cfg_page], headers=csrf, write=True,
             form={"otp_login[otp_communication_channel_id]": "999999"}),
        Case("sms configuring nothing", "/login/otp/sms", method="POST", root="otpr", pre=[cfg, cfg_page], headers=csrf, write=True,
             form={"x": "1"}),
        Case("otp logged out post", "/login/otp", method="POST", root="otpo", write=True, form=verify("1")),
    ]


SETS["w24_otp"] = w24_otp


def w24_oidc(s):
    import re, urllib.parse

    def callback(scenario, **extra):
        def path(s, body):
            m = re.search(r'^Location: (\S+)', body, re.M)
            q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(m.group(1)).query)) if m else {}
            args = {"code": f"{scenario}~{q.get('nonce', '')}", "state": q.get("state", ""), **extra}
            return "/login/oauth2/callback?" + urllib.parse.urlencode(args)
        return path

    def cb(name, scenario, root="oroot", **kw):
        return Case(name, callback(scenario), root=root, write=True, pre=[Case("new", "/login/openid_connect", root=root)], **kw)

    out = [cb(f"oidc {sc}", sc) for sc in [
        "ok", "sid", "rd_login", "rd_ext", "unknown", "nosub", "upper", "mfa", "gone", "susp",
        "badaud", "audarr", "audarr_bad", "badiss", "badnonce", "missing", "missing1", "none", "rs",
        "badsig", "expired", "err400", "err500text", "empty", "text200", "notoken", "garbage", "noid"]]
    out += [cb(f"oidc post {sc}", sc, root="proot") for sc in ["ok", "unknown", "nosub", "err400"]]
    out += [cb(f"oidc userinfo {sc}", sc, root="uroot") for sc in ["ok", "uinfo_other", "uinfo_500"]]
    # cp24: JIT goes to Rails unless the token endpoint can't be reached
    out += [cb("oidc jit unknown", "unknown", root="jroot"), cb("oidc jit unreachable", "ok", root="droot")]
    out += [
        Case("oidc ok then /courses", "/courses", root="oroot", pre=[Case("new", "/login/openid_connect", root="oroot"), Case("cb", callback("ok"), root="oroot")], write=True),
        Case("oidc sid then /courses", "/courses", root="oroot", pre=[Case("new", "/login/openid_connect", root="oroot"), Case("cb", callback("sid"), root="oroot")], write=True),
        Case("oidc unknown then /login", "/login", root="oroot", pre=[Case("new", "/login/openid_connect", root="oroot"), Case("cb", callback("unknown"), root="oroot")], write=True),
        Case("oidc mfa then otp", "/login/otp", root="oroot", pre=[Case("new", "/login/openid_connect", root="oroot"), Case("cb", callback("mfa"), root="oroot")], write=True),
    ]
    return out


SETS["w24_oidc"] = w24_oidc


def w24_cas(s):
    scenarios = ["ok", "spaced", "unattached", "other", "unknown", "gone", "nouser", "fail", "blank", "garbage",
                 "noroot", "v1yes", "v1no", "err500", "s422", "s404"]
    out = [Case(f"cas {sc}", f"/login/cas?ticket={sc}~1", root="croot", write=True) for sc in scenarios]
    out += [
        Case("cas by id ok", lambda s: f"/login/cas/{s['caac']}?ticket=ok~2", root="croot", write=True),
        Case("cas ok then /courses", "/courses", root="croot", write=True, pre=[Case("cb", "/login/cas?ticket=ok~3", root="croot")]),
        Case("cas unknown then /login", "/login", root="croot", write=True, pre=[Case("cb", "/login/cas?ticket=unknown~4", root="croot")]),
        Case("cas fail then /login", "/login", root="croot", write=True, pre=[Case("cb", "/login/cas?ticket=fail~5", root="croot")]),
        Case("cas refused", "/login/cas?ticket=ok~6", root="droot", write=True),
    ]
    return out


SETS["w24_cas"] = w24_cas
