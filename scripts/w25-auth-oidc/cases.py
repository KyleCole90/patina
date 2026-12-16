"""Gate 1 cases for w25-auth-oidc (OIDC, CAS, OTP, pseudonyms). A case's
`pre` steps run first on the same server, carrying cookies; only the last
response is compared. The fake IdP is w25-idp-4 (idp.py)."""
import re
import urllib.parse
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
    raw_body: bytes = None
    write: bool = False
    rows: object = None
    root: str = "root"
    pre: list = field(default_factory=list)
    drop: list = field(default_factory=list)
    redis: object = None


JSON = "application/json, text/javascript, */*; q=0.01"
XHR = {"X-Requested-With": "XMLHttpRequest"}
ES = {"Accept-Language": "es"}


def login(uid, root="root", **kw):
    return Case(f"login {uid}", "/login/canvas", method="POST", root=root, write=True,
                form={"pseudonym_session[unique_id]": uid, "pseudonym_session[password]": "password123"}, **kw)


def callback(scenario, **extra):
    """The callback for the authorize redirect the previous step got."""
    def path(s, body):
        m = re.search(r'^Location: (\S+)', body, re.M)
        q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(m.group(1)).query)) if m else {}
        args = {"code": f"{scenario}~{q.get('nonce', '')}", "state": q.get("state", ""), **extra}
        return "/login/oauth2/callback?" + urllib.parse.urlencode(args)
    return path


def DEBUG(s):
    return [["SET", f"auth_provider_debugging/{s['dbroot_gid']}/debugging", "Waiting for attempted login"]]


def new(root, path="/login/openid_connect", **kw):
    return Case("new", path, root=root, **kw)


def cb(name, scenario, root="oroot", pre_path="/login/openid_connect", headers=None, extra=None, **kw):
    return Case(name, callback(scenario, **(extra or {})), root=root, write=True,
                pre=[new(root, pre_path, headers=headers or {})], headers=headers or {}, **kw)


def w24_oidc(s):
    out = [cb(f"oidc {sc}", sc) for sc in [
        "ok", "sid", "rd_login", "rd_ext", "unknown", "nosub", "upper", "mfa", "gone", "susp",
        "badaud", "audarr", "audarr_bad", "badiss", "badnonce", "missing", "missing1", "none", "rs",
        "badsig", "expired", "err400", "err500text", "empty", "text200", "notoken", "garbage", "noid"]]
    out += [cb(f"oidc post {sc}", sc, root="proot") for sc in ["ok", "unknown", "nosub", "err400"]]
    out += [cb(f"oidc userinfo {sc}", sc, root="uroot") for sc in ["ok", "uinfo_other", "uinfo_500"]]
    out += [cb("oidc jit unreachable", "ok", root="droot")]
    out += [
        Case("oidc ok then /courses", "/courses", root="oroot", pre=[new("oroot"), Case("cb", callback("ok"), root="oroot")], write=True),
        Case("oidc sid then /courses", "/courses", root="oroot", pre=[new("oroot"), Case("cb", callback("sid"), root="oroot")], write=True),
        Case("oidc unknown then /login", "/login", root="oroot", pre=[new("oroot"), Case("cb", callback("unknown"), root="oroot")], write=True),
        Case("oidc mfa then otp", "/login/otp", root="oroot", pre=[new("oroot"), Case("cb", callback("mfa"), root="oroot")], write=True),
    ]
    return out


def w24_cas(s):
    scenarios = ["ok", "spaced", "unattached", "other", "unknown", "gone", "nouser", "fail", "blank", "garbage",
                 "noroot", "v1yes", "v1no", "err500", "s422", "s404"]
    out = [Case(f"cas {sc}", f"/login/cas?ticket={sc}~1", root="croot", write=True) for sc in scenarios]
    out += [
        Case("cas by id ok", lambda s: f"/login/cas/{s['caac']}?ticket=ok~2", root="croot", write=True),
        Case("cas ok then /courses", "/courses", root="croot", write=True, pre=[Case("cb", "/login/cas?ticket=ok~3", root="croot")]),
        Case("cas unknown then /login", "/login", root="croot", write=True, pre=[Case("cb", "/login/cas?ticket=unknown~4", root="croot")]),
        Case("cas fail then /login", "/login", root="croot", write=True, pre=[Case("cb", "/login/cas?ticket=fail~5", root="croot")]),
        Case("cas refused", "/login/cas?ticket=ok~6", root="cdroot", write=True),
    ]
    return out


