"""Gate 1 flows for Commit 4 (Respondus replace, dup MD5, MIME, auth edge cases)."""
import base64, io, zipfile

U, P = "nobody@example.com", "asdfasdf"
OA = "oauth_access_token"


def _zip(name):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr(name, "<questestinterop/>")
    return base64.b64encode(buf.getvalue()).decode()


ZIP = _zip("quiz.xml")
DOCX = _zip("[Content_Types].xml")
XML_B64 = base64.b64encode(b'<?xml version="1.0"?><questestinterop/>').decode()
BIN_B64 = base64.b64encode(b"\x00\x01\x02\x03\xff\xfe").decode()
EMPTY_B64 = ""


def creds(u, p, c):
    return [("userName", u), ("password", p), ("context", c)]


def flows(s):
    F = []
    sel = s["sel_ctx"]

    def add(name, fn):
        F.append((name, fn))

    def pub(d, c=sel, ty="quiz", data="pretend this is a zip file", upload="zipPackage", op="PublishServerItem", second=("itemName", "my quiz")):
        return d.call(op, creds(U, P, c) + [("itemType", ty), second, ("uploadType", upload),
                                             ("fileName", "import.zip"), ("fileData", data)])

    def rep(d, item_id, ty="quiz", data="pretend this is a zip file"):
        return pub(d, sel, ty=ty, data=data, op="ReplaceServerItem", second=("itemID", str(item_id)))

    # ReplaceServerItem: quiz & bank
    add("c4 replace quiz empty", lambda d: rep(d, s["quiz_empty"]))
    add("c4 replace quiz full", lambda d: rep(d, s["quiz_full"]))
    add("c4 replace quiz taken (CantReplace)", lambda d: rep(d, s["quiz_taken"]))
    add("c4 replace quiz settings_only sub", lambda d: rep(d, s["quiz_settings_only"]))
    add("c4 replace bank full", lambda d: rep(d, s["bank"], ty="qdb"))

    # Duplicate MD5 upload (two uploads in same flow -> second links root_attachment_id)
    add("c4 publish dup md5 text", lambda d: (
        pub(d, sel, data="duplicate text content for md5"),
        pub(d, sel, data="duplicate text content for md5"),
    ))
    add("c4 publish dup md5 zip", lambda d: (
        pub(d, sel, data=("xsd:base64Binary", ZIP)),
        pub(d, sel, data=("xsd:base64Binary", ZIP)),
    ))

    # MIME types via file --mime + MimetypeFu table
    add("c4 publish docx zip", lambda d: pub(d, sel, data=("xsd:base64Binary", DOCX)))
    add("c4 publish xml", lambda d: pub(d, sel, data=("xsd:base64Binary", XML_B64)))
    add("c4 publish binary", lambda d: pub(d, sel, data=("xsd:base64Binary", BIN_B64)))
    add("c4 publish empty", lambda d: pub(d, sel, data=("xsd:base64Binary", EMPTY_B64)))

    # nil fileData (creates folder & migration, then Server failure)
    add("c4 publish nil fileData", lambda d: pub(d, sel, data=None))

    # SOAP param edge cases: xsd:int, xsi:nil with xsi:type, lenient base64
    add("c4 int param", lambda d: d.call("ValidateAuth", [("userName", U), ("password", ("xsd:int", "5")), ("context", ""), ("i", "")]))
    add("c4 nil with type", lambda d: d.raw(
        '<?xml version="1.0" encoding="utf-8" ?>\n'
        '<env:Envelope xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" '
        'xmlns:xsd="http://www.w3.org/2001/XMLSchema" '
        'xmlns:env="http://schemas.xmlsoap.org/soap/envelope/">\n'
        '  <env:Body>\n'
        '    <n1:ValidateAuth env:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/" xmlns:n1="urn:RespondusAPI">\n'
        f'      <userName xsi:type="xsd:string">{U}</userName>\n'
        '      <password xsi:type="xsd:string" xsi:nil="true"></password>\n'
        '      <context xsi:type="xsd:string"></context>\n'
        '      <Institution xsi:type="xsd:string"></Institution>\n'
        '    </n1:ValidateAuth>\n'
        '  </env:Body>\n'
        '</env:Envelope>'
    ))

    # Auth & session edge cases
    add("c4 pending user registers", lambda d: d.call("ValidateAuth", creds("pendingu@example.com", "pendpass1", "") + [("Institution", "")]))
    add("c4 deleted user login", lambda d: (
        d.call("ValidateAuth", creds("deletedu@example.com", "delpass1", "") + [("Institution", "")]),
        d.call("GetServerItems", creds("deletedu@example.com", "delpass1", "") + [("itemType", "course")]),
    ))
    add("c4 test_cluster_only token", lambda d: d.call("ValidateAuth", creds(OA, s["tc_token"], "") + [("Institution", "")]))
    add("c4 bad selection_state int", lambda d: d.call("GetServerItems", creds(U, P, s["bad_sel_ctx"]) + [("itemType", "course")]))
    add("c4 poll string pending id", lambda d: pub(d, s["str_pending_ctx"], data="\x00"))

    return F
