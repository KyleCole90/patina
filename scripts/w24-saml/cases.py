"""Gate 1 cases for w24-saml: the fixtures (gen.rb) posted to the
assertion consumer, the logout endpoint, and the SAML login pages. A
case's `pre` steps run first on the same server, carrying cookies."""
import json, os
from dataclasses import dataclass, field

FX = json.load(open(os.getenv("SAML_FIXTURES", os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixtures.json"))))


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
    root: str = "sroot"
    pre: list = field(default_factory=list)
    drop: list = field(default_factory=list)


def post(name, fixture, root="sroot", relay=None, **kw):
    form = {"SAMLResponse": FX[fixture] if fixture in FX else fixture}
    if relay is not None:
        form["RelayState"] = relay
    return Case(name, "/login/saml", method="POST", form=form, root=root, write=True, **kw)


def login(root="sroot", fixture="assertion_signed"):
    return post("login", fixture, root=root)


def w24_saml(s):
    out = [
        # the assertion consumer
        post("signed assertion", "assertion_signed"),
        post("signed response", "response_signed"),
        post("encrypted assertion", "encrypted"),
        post("encrypted, response signed", "encrypted_response_signed"),
        post("wrong cert", "wrong_cert"),
        post("tampered NameID", "tampered"),
        post("tampered digest", "tampered_digest"),
        post("XSW: unsigned copy first", "xsw_evil_first"),
        post("XSW: original in Advice", "xsw_advice"),
        post("expired", "expired"),
        post("wrong audience", "wrong_audience"),
        post("unsigned", "unsigned"),
        post("unknown user", "unknown_user"),
        post("unknown issuer", "unknown_issuer"),
        post("unknown issuer (assertion only)", "unknown_issuer_assertion_only"),
        post("status responder", "status_responder"),
        post("relay state path", "assertion_signed", relay="/courses"),
        post("relay state other host", "assertion_signed", relay="http://elsewhere.example.com/x"),
        post("one-time use replayed", "one_time_use", pre=[login(fixture="one_time_use")]),
        post("login while logged in", "assertion_signed", pre=[login()]),
        post("metadata root, eppn stripped", "assertion_signed", root="sroot2"),
        post("metadata root, encrypted", "encrypted", root="sroot2"),
        post("corrupt", "bm90IHhtbA=="),
        post("not base64 xml", "%%%"),
        post("LogoutRequest at the consumer", "post_lreq_unsigned"),
        Case("no message", "/login/saml", method="POST", form={"x": "1"}, write=True),
        # the login redirect and metadata
        Case("new", "/login/saml"),
        Case("new force_login", "/login/saml?force_login=1"),
        Case("new signed (metadata root)", "/login/saml", root="sroot2"),
        Case("new by id", lambda s: f"/login/saml/{s['maac']}", root="sroot2"),
        Case("metadata", "/saml2"),
        Case("metadata (metadata root)", "/saml2", root="sroot2"),
        # logout
        Case("LogoutResponse ok", "/login/saml/logout?" + FX["q_lresp_ok"], write=True),
        Case("LogoutResponse failed", "/login/saml/logout?" + FX["q_lresp_fail"], write=True),
        Case("LogoutResponse unknown issuer", "/login/saml/logout?" + FX["q_lresp_unknown"], write=True),
        Case("LogoutRequest, no session", "/login/saml/logout?" + FX["q_lreq"], write=True),
        Case("LogoutRequest, session", "/login/saml/logout?" + FX["q_lreq"], pre=[login()], write=True),
        Case("LogoutRequest, other NameID", "/login/saml/logout?" + FX["q_lreq_mismatch"], pre=[login()], write=True),
        Case("LogoutRequest unsigned, certs on file", "/login/saml/logout?" + FX["q_lreq"], root="sroot2", write=True),
        Case("LogoutRequest signed, certs on file", "/login/saml/logout?" + FX["q_lreq_signed"], root="sroot2", write=True),
        Case("LogoutRequest bad signature", "/login/saml/logout?" + FX["q_lreq_badsig"], root="sroot2", write=True),
        Case("LogoutRequest by POST, unsigned", "/login/saml/logout", method="POST", form={"SAMLRequest": FX["post_lreq_unsigned"]}, write=True),
        Case("LogoutRequest by POST, signed, no certs", "/login/saml/logout", method="POST", form={"SAMLRequest": FX["post_lreq_signed"]}, write=True),
        Case("LogoutRequest by POST, signed", "/login/saml/logout", method="POST", form={"SAMLRequest": FX["post_lreq_signed"]}, root="sroot2", write=True),
        Case("logout without message", "/saml_logout", write=True),
        # a SAML user logging out of Canvas: the LogoutRequest to the IdP
        Case("logout sends LogoutRequest", "/logout", method="DELETE", headers={"X-CSRF-Token": "@jar"}, pre=[login()], write=True),
        Case("logout sends signed LogoutRequest", "/logout", method="DELETE", headers={"X-CSRF-Token": "@jar"},
             root="sroot2", pre=[login(root="sroot2")], write=True),
    ]
    return out


SETS = {"w24_saml": w24_saml}


def w26_saml(s):
    return [
        post("JIT provisioning", "unknown_user", root="jroot"),
        post("federated name", "assertion_signed", root="jroot"),
        post("trusted relay", "assertion_signed", relay="http://localhost/courses"),
        post("bad signature", "tampered", root="jroot"),
        post("unknown login", "unknown_user"),
    ]


SETS["w26_saml"] = w26_saml


def w26_debug(s):
    return [
        post("debug unsigned response", "assertion_signed"),
        post("debug both", "both_signed"),
        post("debug invalid signature", "tampered"),
        post("debug unknown user", "unknown_user"),
        Case("debug logout", "/login/saml/logout?" + FX["q_lresp_ok"], write=True),
    ]


SETS["w26_debug"] = w26_debug