def oidc_edges(s):
    """wave 25: `new` and callback shapes that fell back before."""
    out = [
        # new: params of other shapes
        Case("new target_link_uri hash", "/login/openid_connect?target_link_uri[a]=b", root="oroot", write=True),
        Case("new target_link_uri list", "/login/openid_connect?target_link_uri[]=/courses", root="oroot", write=True),
        Case("new target_link_uri odd chars", "/login/openid_connect?target_link_uri=/courses%7Cx", root="oroot", write=True),
        Case("new target_link_uri spaces", "/login/openid_connect?target_link_uri=/courses%20x", root="oroot", write=True),
        Case("new target_link_uri default host", "/login/openid_connect?target_link_uri=http://localhost/courses", root="oroot", write=True),
        Case("new target_link_uri https same host", "/login/openid_connect?target_link_uri=https://www.example.com/x", root="oroot", write=True),
        Case("new target_link_uri mailto", "/login/openid_connect?target_link_uri=mailto:a@b.c", root="oroot", write=True),
        Case("new iss list", lambda s: "/login/openid_connect?iss[]=nope&iss[]=" + urllib.parse.quote("http://w25-idp-4:8080"), root="oroot", write=True),
        Case("new iss hash", "/login/openid_connect?iss[a]=b", root="oroot", write=True),
        Case("new iss unknown", "/login/openid_connect?iss=nope", root="oroot", write=True),
        Case("new iss unknown with return_to", "/login/openid_connect?iss=nope&target_link_uri=/courses", root="oroot", write=True),
        Case("new id shape", "/login/openid_connect/12abc", root="oroot", write=True),
        Case("new id letters", "/login/openid_connect/abc", root="oroot", write=True),
        Case("new id query", lambda s: f"/login/openid_connect?id={s['oaac']}", root="oroot", write=True),
        Case("new id query hash", "/login/openid_connect?id[a]=1", root="oroot", write=True),
        Case("new login_hint list", "/login/openid_connect?login_hint[]=a", root="oroot", write=True),
        Case("new login_hint", "/login/openid_connect?login_hint=a%20b", root="oroot", write=True),
        Case("new force_login hash", "/login/openid_connect?force_login[a]=1", root="oroot", write=True),
        Case("new force_login true", "/login/openid_connect?force_login=TRUE", root="oroot", write=True),
        Case("new json body", "/login/openid_connect", method="POST", root="oroot", write=True,
             json_body={"login_hint": None, "target_link_uri": 5, "force_login": True}),
        Case("new no client_id", "/login/openid_connect", root="ncroot", write=True),
        Case("new authorize_url query", "/login/openid_connect", root="qroot", write=True),
        Case("new authorize_url port 80", "/login/openid_connect", root="p80root", write=True),
        Case("new authorize_url relative", "/login/openid_connect", root="relroot", write=True),
        Case("new authorize_url spaces", "/login/openid_connect", root="badroot", write=True),
        Case("new twice", "/login/openid_connect", root="oroot", write=True, pre=[new("oroot")]),
        Case("new es", "/login/openid_connect", root="oroot", write=True, headers=ES),
        # callback: validate_request shapes
        Case("cb error_description markup", "/login/oauth2/callback?error_description=%3Cb%3Ex%3C/b%3E%20%26%20y", root="oroot", write=True),
        Case("cb error_description hash", "/login/oauth2/callback?error_description[a]=b", root="oroot", write=True),
        Case("cb error_description es", "/login/oauth2/callback?state=x", root="oroot", write=True, headers=ES),
        Case("cb state hash", "/login/oauth2/callback?state[a]=b&code=c", root="oroot", write=True),
        Case("cb code list", "/login/oauth2/callback?state=x&code[]=c", root="oroot", write=True),
        Case("cb no state es", "/login/oauth2/callback?code=c", root="oroot", write=True, headers=ES),
        Case("cb bad state es", "/login/oauth2/callback?code=c&state=x", root="oroot", write=True, headers=ES),
        Case("cb no session nonce", lambda s: f"/login/oauth2/callback?code=c&state={s['o_state']}", root="oroot", write=True),
        cb("oidc es unknown", "unknown", headers=ES),
        cb("oidc es missing", "missing", headers=ES),
        cb("oidc es err400", "err400", headers=ES),
        cb("oidc rd default host", "rd_default"),
        cb("oidc rd default host other root", "rd_default", root="proot"),
        cb("oidc sub list", "sublist"),
        cb("oidc sub number", "subnum"),
        cb("oidc sid number", "sidnum"),
        cb("oidc auth method other", "ok", root="amroot"),
        cb("oidc retries err", "err400", root="rtroot"),
        cb("oidc cutoff", "ok", root="toroot"),
        cb("oidc debugging ok", "ok", root="dbroot", redis=DEBUG),
        cb("oidc debugging bad", "badaud", root="dbroot", redis=DEBUG),
        cb("oidc debugging err400", "err400", root="dbroot", redis=DEBUG),
        Case("oidc debugging new", "/login/openid_connect", root="dbroot", write=True, redis=DEBUG),
        cb("oidc jwks rs ok", "rs_ok", root="jwroot"),
        cb("oidc jwks rs badsig", "rs_bad", root="jwroot"),
        cb("oidc jwks no kid", "rs_nokid", root="jwroot"),
        cb("oidc jwks es ok", "es_ok", root="jwroot"),
        cb("oidc jwks uri refresh", "rs_new", root="juroot"),
    ]
    return out


