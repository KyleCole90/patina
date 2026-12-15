"""Gate 1 (wave 21): grade_passback XML declaration (encoding="utf8",
standalone="yes") and CanvasSanitize HTML text parity.
Usage: gp_w21_diff.py RAILS RUST SETUP_JSON DB"""
import base64, hashlib, hmac, json, os, re, sys, time, urllib.error, urllib.parse, urllib.request, uuid

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "lti-tail2"))
sys.path.insert(0, os.path.join(HERE, ".."))
import dbchanges as d
import gate_db
from gate import ERROR_MASK, RANDOM, mask_error_reports
from served import rust_served

rails, rust, setup = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
DB = sys.argv[4] if len(sys.argv) > 4 else os.environ.get("CANVAS_DB", "canvas_test_3")
REDIS_DB = int(os.environ.get("REDIS_DB", "4"))
W = setup["rails"]
UUIDISH = re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")

def pct(s):
    return urllib.parse.quote(str(s), safe="~-._")

def sign(method, url, key, secret):
    o = {"oauth_consumer_key": key, "oauth_nonce": uuid.uuid4().hex, "oauth_signature_method": "HMAC-SHA1",
         "oauth_timestamp": str(int(time.time())), "oauth_version": "1.0"}
    ps = sorted((pct(k), pct(v)) for k, v in o.items())
    base = "&".join([method, pct(url), pct("&".join(f"{k}={v}" for k, v in ps))])
    o["oauth_signature"] = base64.b64encode(hmac.new(f"{pct(secret)}&".encode(), base.encode(), hashlib.sha1).digest()).decode()
    return "OAuth " + ", ".join(f'{k}="{pct(v)}"' for k, v in o.items())

ENV = '<?xml version = "1.0" encoding = "UTF-8"?>\n<imsx_POXEnvelopeRequest xmlns = "http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0">\n  <imsx_POXHeader>\n    <imsx_POXRequestHeaderInfo>\n      <imsx_version>V1.0</imsx_version>\n      <imsx_messageIdentifier>999999123</imsx_messageIdentifier>\n    </imsx_POXRequestHeaderInfo>\n  </imsx_POXHeader>\n  <imsx_POXBody>\n{body}  </imsx_POXBody>\n</imsx_POXEnvelopeRequest>\n'

def replace(sid, score, data_text):
    s = f"<resultScore><language>en</language><textString>{score}</textString></resultScore>"
    dx = f"<resultData><text>{data_text}</text></resultData>"
    return ENV.format(body=f"    <replaceResultRequest><resultRecord><sourcedGUID><sourcedId>{W[sid]}</sourcedId></sourcedGUID><result>{s}{dx}</result></resultRecord></replaceResultRequest>\n")

GP = "/api/lti/v1/tools/{tool}/grade_passback"
XML = "application/xml"

CASES = [
    ("recover bare ampersand", GP, "<r><a>one & two</r>", XML, {}),
    ("recover truncated start", GP, "<r><a", XML, {}),
    ("recover trailing root", GP, "<r/> <z/>", XML, {}),
    ("recover incomplete comment", GP, "<r><!--abc", XML, {}),
    ("recover mixed cdata", GP, "<r>x & <![CDATA[hello]]>z</r>", XML, {}),
    ("recover signed read", GP, ENV.format(body=f"<readResultRequest><sourcedGUID><sourcedId>{W['sid_points']}</sourcedId></sourcedGUID></readResultRequest>") + "<extra/>", XML, {}),
    ("windows xml encoding", GP, b'<?xml version="1.0" encoding="windows-1252"?><root>\x80</root>', XML, {}),
    ("invalid xml encoding utf8", GP,
     '<?xml version="1.0" encoding="utf8"?><imsx_POXEnvelopeRequest xmlns = "http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0"></imsx_POXEnvelopeRequest>',
     XML, {}),
    ("xml standalone yes", GP,
     '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><imsx_POXEnvelopeRequest xmlns = "http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0"></imsx_POXEnvelopeRequest>',
     XML, {}),
    ("complex escaped html cdata text", GP,
     replace("sid_points", "0.6", "<![CDATA[&lt;p&gt;stuff&lt;/p&gt;]]>"),
     XML, {}),
    ("raw html script stripped cdata text", GP,
     replace("sid_pts2", "0.75", "<![CDATA[<p>hello</p><script>bad()</script>]]>"),
     XML, {}),
    ("bad secret unauthorized", GP,
     replace("sid_pts3", "0.5", "ok"),
     XML, {"secret": "wrong"}),
]

