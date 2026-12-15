"""Gate 1 flows for respondus. Each flow is (name, fn(side))."""
import os

U, P = "nobody@example.com", "asdfasdf"
U2, P2 = "nobody2@example.com", "test1234"
SU, SP = "student@example.com", "studpass1"
OA = "oauth_access_token"


def _zip(name):
    import base64, io, zipfile
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr(name, "<questestinterop/>")
    return base64.b64encode(buf.getvalue()).decode()


# a QTI package, and one libmagic names as an OOXML document
ZIP, DOCX = _zip("quiz.xml"), _zip("[Content_Types].xml")


def creds(u, p, c):
    return [("userName", u), ("password", p), ("context", c)]


def flows(s):
    F = []
    tok = s["token"]
    c1 = str(s["course"])

    def add(name, fn):
        F.append((name, fn))

    def va(d, u=U, p=P, c=""):
        return d.call("ValidateAuth", creds(u, p, c) + [("Institution", "")])

    if os.environ.get("RESPONDUS_LDAP_HOST"):
        add("ldap explicitly managed", lambda d: va(d, "ldapuser1", "secret1"))
        add("ldap inferred", lambda d: va(d, "ldapuser2", "secret2"))
        add("ldap no email", lambda d: va(d, "nomail", "secret3"))
        add("ldap invalid", lambda d: va(d, "ldapuser1", "wrong"))
        add("ldap canvas password", lambda d: va(d, "ldapuser2", "localpass"))
        add("ldap no local account", lambda d: va(d, "missing", "wrong"))
        add("ldap blank", lambda d: va(d, "", ""))

    def gsi(d, t, c="", u=U, p=P):
        return d.call("GetServerItems", creds(u, p, c) + [("itemType", t)])

    def ssi(d, t, i, c="", clear="", u=U, p=P):
        return d.call("SelectServerItem", creds(u, p, c) + [("itemType", t), ("itemID", i), ("clearState", clear)])

    def wire(d):
        from soap import envelope
        xml = envelope("ValidateAuth", creds("", "", "") + [("institution", "test")])
        style = 'env:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"'
        for body in (
            "\ufeff" + xml, xml.replace("utf-8", "ISO-8859-1"),
            xml.replace(style, ""), xml.replace(style, "").replace("<env:Body", "<env:Body " + style),
            xml.replace("<env:Body>", "<env:Header><x>test</x></env:Header><env:Body>"),
            xml.replace("env:Envelope ", 'env:Envelope id="e" ').replace("<env:Body>", '<env:Body id="b">'),
            xml.replace("ValidateAuth env:", 'ValidateAuth foo="bar" env:').replace("institution xsi:", 'institution foo="bar" xsi:'),
            xml.replace("test", "<![CDATA[test]]>").replace("<userName ", "<!-- ignore --><userName "),
            xml.replace('institution xsi:type="xsd:string">test', "institution><entry>test</entry>"),
            xml.replace('institution xsi:type="xsd:string">test', 'institution xsi:nil="1">'),
            xml.replace('institution xsi:type="xsd:string">test', 'institution xsi:type="xsd:hexBinary">4142'),
            xml.replace('institution xsi:type="xsd:string">test', 'institution xsi:type="custom">test'),
            envelope("ValidateAuth", creds("", "", "") + [("institution", ("href", "x"))],
                     [("reference", "x", "a"), ("reference", "x", "b"), ("other", "y", "c")]),
        ):
            d.raw(body)
        d.raw(xml, ct="text/xml; charset=iso-8859-1")
        d.raw("--boundary\r\nContent-Type: text/xml; charset=utf-8\r\nContent-ID: <root>\r\n\r\n" +
              xml + "\r\n--boundary--\r\n", ct='multipart/related; boundary="boundary"; start="<root>"')

    add("wire forms", wire)

    def faults(d):
        from soap import envelope
        xml = envelope("IdentifyServer", creds("", "", ""))
        for body in ("<bad>", "<root/>", xml.replace("IdentifyServer", "Unknown"),
                     envelope("IdentifyServer", creds("", "", ("href", "missing"))),
                     envelope("IdentifyServer", [("userName", "")])):
            d.raw(body)

    add("wire faults", faults)
    # identify
    # `identifyServer` reads the servant's last loaded user, so each flow
    # loads one first
    add("identify blank", lambda d: (va(d), d.call("IdentifyServer", creds("", "", ""))))
    add("identify after other user", lambda d: (va(d, U2, P2), d.call("IdentifyServer", creds("", "", ""))))
    add("identify after token user", lambda d: (va(d, u=OA, p=tok), d.call("IdentifyServer", creds("", "", ""))))
    add("identify after failed login", lambda d: (va(d), va(d, U2, "x"), d.call("IdentifyServer", creds("", "", ""))))
    add("identify nil creds", lambda d: (va(d), d.call("IdentifyServer", creds(None, None, None))))
    add("identify bad password ignored", lambda d: (va(d), d.call("IdentifyServer", creds(U, "nope", ""))))
    add("identify other user's context", lambda d: (va(d), d.call("IdentifyServer", creds("", "", va(d, U2, P2)[1]))))
    add("identify with context", lambda d: d.call("IdentifyServer", creds("", "", va(d)[1])))
    add("identify tampered context", lambda d: d.call("IdentifyServer", creds("", "", va(d)[1][:-1] + "0")))
    add("identify garbage context", lambda d: (va(d), d.call("IdentifyServer", creds("", "", "abc"))))
    add("identify no-dashes context", lambda d: (va(d), d.call("IdentifyServer", creds("", "", "BAh7AA=="))))
    add("identify blank-space context", lambda d: (va(d), d.call("IdentifyServer", creds("", "", "  \n "))))
    # validate
    if os.environ.get("RESPONDUS_ACCOUNT_TESTS"):
        add("legacy credentials", lambda d: va(d, u="legacy@example.com", p="original1"))
        add("legacy enrollments", lambda d: gsi(d, "course", u="legacy@example.com", p="original1"))
    add("binary login", lambda d: va(d, u=("xsd:base64Binary", "/w==")))
    add("binary password", lambda d: va(d, p=("xsd:base64Binary", "/w==")))
    add("binary token", lambda d: va(d, u=OA, p=("xsd:base64Binary", "/w==")))
    add("validate good", lambda d: va(d))
    add("validate bad password", lambda d: va(d, p="hax0r"))
    add("validate unknown user", lambda d: va(d, u="nobody-else@example.com"))
    add("validate blank password", lambda d: va(d, p=""))
    add("validate nil password", lambda d: va(d, p=None))
    add("validate blank user", lambda d: va(d, u=""))
    add("validate mixed case user", lambda d: va(d, u="  NoBody@Example.com "))
    add("validate student", lambda d: va(d, u=SU, p=SP))
    add("validate oauth good", lambda d: va(d, u=OA, p=tok))
    add("validate oauth bad", lambda d: va(d, u=OA, p="1~nope"))
    add("validate oauth blank", lambda d: va(d, u=OA, p=""))
    add("validate context reuse", lambda d: va(d, c=va(d)[1]))
    add("validate other user's context", lambda d: va(d, U2, P2, va(d)[1]))
    add("validate own then other", lambda d: (va(d, U2, P2, va(d, U2, P2)[1]), va(d, c=va(d)[1])))
    add("validate lockout", lambda d: [va(d, p="x") for _ in range(4)] + [va(d)])
    add("validate rapid logins", lambda d: [va(d) for _ in range(8)])
    add("validate delegated bad", lambda d:
        d.call("ValidateAuth", creds("cas@example.com", "nope", "") + [("Institution", "")],
               headers={"X-Canvas-Test-Domain-Root-Account": str(s["root2"])}))
    add("validate delegated good", lambda d:
        d.call("ValidateAuth", creds("cas@example.com", "caspass1", "") + [("Institution", "")],
               headers={"X-Canvas-Test-Domain-Root-Account": str(s["root2"])}))
    add("validate delegated oauth", lambda d:
        d.call("ValidateAuth", creds(OA, tok, "") + [("Institution", "")],
               headers={"X-Canvas-Test-Domain-Root-Account": str(s["root2"])}))
    add("validate delegated unknown", lambda d:
        d.call("ValidateAuth", creds("nobody-here", "nope", "") + [("Institution", "")],
               headers={"X-Canvas-Test-Domain-Root-Account": str(s["root2"])}))
    add("validate delegated oauth bad", lambda d:
        d.call("ValidateAuth", creds(OA, "1~nope", "") + [("Institution", "")],
               headers={"X-Canvas-Test-Domain-Root-Account": str(s["root2"])}))
    add("validate cas only", lambda d:
        d.call("ValidateAuth", creds("cas3@example.com", "caspass1", "") + [("Institution", "")],
               headers={"X-Canvas-Test-Domain-Root-Account": str(s["root3"])}))
    add("validate wrong root", lambda d:
        d.call("ValidateAuth", creds(U, P, "") + [("Institution", "")],
               headers={"X-Canvas-Test-Domain-Root-Account": str(s["root2"])}))
    # items
    add("discovery", lambda d: gsi(d, "discovery"))
    add("discovery bad creds", lambda d: gsi(d, "discovery", p="x"))
    add("courses", lambda d: gsi(d, "course"))
    add("courses oauth", lambda d: gsi(d, "course", u=OA, p=tok))
    add("courses student", lambda d: gsi(d, "course", u=SU, p=SP))
    add("courses other user", lambda d: gsi(d, "course", u=U2, p=P2))
    add("bogus type", lambda d: gsi(d, "bogus"))
    add("nil type", lambda d: d.call("GetServerItems", creds(U, P, "") + [("itemType", None)]))
    add("quiz no selection", lambda d: gsi(d, "quiz"))
    add("qdb no selection", lambda d: gsi(d, "qdb"))

    def selected(d, cid=c1, u=U, p=P):
        return ssi(d, "course", cid, u=u, p=p)[1]

    add("select course", lambda d: selected(d))
    add("select course oauth", lambda d: ssi(d, "course", c1, c=gsi(d, "course", u=OA, p=tok)[1], u=OA, p=tok))
    add("select bad course", lambda d: ssi(d, "course", "999"))
    add("select other user's course", lambda d: ssi(d, "course", c1, u=U2, p=P2))
    add("select student course", lambda d: ssi(d, "course", str(s["c2"]), u=SU, p=SP))
    add("select none", lambda d: ssi(d, "none", ""))
    add("select none clear", lambda d: ssi(d, "none", "", c=selected(d), clear="true"))
    add("select content", lambda d: ssi(d, "content", "1"))
    add("select quiz", lambda d: ssi(d, "quiz", "1", c=selected(d)))
    add("select twice", lambda d: ssi(d, "course", str(s["c2"]), c=selected(d)))
    add("select twice clear", lambda d: ssi(d, "course", str(s["c2"]), c=selected(d), clear="true"))
    add("select then list", lambda d: (lambda c: (gsi(d, "quiz", c), gsi(d, "qdb", c), gsi(d, "course", c), gsi(d, "discovery", c)))(selected(d)))
    add("select twice then list", lambda d: gsi(d, "quiz", ssi(d, "course", str(s["c2"]), c=selected(d))[1]))
    add("select c2 then list", lambda d: (lambda c: (gsi(d, "quiz", c), gsi(d, "qdb", c)))(selected(d, str(s["c2"]))))
    add("select c3 then list", lambda d: gsi(d, "quiz", selected(d, str(s["c3"]))))
    add("other user uses context", lambda d: gsi(d, "quiz", selected(d), u=U2, p=P2))
    # unported operations and transport
    add("delete item", lambda d: d.call("DeleteServerItem", creds(U, P, "") + [("itemType", "quiz"), ("itemID", "1")]))
    add("delete item bad creds", lambda d: d.call("DeleteServerItem", creds(U, "x", "") + [("itemType", "quiz"), ("itemID", "1")]))
    add("GET", lambda d: d.raw(None, ct=None, method="GET"))
    add("GET subpath", lambda d: d.raw(None, ct=None, method="GET", path="/api/respondus/soapy"))
    add("text/xml", lambda d: d.call("IdentifyServer", creds("", "", ""), ct="text/xml"))
    add("text/xml charset", lambda d: d.call("IdentifyServer", creds("", "", ""), ct='text/xml; charset="UTF-8"'))
    add("unknown op", lambda d: d.call("Nope", creds("", "", "")))
    add("malformed", lambda d: d.raw("<env:Envelope"))
    add("too few params", lambda d: d.call("ValidateAuth", creds(U, P, "")))
    add("too many params", lambda d: d.call("IdentifyServer", creds("", "", "") + [("x", "y")]))
    # non-ASCII logins go through `Pseudonym.normalize` (stringprep)
    add("fullwidth login", lambda d: va(d, u="\uff4eobody@example.com"))
    add("non-ascii login", lambda d: va(d, u="n\u00f6body@example.com"))
    add("prohibited codepoint login", lambda d: va(d, u="nobody\ue000@example.com"))
    add("untyped params", lambda d: d.call("ValidateAuth", [("userName", ("", U)), ("password", ("", P)), ("context", ("", "")), ("i", ("", ""))]))
    add("int param", lambda d: d.call("ValidateAuth", [("userName", U), ("password", ("xsd:int", "5")), ("context", ""), ("i", "")]))
    add("base64 param", lambda d: d.call("ValidateAuth", [("userName", U), ("password", ("xsd:base64Binary", "YXNkZmFzZGY=")), ("context", ""), ("i", "")]))
    add("untyped empty param", lambda d: d.call("ValidateAuth", [("userName", ("", U)), ("password", ("", P)), ("context", ("", "")), ("i", ("", ""))]))
    # soap4r's multi-refs: the spec passes one frozen "" for several params
    E = [("userName", "id1", "")]
    add("multi-ref identify", lambda d: (d.call("ValidateAuth", creds(U, P, "") + [("i", "")]), d.call("IdentifyServer", [("userName", ("href", "id1")), ("password", ("href", "id1")), ("context", ("href", "id1"))], refs=E)))
    add("multi-ref validate", lambda d: d.call("ValidateAuth", creds(U, P, ("href", "id1")) + [("Institution", ("href", "id1"))], refs=E))
    add("multi-ref password", lambda d: d.call("ValidateAuth", [("userName", U), ("password", ("href", "id2")), ("context", ""), ("i", "")], refs=[("password", "id2", P)]))
    add("multi-ref unused", lambda d: d.call("ValidateAuth", creds(U, P, "") + [("i", "")], refs=E))
    add("multi-ref missing", lambda d: d.call("ValidateAuth", creds(U, P, ("href", "nope")) + [("i", "")], refs=E))
    add("oauth nil token", lambda d: d.call("ValidateAuth", creds(OA, None, "") + [("i", "")]))
    # contexts the seed signed
    X = s["contexts"]
    for kind in ("linked", "purpose", "expired", "expiring"):
        add("context " + kind, lambda d, k=kind: va(d, c=X[k]))
    add("context big user id", lambda d: va(d, c=X["big_uid"]))
    add("context string user id", lambda d: va(d, c=X["str_uid"]))
    add("context nil selection", lambda d: (gsi(d, "course", X["nil_sel"]), ssi(d, "course", c1, c=X["nil_sel"])))
    add("context two selected", lambda d: (gsi(d, "quiz", X["two_sel"]), gsi(d, "course", X["two_sel"])))
    add("context gone course", lambda d: gsi(d, "quiz", X["gone_course"]))

    def pub(d, c, ty="quiz", data="\x00", upload="zipPackage", op="PublishServerItem", second=("itemName", "my quiz")):
        return d.call(op, creds(U, P, c) + [("itemType", ty), second, ("uploadType", upload),
                                             ("fileName", "import.zip"), ("fileData", data)])

    for k in ["poll_done", "poll_done_qdb", "poll_pending", "poll_failed", "poll_int", "poll_missing", "poll_other_type", "poll_no_sel"]:
        add(f"publish {k}", lambda d, k=k: pub(d, X[k]))
    add("replace poll_done", lambda d: pub(d, X["poll_done"], op="ReplaceServerItem", second=("itemID", str(s["quiz"]))))
    add("replace missing assignment", lambda d: pub(d, X["poll_done"], op="ReplaceServerItem", second=("itemID", str(s["orphan"]))))
    add("replace missing item", lambda d: pub(d, X["poll_done"], op="ReplaceServerItem", second=("itemID", "999")))
    add("replace course type", lambda d: pub(d, X["poll_done"], ty="course", op="ReplaceServerItem", second=("itemID", "1")))
    add("replace no selection", lambda d: pub(d, "", op="ReplaceServerItem", second=("itemID", "1")))
    add("publish bad type", lambda d: pub(d, selected(d), ty="course", data="zip"))
    add("publish bad upload", lambda d: pub(d, selected(d), upload="zip", data="zip"))
    add("publish no selection", lambda d: pub(d, "", data="zip"))
    add("publish nul without pending", lambda d: pub(d, selected(d), ty="bogus"))
    add("publish import", lambda d: pub(d, selected(d), data="pretend this is a zip file"))
    add("publish import qdb", lambda d: pub(d, selected(d), ty="qdb", data="pretend this is a zip file"))
    add("publish import zip", lambda d: pub(d, selected(d), data=("xsd:base64Binary", ZIP)))
    add("publish import docx-like zip", lambda d: pub(d, selected(d), data=("xsd:base64Binary", DOCX)))
    add("publish wrong arity", lambda d: d.call("PublishServerItem", creds(U, P, "") + [("itemType", "quiz")]))
    return F