def jit(s):
    out = [cb(f"jit {sc}", sc, root="fedroot") for sc in ["jit", "fed", "jit_min", "jit_dup", "fed_sparse", "ok"]]
    out += [cb(f"jit plain {sc}", sc, root="jroot") for sc in ["jit", "jit_min"]]
    out += [cb(f"nojit {sc}", sc, root="nfroot") for sc in ["fed", "fed_sparse", "jit"]]
    return out


def CDEBUG(s):
    return [["SET", f"auth_provider_debugging/{s['cdbroot_gid']}/debugging", "Waiting for attempted login"]]


def cas_edges(s):
    c = lambda name, path, root, **kw: Case(name, path, root=root, write=True, **kw)
    out = [c(f"cas jit {sc}", f"/login/cas?ticket={sc}~1", "cjroot") for sc in ["cjit", "cfed", "cattr", "cjitnouser", "v1yes", "ok"]]
    out += [c(f"cas fed {sc}", f"/login/cas?ticket={sc}~1", "cfroot") for sc in ["cfed", "cattr", "v1yes", "ok"]]
    out += [c(f"cas debug {sc}", f"/login/cas?ticket={sc}~1", "cdbroot", redis=CDEBUG)
            for sc in ["ok", "fail", "cfail_nocode", "err500", "unknown", "garbage"]]
    out += [
        c("cas debug refused", "/login/cas?ticket=ok~1", "cdroot"),
        c("cas cutoff", "/login/cas?ticket=ok~1", "ctroot"),
        c("cas slash", "/login/cas?ticket=ok~1", "csroot"),
        c("cas slash new", "/login/cas", "csroot"),
        c("cas query", "/login/cas?ticket=ok~1", "cqroot"),
        c("cas query new", "/login/cas", "cqroot"),
        c("cas bad", "/login/cas?ticket=ok~1", "cbroot"),
        c("cas bad new", "/login/cas", "cbroot"),
        c("cas es fail", "/login/cas?ticket=fail~1", "croot", headers=ES),
        c("cas es unknown", "/login/cas?ticket=unknown~1", "croot", headers=ES),
        c("cas id odd", lambda s: f"/login/cas/{s['caac']}x?ticket=ok~1", "croot"),
        c("cas logged in", "/login/cas?ticket=ok~1", "croot", pre=[login("cas.plain", root="croot")]),
        c("cas logged in then /courses", "/courses", "croot",
          pre=[login("cas.plain", root="croot"), Case("cb", "/login/cas?ticket=ok~1", root="croot")]),
    ]
    return out