LEGACY = GP.replace("grade_passback", "ext_grade_passback")
TII = "/api/lti/v1/turnitin/outcomes_placement/{tool}"
def legacy(**params):
    return json.dumps(dict({"lti_message_type": "basic-lis-updateresult", "sourcedid": W["sid_points"]}, **params))
def read(sid):
    return ENV.format(body=f"<readResultRequest><sourcedGUID><sourcedId>{sid}</sourcedId></sourcedGUID></readResultRequest>")
def tii(sid):
    return json.dumps({"lis_result_sourcedid": sid})
JSON = "application/json"
CASES += [
    ("multiline signed id", GP, read("prefix\n" + W["sid_points"] + "\nsuffix"), XML, {}),
    ("bigint tool id", GP, read("123456789012345678901-2-3-4-test"), XML, {}),
    ("bigint user bad signature", GP, read(f'{W["tool"]}-2-3-123456789012345678901-test'), XML, {}),
    ("utf8 bom", GP, "\ufeff" + read("bad"), XML, {}),
    ("nested namespaces", GP, '<r xmlns:p="urn:x"><p:a xmlns:q="urn:x" q:z="1">value</p:a></r>', XML, {}),
    ("mixed CDATA", GP, "<r>a&amp;<![CDATA[<q>]]>z</r>", XML, {}),
    ("CDATA and invalid score", GP, replace("sid_points", "1e", "<![CDATA[bad]]>"), XML, {}),
    ("decimal separators", GP, replace("sid_points", "0.5_0", "test"), XML, {}),
    ("hex score", GP, replace("sid_points", "0x1p-1", "test"), XML, {}),
    ("infinite percentage", GP, replace("sid_points", "1e999", "test"), XML, {}),
    ("broken xml declaration", GP, '<?xml version="1.0" <root/>', XML, {}),
    ("missing xml version", GP, '<?xml encoding="UTF-8"?><root/>', XML, {}),
    ("bad xml version", GP, '<?xml version="2.0"?><root/>', XML, {}),
    ("extra xml attribute", GP, '<?xml version="1.0" test="ok"?><root/>', XML, {}),
    ("bad xml attribute", GP, '<?xml version=1.0?><root/>', XML, {}),
    ("bad xml flag", GP, '<?xml version="1.0" standalone="bad"?><root/>', XML, {}),
    ("unknown xml encoding", GP, '<?xml version="1.0" encoding="madeup"?><root/>', XML, {}),
    ("latin xml encoding", GP, b'<?xml version="1.0" encoding="iso-8859-1"?><root>\xe9</root>', XML, {}),
    ("not an xml", GP, "not xml", XML, {}),
    ("xml invalid bytes", GP, b'<root>\xff</root>', XML, {}),
    ("truncated xml", GP, "<r><a>test", XML, {}),
    ("unbalanced xml", GP, "<r><a>test</r>", XML, {}),
    ("multipart file", GP, '--xx\r\nContent-Disposition: form-data; name="file"; filename="test.txt"\r\nContent-Type: text/plain\r\n\r\nbar\r\n--xx--\r\n', "multipart/form-data; boundary=xx", {}),
    ("multipart broken", GP, "broken", "multipart/form-data; boundary=xx", {}),
    ("multipart missing boundary", GP, "broken", "multipart/form-data", {}),
    ("multipart", GP, "--xx\r\nContent-Disposition: form-data; name=\"foo\"\r\n\r\nbar\r\n--xx--\r\n", "multipart/form-data; boundary=xx", {}),
    ("invalid JSON", GP, "{", JSON, {}),
    ("legacy list operation", LEGACY, legacy(lti_message_type=[]), JSON, {}),
    ("legacy numeric score", LEGACY, legacy(result_resultscore_textstring=0.7), JSON, {}),
    ("legacy array score", LEGACY, legacy(result_resultscore_textstring=[1]), JSON, {}),
    ("legacy hash sourcedid", LEGACY, legacy(sourcedid={"x": 1}), JSON, {}),
    ("legacy missing oauth", LEGACY, legacy(), JSON, {"no_auth": True}),
    ("turnitin missing oauth", TII, tii(W["sid_points"]), JSON, {"no_auth": True}),
    ("turnitin bad signature", TII, tii(W["sid_badsig"]), JSON, {}),
    ("turnitin wrong tool", TII, tii(W["sid_tool2"]), JSON, {}),
    ("turnitin valid", TII, tii(W["sid_points"]), JSON, {}),
    ("turnitin missing", TII, "{}", JSON, {}),
    ("turnitin invalid JSON", TII, "{", JSON, {}),
]
def raw(sid, score):
    return replace(sid, score, "text").replace("resultScore", "resultTotalScore")
