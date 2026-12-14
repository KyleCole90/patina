"""Gate 1 cases for w25-auth-ldap. A case's `pre` steps run first on the
same server, carrying cookies; only the last response is compared."""
import urllib.parse
from dataclasses import dataclass, field


@dataclass
class Case:
    name: str
    path: object
    who: str = None
    token: str = None
    method: str = "GET"
    accept: str = "application/json, text/javascript, */*; q=0.01"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None
    root: str = "root"
    pre: list = field(default_factory=list)
    drop: list = field(default_factory=list)


CONFIGS = ["anon_nil", "plain", "badpw", "nobase", "nofilter", "badfilter", "badbase", "refused", "nohost",
           "ldaps", "starttls", "default_tls", "verify", "verify_start", "ica", "ica_start", "ica_ip", "leafca",
           "junkca", "tls_on_plain", "tls12", "tls_bogus", "tls_weird", "substr", "bare", "two", "none"]


def acct_path(key, rest):
    return lambda s: f"/accounts/{s[key]}/{rest}"


def ldap_tests(s):
    out = []
    for c in CONFIGS:
        out += [
            Case(f"{c} connections", acct_path(c, "test_ldap_connections"), who="sa_admin"),
            Case(f"{c} binds", acct_path(c, "test_ldap_binds"), who="sa_admin"),
            Case(f"{c} searches", acct_path(c, "test_ldap_searches"), who="sa_admin"),
            Case(f"{c} logins ok", acct_path(c, "test_ldap_logins?username=ldapuser1&password=secret1"), who="sa_admin"),
            Case(f"{c} logins bad pw", acct_path(c, "test_ldap_logins?username=ldapuser1&password=wrong"), who="sa_admin"),
        ]
    out += [
        Case("plain logins no user", lambda s: f"/accounts/{s['plain']}/test_ldap_logins?password=x", who="sa_admin"),
        Case("plain logins no pw", lambda s: f"/accounts/{s['plain']}/test_ldap_logins?username=x", who="sa_admin"),
        Case("plain logins empty pw", lambda s: f"/accounts/{s['plain']}/test_ldap_logins?username=ldapuser1&password=", who="sa_admin"),
        Case("plain logins star", lambda s: f"/accounts/{s['plain']}/test_ldap_logins?username=ldap*&password=secret1", who="sa_admin"),
        Case("plain logins unknown", lambda s: f"/accounts/{s['plain']}/test_ldap_logins?username=nobody&password=x", who="sa_admin"),
        Case("plain logins POST", lambda s: f"/accounts/{s['plain']}/test_ldap_logins", method="POST", who="sa_admin",
             form={"username": "ldapuser2", "password": "secret2"}),
        Case("substr logins by mail prefix", lambda s: f"/accounts/{s['substr']}/test_ldap_logins?username=ldapuser2%40ex&password=secret2", who="sa_admin"),
        Case("plain binds non-admin", lambda s: f"/accounts/{s['plain']}/test_ldap_binds", who="plain", root="plain"),
        Case("plain binds logged out", lambda s: f"/accounts/{s['plain']}/test_ldap_binds"),
        Case("plain binds html", lambda s: f"/accounts/{s['plain']}/test_ldap_binds", who="sa_admin", accept="text/html"),
        Case("plain binds non-admin xhr", lambda s: f"/accounts/{s['plain']}/test_ldap_binds", who="plain",
             headers={"X-Requested-With": "XMLHttpRequest"}),
        Case("plain binds logged out xhr", lambda s: f"/accounts/{s['plain']}/test_ldap_binds",
             headers={"X-Requested-With": "XMLHttpRequest"}),
        Case("plain connections non-admin", lambda s: f"/accounts/{s['plain']}/test_ldap_connections", who="plain", root="plain"),
        Case("plain connections logged out", lambda s: f"/accounts/{s['plain']}/test_ldap_connections"),
        Case("plain logins non-admin", lambda s: f"/accounts/{s['plain']}/test_ldap_logins?username=a&password=b", who="plain", root="plain"),
    ]
    return out


def ldap_login(root, uid, pw, name=None, **kw):
    kw.setdefault("accept", "text/html")
    return Case(name or f"{root} login {uid}/{pw}", "/login/canvas", method="POST", root=root, write=True,
                form={"pseudonym_session[unique_id]": uid, "pseudonym_session[password]": pw}, **kw)