def logged_in(s):
    return [
        Case("oidc logged in ok", callback("ok"), root="oroot", write=True,
             pre=[login("nobody", root="oroot"), new("oroot")]),
        Case("oidc logged in mfa", callback("mfa"), root="oroot", write=True,
             pre=[login("nobody", root="oroot"), new("oroot")]),
        Case("oidc logged in then /courses", "/courses", root="oroot", write=True,
             pre=[login("nobody", root="oroot"), new("oroot"), Case("cb", callback("ok"), root="oroot")]),
    ]


def otp_extra(s):
    return [
        Case("oauth1 callback cas id", lambda s: f"/login/oauth/callback?id={s['caac']}", root="croot"),
        Case("oauth1 callback none", "/login/oauth/callback?id=999999", root="croot"),
        Case("oauth1 callback oauth row", lambda s: f"/login/oauth/callback?id={s['o1aac']}", root="o1root"),
        Case("eao valid", "/external_auth_observers/redirect_login", method="POST", root="oroot", write=True,
             accept=JSON, headers={"X-CSRF-Token": "@jar"},
             pre=[Case("page", "/login/canvas", root="oroot")],
             form={"pseudonym[unique_id]": "brand.new@example.com", "observee[unique_id]": "oidc.user", "user[name]": "P"}),
    ]


SETS = {
    "cas_edges": cas_edges,
    "logged_in": logged_in,
    "otp_extra": otp_extra,
    "jit": jit,
    "w24_oidc": w24_oidc,
    "w24_cas": w24_cas,
    "oidc_edges": oidc_edges,
}


def claim_types(s):
    return [
        Case("nested query", "/login/openid_connect", root="nestedroot", write=True),
        cb("ES512", "es512", root="ecroot"),
        cb("ES512 invalid", "es512_bad", root="ecroot"),
        cb("Ed25519", "ed25519", root="ecroot"),
        cb("hash login", "subhash"),
        cb("provision hash login", "subhash", root="jroot"),
        cb("float sid", "sidfloat"),
        cb("missing login", "nosub"),
        cb("untrusted token", "badsig"),
        Case("logged out", "/login/oauth2/callback", root="oroot", write=True),
        *[Case(f"{sc} session", "/courses", root="oroot", write=True,
               pre=[new("oroot"), Case("cb", callback(sc), root="oroot")])
          for sc in ("subhash", "sidfloat")],
    ]


SETS["claim_types"] = claim_types