def upload(score):
    return replace("sid_points", score, "text").replace("<text>text</text>",
        "<downloadUrl>https://files.example.org/test.txt</downloadUrl><documentName>test.txt</documentName>")
CASES += [
    ("encrypted bad JWS", GP, read(base64.b64encode(b"bad.bad.bad").decode()), XML, {}),
    ("encrypted bad JWE", GP, read(base64.b64encode(b"bad.bad.bad.bad.bad").decode()), XML, {}),
    ("encrypted tii bad JWE", TII, tii(base64.b64encode(b"bad.bad.bad.bad.bad").decode()), JSON, {}),
    ("raw letter", GP, raw("sid_letter", "8.9"), XML, {}),
    ("raw infinite", GP, raw("sid_points", "1e999"), XML, {}),
    ("raw no points", GP, replace("sid_nopts","0.5","attempt"), XML, {}),
    ("raw upload", GP, upload("0.4"), XML, {}),
    ("raw invalid upload", GP, upload("err"), XML, {}),
]
def quiz(score="0.5", attempt=1, reopen=False):
    url = f"<ltiLaunchUrl>https://example.com/attempt/{attempt}</ltiLaunchUrl>"
    return replace("sid_points", score, json.dumps({"reopened": reopen})).replace("</resultData>", url + "</resultData>")

CASES += [
    ("missing no points submission", GP, replace("sid_nopts", "0.5", "attempt"), XML, {"missing": True}),
    ("quiz initial", GP, quiz(), XML, {"quiz": []}),
    ("quiz unparseable", GP, quiz("bad"), XML, {"quiz": []}),
    ("quiz range", GP, quiz("1.2"), XML, {"quiz": []}),
    ("quiz no url", GP, replace("sid_points", "0.5", "{}"), XML, {"quiz": []}),
    ("quiz duplicate", GP, quiz(), XML, {"quiz": [quiz()]}),
    ("quiz regrade", GP, quiz("0.6"), XML, {"quiz": [quiz()]}),
    ("quiz second", GP, quiz("0.6", 2), XML, {"quiz": [quiz()]}),
    ("quiz reopen prior", GP, quiz(attempt=2, reopen=True), XML, {"quiz": [quiz(), quiz("0.6", 2)]}),
    ("quiz reopen first", GP, quiz(reopen=True), XML, {"quiz": [quiz()]}),
    ("quiz reopen unknown", GP, quiz(reopen=True), XML, {"quiz": []}),
    ("quiz logged out", GP, quiz(), XML, {"quiz": [], "no_auth": True}),
    ("quiz unauthorized", GP, quiz(), XML, {"quiz": [], "secret": "wrong"}),
]
if os.environ.get("ONLY"):
    CASES = [c for c in CASES if re.search(os.environ["ONLY"], c[0])]