def ldap_logins(s):
    return [
        ldap_login("lg", "ldapuser1", "secret1"),
        ldap_login("lg", "ldapuser1", "wrong"),
        ldap_login("lg", "ldapuser1", "password123"),
        ldap_login("lg", "ldapuser2", "secret2"),
        ldap_login("lg", "ldapuser2", "password123"),
        ldap_login("lg", "canvasonly", "password123"),
        ldap_login("lg", "nomail", "secret3"),
        ldap_login("lg", "LDAPUSER1", "secret1"),
        ldap_login("lg", "nobody", "x"),
        ldap_login("lg", "ldapuser1", "secret1", name="lg login json", accept="application/json"),
        ldap_login("lg", "ldapuser2", "secret2", name="lg login json nil provider", accept="application/json"),
        ldap_login("lg", "canvasonly", "password123", name="lg login json canvas", accept="application/json"),
        ldap_login("lg_mail", "ldapuser1", "secret1"),
        ldap_login("lg_mail", "ldapuser1", "wrong"),
        ldap_login("lg_refused", "refuser", "password123"),
        ldap_login("lg_refused", "refuser", "wrong"),
        ldap_login("lg_slow", "slowuser", "password123"),
        ldap_login("lg_persist", "ldapuser2", "secret2"),
        ldap_login("lg_jit", "ldapuser1", "secret1"),
        ldap_login("lg_jit", "ldapuser1", "wrong"),
        ldap_login("lg_jit", "nobody", "x"),
        ldap_login("lg_jit", "ldapuser2", "secret2", name="lg_jit login json", accept="application/json"),
        ldap_login("lg_jit_mail", "ldapuser1", "secret1"),
    ]


def push(token, tok, name=None, **kw):
    form = {"communication_channel[type]": "push"}
    if tok is not None:
        form["communication_channel[token]"] = tok
    return Case(name or f"push {token} {tok}", "/api/v1/users/self/communication_channels", method="POST",
                token=token, write=True, form=form, **kw)


def unpush(tok):
    return Case(f"delete push {tok}", "/api/v1/users/self/communication_channels/push", method="DELETE",
                token="sns", write=True, form={"push_token": tok})


def sns(s):
    return [push("sns", t) for t in ["ok-1", "dup-1", "gone-1", "flap-1", "err-1", "nocode-1", "blankmsg-1", "param-1", "noarn-1",
                                     "exists-1", "", "  ", None]] + [
        push("sns_badarn", "ok-2"),
        push("sns_noregion", "ok-3"),
        push("sns_none", "ok-4"),
        push("sns", "OK-5", name="push json body", json_body={"communication_channel": {"type": "push", "token": "OK-5"}}),
    ] + [unpush(t) for t in ["del-own", "del-theirs", "del-missing", "del-err", "nothing"]]


def sns_nocreds(s):
    return [push("sns", "ok-1"), push("sns", ""), unpush("del-own"), unpush("nothing")]


def signup(root, resp, name=None, **extra):
    form = {"pseudonym[unique_id]": "newbie@example.com", "user[name]": "New Bie", "user[terms_of_use]": "1"}
    if resp is not None:
        form["g-recaptcha-response"] = resp
    form.update(extra)
    return Case(name or f"{root} signup {resp}", lambda s: f"/api/v1/accounts/{s[root]}/users", method="POST",
                root=root, write=True, form=form)


def recaptcha(s):
    out = [signup("cap", r) for r in ["ok", "otherhost", "bad", "nocodes", "500", "404", "junk", None, "x y&z"]]
    out += [
        signup("cap", "bad", name="cap observer valid code, bad captcha", **{
            "user[initial_enrollment_type]": "observer", "pairing_code[code]": s.get("cap_code", "")}),
        signup("cap", "bad", name="cap observer wrong code, bad captcha", **{
            "user[initial_enrollment_type]": "observer", "pairing_code[code]": "wrong"}),
        signup("cap", "ok", name="cap signup logged in", who="plain"),
        signup("nocap", "bad"),
        Case("cap register page", "/register", root="cap", accept="text/html"),
        Case("cap login page", "/login/canvas", root="cap", accept="text/html"),
        Case("cap enroll page", "/enroll/capcode", root="cap", accept="text/html"),
        Case("nocap register page", "/register", root="nocap", accept="text/html"),
    ]
    return out


SETS = {"recaptcha": recaptcha, "ldap_tests": ldap_tests, "ldap_logins": ldap_logins, "sns": sns, "sns_nocreds": sns_nocreds}