def web_logins(s):
    def web(name, method="PUT", who="user", accept="application/json", password=None, confirm=None,
            path=None, redis=None):
        data = {"pseudonym[unique_id]": "new.id@example.com"}
        if password:
            data = {"pseudonym[password]": password, "pseudonym[password_confirmation]": confirm or password}
        return Case(name, path or f"/profile/pseudonyms/{s['user_p']}", who=who,
                    method=method, form=data, accept=accept, write=True, redis=redis,
                    pre=[Case("csrf", "/login/canvas")], headers={"X-CSRF-Token": "@jar"})

    return [
        *[Case(key, f"/courses/{s[key]}/modules/progressions", write=True)
          for key in ("public_course", "private_course")],
        Case("logout landing", "/logout", headers={"Cookie": s["logout"]}, write=True),
        Case("logout confirm", "/logout", who="user", headers={"Cookie": s["other_state"]}, write=True),
        Case("login flash", "/login/canvas", headers={"Cookie": s["notice"]}, write=True),
        Case("login logged out", "/login/canvas", write=True),
        *[Case(f"confirm {key}", "/login/oauth2/confirm", who="user",
               headers={"Cookie": s[key]}, write=True) for key in ("not-an-id", "999999999")],
        web("password", password="NewPass123$"),
        web("mismatch", password="NewPass123$", confirm="different"),
        web("dictionary", password="NewPass123$", redis=[["SADD", s["dict_key"], "NewPass123$"]]),
        web("update html", who="sa_admin", accept="text/html", path=f"/users/{s['user_id']}/pseudonyms/{s['user_p']}"),
        web("update html invalid", password="tiny", accept="text/html"),
        web("create html invalid", "POST", "sa_admin", "text/html", path=f"/users/{s['user_id']}/pseudonyms", password="tiny"),
        web("update logged out", who=None),
        web("update forbidden"),
        web("destroy logged out", "DELETE", who=None),
        web("destroy unauthorized", "DELETE", accept="text/html"),
        web("destroy missing", "DELETE", path="/profile/pseudonyms/999999"),
        web("destroy only login", "DELETE", who="sa_admin", path=f"/users/{s['user_id']}/pseudonyms/{s['user_p']}"),
    ]


SETS["web_logins"] = web_logins


def credentials(s):
    from idp import jwt
    def token(name, **fields):
        return Case(name, "/login/oauth2/token", method="POST", write=True, accept="application/json",
                    form={"grant_type": "client_credentials", **fields})
    scope = "/auth/userinfo"
    basic = {"client_id": s["external"], "client_secret": s["external_secret"]}
    assertion = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"
    return [
        token("no client"), token("bad secret", client_id=s["client"], client_secret="wrong"),
        token("disallowed", client_id=s["client"], client_secret=s["secret"]),
        token("external", **basic, scope=scope), token("missing scope", **basic),
        token("invalid scope", **basic, scope="one two three"),
        token("service", client_id=s["service"], client_secret=s["service_secret"]),
        *[token(path, client_assertion_type=assertion, scope=scope,
                client_assertion=jwt(s[path], None, "RS256", "k1"))
          for path in ("client-keys", "invalid-keys", "blocked-keys")],
        token("no assertion", client_assertion_type=assertion),
        token("invalid assertion", client_assertion_type=assertion, client_assertion="bad"),
        token("invalid signature", client_assertion_type=assertion,
              client_assertion=s["valid"][:-7] + ("A" if s["valid"][-7] != "A" else "B") + s["valid"][-6:], scope=scope),
        *[token(name, client_assertion_type=assertion, client_assertion=s[name], scope=scope)
          for name in ("valid", "bad_aud", "expired", "missing", "future")],
    ]


SETS["credentials"] = credentials


def metadata(s):
    import hashlib
    from metadata import BASE, XML

    url = f"/api/v1/accounts/{s['root']}/authentication_providers"
    refresh = f"/accounts/{s['root']}/authentication_providers/{s['old']}/refresh_metadata"
    uri = BASE + "/saml"
    etag = "auth_provider_refresh_" + hashlib.md5(uri.encode()).hexdigest() + "_etag"

    def create(name, kind="saml", token="meta", **kw):
        return Case(name, url, token=token, accept=JSON, method="POST", form=dict(auth_type=kind, **kw), write=True)

    return [
        create("remote SAML", metadata_uri=uri),
        create("manual SAML", metadata=XML),
        create("invalid SAML", metadata_uri=BASE + "/bad"),
        create("missing SAML", metadata_uri=BASE + "/missing"),
        create("discovery", "openid_connect", client_id="test", discovery_url=BASE + "/discovery"),
        create("bad discovery", "openid_connect", client_id="test", discovery_url=BASE + "/bad"),
        create("remote JWKS", "openid_connect", client_id="test", jwks_uri=BASE + "/jwks"),
        create("JWKS missing", "openid_connect", client_id="test", jwks_uri=BASE + "/missing"),
        Case("update SAML", url + "/" + str(s["old"]), token="meta", accept=JSON, method="PUT",
             form=dict(idp_entity_id="new", metadata_uri=uri), write=True),
        Case("refresh", refresh + ".json", who="meta", accept=JSON, write=True),
        Case("refresh unchanged", refresh + ".json", who="meta", accept=JSON, write=True, redis=[["SET", etag, '"same"']]),
        Case("refresh web", refresh, who="meta", write=True),
        Case("unauthorized", refresh, who="user", accept=JSON, write=True),
        Case("logged out", refresh, accept=JSON, write=True),
        create("logged out create", token=None, metadata_uri=uri),
    ]


