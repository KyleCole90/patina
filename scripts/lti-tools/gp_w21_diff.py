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

def norm_text(t):
    t = re.sub(r"\[EID_\d+\]", "[EID_ID]", t)
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)? Z", "TIME", t)
    t = re.sub(r"(?m)^  hash: -?\d+$", "  hash: 0", t)
    return re.sub(r"'UUID'", "UUID", UUIDISH.sub("UUID", t))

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
    req = urllib.request.Request(base + path, data=body.encode(), headers=h, method="POST")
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
    auth = sign("POST", url, "test_key", o.get("secret", "test_secret"))
    res, writes = [], []
    served = "rails"
    for base, side in ((rails, "rails"), (rust, "rust")):
        gate_db.restore(DB, snap, REDIS_DB)
        x = d.mark()
        st, ct, b, hdrs = send(base, path, body, ctype, auth)
        ch = d.changes(x)
        mask_error_reports(ch)
        if side == "rust":
            served = "rust" if rust_served(hdrs) else "proxy"
        res.append((st, ct, norm_text(b)))
        norm = d.normalize(ch, {}, mask_cols=ERROR_MASK + RANDOM)
        writes.append(walk(norm))
    diffs = d.diff(writes[0], writes[1])
    ok = res[0] == res[1] and not diffs
    same += ok
    print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{served}]", name, "| writes:", ",".join(sorted(writes[0])) or "-")
    if res[0] != res[1]:
        print("  rails:", res[0])
        print("  rust :", res[1])
    for line in diffs[:25]:
        print("   ", line)
print(f"{same} of {len(CASES)} identical")
sys.exit(0 if same == len(CASES) else 1)