def norm_text(t):
    t = re.sub(r"(?m)^anonymous_id: \S+$", "anonymous_id: RANDOM", t)
    t = re.sub(r'"error_report_id":\d+', '"error_report_id":ID', t)
    t = re.sub(r"\[EID_\d+\]", "[EID_ID]", t)
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)? Z", "TIME", t)
    t = re.sub(r"(?m)^  hash: -?\d+$", "  hash: 0", t)
    return re.sub(r"'UUID'", "UUID", UUIDISH.sub("UUID", t))

def yaml_values(raw):
    """Ruby reuses Time objects. Compare expanded YAML, retaining scalar tags."""
    import yaml
    def expand(node):
        if isinstance(node, yaml.MappingNode):
            return {k.value: expand(v) for k, v in node.value}
        if isinstance(node, yaml.SequenceNode):
            return [expand(v) for v in node.value]
        return [node.tag, node.value]
    return json.dumps(expand(yaml.compose(raw, Loader=yaml.SafeLoader)), sort_keys=True, indent=1)


def walk(x):
    if isinstance(x, str):
        return norm_text(x)
    if isinstance(x, list):
        return [walk(v) for v in x]
    if isinstance(x, dict):
        return {k: walk(v) for k, v in x.items()}
    return x

def send(base, path, body, ctype, auth):
    h = {"Host": "www.example.com", "Content-Type": ctype, "Authorization": auth}
    if not auth:
        h.pop("Authorization")
    req = urllib.request.Request(base + path, data=body if isinstance(body, bytes) else body.encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req, timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.read().decode(), r.headers

snap = gate_db.snapshot(DB)
same = 0
for name, path_tpl, body, ctype, o in CASES:
    path = path_tpl.format(**W)
    url = "http://www.example.com" + path
    auth = None if o.get("no_auth") else sign("POST", url, "test_key", o.get("secret", "test_secret"))
    res, writes = [], []
    served = "rails"
    start = snap
    if "quiz" in o or o.get("missing"):
        gate_db.restore(DB, snap, REDIS_DB)
        if o.get("missing"):
            d.psql(f"DELETE FROM submissions WHERE assignment_id={W['a_nopts']}")
        else:
            d.psql(f"UPDATE context_external_tools SET tool_id='Quizzes 2' WHERE id={W['tool']}")
            for earlier in o["quiz"]:
                assert send(rails, path, earlier, XML, sign("POST", url, "test_key", "test_secret"))[0] == 200
        start = gate_db.snapshot(DB)
    for base, side in ((rails, "rails"), (rust, "rust")):
        gate_db.restore(DB, start, REDIS_DB)
        x = d.mark()
        st, ct, b, hdrs = send(base, path, body, ctype, auth)
        ch = d.changes(x)
        if os.environ.get("DUMP"):
            with open(os.environ["DUMP"] + "." + name.replace(" ", "_").replace("/", "-") + "." + side, "w") as out:
                out.write(b)
        mask_error_reports(ch)
        if side == "rust":
            served = "rust" if rust_served(hdrs) else "proxy"
        res.append((st, ct, norm_text(b)))
        norm = d.normalize(ch, {}, mask_cols=ERROR_MASK + RANDOM)
        norm = walk(norm)
        for table, field in [("versions", "yaml"), ("stream_items", "data")]:
            for row in norm.get(table, []):
                if row.get(field):
                    row[field] = yaml_values(row[field])
        writes.append(norm)
    diffs = d.diff(writes[0], writes[1])
    ok = res[0] == res[1] and not diffs and (served == "rust" or rails == rust)
    same += ok
    print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{served}]", name, "| writes:", ",".join(sorted(writes[0])) or "-")
    if res[0] != res[1]:
        print("  rails:", res[0])
        print("  rust :", res[1])
    for line in diffs[:100]:
        print("   ", line)
gate_db.restore(DB, snap, REDIS_DB)
print(f"{same} of {len(CASES)} identical")
sys.exit(0 if same == len(CASES) else 1)