SETS["metadata"] = metadata


def oauth_providers(s):
    from oauth_fake import jwt

    def cb(provider, scenario):
        def callback_path(s, body):
            q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(re.search(r"^Location: (\S+)", body, re.M).group(1)).query))
            nonce = q.get("nonce", "")
            args = dict(code=scenario + "~" + nonce, state=q["state"])
            if provider == "apple":
                args["id_token"] = jwt("apple", nonce, scenario)
            return "/login/" + ("clever" if provider == "clever" else "oauth2") + "/callback?" + urllib.parse.urlencode(args)
        return Case(provider + " " + scenario, callback_path, root="sso", write=True, pre=[Case("begin", "/login/" + provider, root="sso")])

    providers = ["microsoft", "google", "clever", "facebook", "github", "linkedin", "apple"]
    return [Case("new " + p, "/login/" + p, root="sso", write=True) for p in providers] + [cb(p, "ok") for p in providers] + [cb(p, "wrong") for p in ("microsoft", "google", "apple")] + [cb("github", "reject")]


SETS["oauth_providers"] = oauth_providers


def auth_requests(s):
    cases = [
        Case("unknown POST", "/login/unknown", method="POST", write=True),
        Case("unknown POST XHR", "/login/unknown", method="POST", headers=XHR, write=True),
        Case("legacy OAuth", "/login/oauth", write=True),
        Case("OAuth2 alias", "/login/oauth2", write=True),
        Case("configured OAuth2 alias", "/login/oauth2?auth_type=google", root="sso", write=True),
        Case("no discovery provider", "/login/saml_idp_discovery", write=True),
        Case("default discovery provider", "/login/saml_idp_discovery", root="sso", write=True),
        Case("invalid session token", "/login?session_token=invalid", write=True),
        Case("session token", "/login?session_token=" + urllib.parse.quote(s["session_token"]), write=True),
        Case("missing CSRF", "/login/canvas", method="POST", who="user",
             headers={"X-Canvas-Test-Forgery": "1"}, form={"a": "1"}, write=True),
        Case("anonymous OTP", "/login/otp", accept="application/json", write=True),
        Case("OTP without password session", "/login/otp", who="user", write=True),
        Case("multipart", "/login/oauth2/token", method="POST", write=True,
             headers={"Content-Type": "multipart/form-data; boundary=canvas"},
             raw_body=b'--canvas\r\nContent-Disposition: form-data; name="grant_type"\r\n\r\npassword\r\n--canvas--\r\n'),
    ]
    for path, method in [("/login/canvas", "POST"), ("/login/oauth2/token", "POST"),
                         ("/login/openid_connect/logout", "POST"), ("/login/otp", "POST"),
                         ("/login/otp/cancel", "DELETE")]:
        for name, media, data in [
            ("above 1 MiB", "application/x-www-form-urlencoded", b"extra=" + b"x" * (1 << 20)),
            ("invalid JSON", "application/json", b"{"),
            ("array", "application/json", b"[]"),
            ("plain text", "text/plain", b"grant_type=password"),
            ("conflicting keys", "application/x-www-form-urlencoded", b"a=b&a[c]=1"),
        ]:
            cases.append(Case(f"{path} {name}", path, method=method, accept="application/json",
                              headers={"Content-Type": media}, raw_body=data, write=True))
    return cases


SETS["auth_requests"] = auth_requests
